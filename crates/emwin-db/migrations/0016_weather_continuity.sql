-- Area-scoped incident history requires a fresh archive; old archives are not migrated.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM products LIMIT 1)
        OR EXISTS (SELECT 1 FROM incidents LIMIT 1)
        OR EXISTS (SELECT 1 FROM alerting.rules LIMIT 1)
        OR EXISTS (SELECT 1 FROM alerting.source_events LIMIT 1) THEN
        RAISE EXCEPTION 'Migration 0016 requires a fresh archive: retained products, incidents, or source events are not migrated. Create a new archive database.';
    END IF;
END $$;


-- Retain source evidence even when a corrected product replaces its VTEC rows.
ALTER TABLE product_vtec ADD COLUMN emergency boolean, ADD COLUMN damage_threat text,
    ADD COLUMN cyclone_id text, ADD COLUMN cyclone_name text;
ALTER TABLE incident_area_history ADD COLUMN emergency boolean, ADD COLUMN damage_threat text,
    ADD COLUMN cyclone_id text, ADD COLUMN cyclone_name text;
CREATE INDEX area_cyclone_idx ON incident_area_history(cyclone_id, source_timestamp_utc)
    WHERE cyclone_id IS NOT NULL;

-- Use only agreement through the requested cutoff, including cancelled child warnings.
CREATE FUNCTION incident_cyclone(o text, ph text, sig text, number bigint, yr integer, cutoff timestamptz)
RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT CASE WHEN min(cyclone_id)=max(cyclone_id)
        THEN jsonb_build_object('id',min(cyclone_id),'name',(array_agg(cyclone_name
              ORDER BY source_timestamp_utc DESC,product_id DESC,segment_index DESC))[1]) END
    FROM incident_area_history
    WHERE cyclone_id IS NOT NULL AND (office,phenomena,significance,etn,event_year)=(o,ph,sig,number,yr)
        AND source_timestamp_utc<=extract(epoch FROM cutoff)
$$;

-- Read the winning transition before testing validity. An older warning cannot undo CAN.
CREATE FUNCTION incident_scopes(o text, ph text, sig text, number bigint, yr integer, cutoff timestamptz)
RETURNS SETOF incident_area_history LANGUAGE sql STABLE AS $$
    SELECT DISTINCT ON (ugc_code) * FROM incident_area_history
    WHERE (office,phenomena,significance,etn,event_year)=(o,ph,sig,number,yr)
        AND source_timestamp_utc<=extract(epoch FROM cutoff)
    ORDER BY ugc_code,source_timestamp_utc DESC,product_id DESC,segment_index DESC NULLS LAST
$$;

-- Preserve scope facts independently of product and segment numbering.
CREATE FUNCTION incident_facts(o text, ph text, sig text, number bigint, yr integer)
RETURNS jsonb LANGUAGE sql STABLE AS $$
    -- An intervening omission is not an exit or a new escalation. Remember the last
    -- explicit values for comparison only, stopping at a new or interrupted scope.
    WITH history AS (
        SELECT a.*,max(source_timestamp_utc) OVER () AS latest_issue,
               (action='NEW' OR source_status<>'active'
                OR lag(end_utc) OVER scope < to_timestamp(source_timestamp_utc)) AS boundary,
               row_number() OVER scope AS position
        FROM incident_area_history a
        WHERE (office,phenomena,significance,etn,event_year)=(o,ph,sig,number,yr)
        WINDOW scope AS (PARTITION BY ugc_code ORDER BY source_timestamp_utc,product_id,segment_index NULLS FIRST)
    ), scopes AS (
        SELECT DISTINCT ON (ugc_code) *,
               (array_agg(emergency) FILTER (WHERE emergency IS NOT NULL OR boundary) OVER recent)[1] AS known_emergency,
               (array_agg(damage_threat) FILTER (WHERE damage_threat IS NOT NULL OR boundary) OVER recent)[1] AS known_threat
        FROM history
        WINDOW recent AS (PARTITION BY ugc_code ORDER BY position DESC ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING)
        ORDER BY ugc_code,position DESC
    )
    SELECT coalesce(jsonb_agg(jsonb_build_object(
        'ugc_code',ugc_code,'source_status',CASE WHEN source_status='active' AND end_utc<to_timestamp(latest_issue)
            THEN 'expired' ELSE source_status END,'start_utc',start_utc,'end_utc',end_utc,
        'emergency',emergency,'damage_threat',damage_threat,'cyclone_id',cyclone_id,'cyclone_name',cyclone_name,
        'known',jsonb_build_object('emergency',known_emergency,'damage_threat',known_threat))
        ORDER BY ugc_code),'[]'::jsonb)
    FROM scopes
$$;

-- A threat with the highest source rank wins.
CREATE FUNCTION threat_rank(level text) RETURNS integer LANGUAGE sql IMMUTABLE AS $$
    SELECT array_position(ARRAY['SIGNIFICANT','CONSIDERABLE','DESTRUCTIVE','CATASTROPHIC'],level)
$$;

-- Apply the same evidence rules to current, historical and just-committed summaries.
CREATE FUNCTION incident_evidence(o text, ph text, sig text, number bigint, yr integer, cutoff timestamptz)
RETURNS TABLE(emergency boolean, damage_threat text, cyclone jsonb) LANGUAGE sql STABLE AS $$
    SELECT bool_or(a.emergency),
           (array_agg(a.damage_threat ORDER BY threat_rank(a.damage_threat) DESC NULLS LAST))[1],
           incident_cyclone(o,ph,sig,number,yr,cutoff)
    FROM incident_scopes(o,ph,sig,number,yr,cutoff) a
    WHERE source_status='active' AND (end_utc IS NULL OR end_utc>=cutoff)
        AND (start_utc IS NULL OR start_utc<=cutoff)
$$;

DROP FUNCTION rebuild_incident_history(text,text,text,bigint,bigint);
-- Rebuild area states and derive the product-level rollup from surviving areas.
CREATE OR REPLACE FUNCTION rebuild_incident_history(o text, ph text, sig text, number bigint, incoming bigint)
RETURNS TABLE(snapshot incidents, created boolean, previous_areas jsonb, current_areas jsonb,
              emergency boolean, damage_threat text, cyclone jsonb) LANGUAGE plpgsql AS $$
DECLARE
    -- One operational product with all of its matching segments combined.
    item record;
    -- Resolved year for this product, in UTC.
    yr integer;
    -- First product for the resolved year before inserting this product.
    first_product bigint;
    -- Surviving source status for the product-level rollup.
    rollup_status text;
    rollup_start timestamptz;
    rollup_end timestamptz;
    -- Whether the product/year has any effective area state.
    has_state boolean;
    -- Winning source row for each year after reconstruction.
    winner incident_history;
    -- Current projection, including any expiry applied by cleanup.
    prior incidents;
    -- Preserve the old winning source status independently of cleanup.
    statuses jsonb;
    -- Area winners before replacing history.
    old_areas jsonb;
    -- Whether the source winner changed beyond a lineage correction.
    changed boolean;
BEGIN
    PERFORM 1 FROM incidents WHERE (office,phenomena,significance,etn) = (o,ph,sig,number)
        ORDER BY event_year FOR UPDATE;
    SELECT jsonb_object_agg(h.event_year,h.source_status) INTO statuses
    FROM incident_history h JOIN incidents i USING (office,phenomena,significance,etn,event_year)
    WHERE (h.office,h.phenomena,h.significance,h.etn) = (o,ph,sig,number) AND h.product_id=i.latest_product_id;
    SELECT jsonb_object_agg(event_year,incident_facts(o,ph,sig,number,event_year)) INTO old_areas
    FROM incidents WHERE (office,phenomena,significance,etn)=(o,ph,sig,number);
    DELETE FROM incident_history WHERE (office,phenomena,significance,etn) = (o,ph,sig,number);

    FOR item IN
        SELECT v.product_id, p.source_timestamp_utc, to_timestamp(p.source_timestamp_utc) AS issued,
               min(v.begin_utc) AS starts, max(v.end_utc) AS ends, bool_or(v.action='NEW') AS is_new,
               (array_agg(v.action ORDER BY v.id DESC))[1] AS last_action,
               (array_agg(CASE WHEN v.action IN ('NEW','CON','EXT','EXA','EXB') THEN 'active'
                               WHEN v.action='CAN' THEN 'cancelled' WHEN v.action='EXP' THEN 'expired'
                               WHEN v.action='UPG' THEN 'upgraded' END ORDER BY v.id DESC)
                 FILTER (WHERE v.action IN ('NEW','CON','EXT','EXA','EXB','CAN','EXP','UPG')))[1] AS status
        FROM product_vtec v JOIN products p ON p.id=v.product_id
        WHERE v.status='O' AND (v.office,v.phenomena,v.significance,v.etn) = (o,ph,sig,number)
        GROUP BY v.product_id,p.source_timestamp_utc ORDER BY p.source_timestamp_utc,v.product_id
    LOOP
        yr := NULL;
        IF NOT item.is_new THEN
            -- Prefer an explicit matching start, including a future start announced in December.
            SELECT event_year INTO yr FROM incident_history
            WHERE (office,phenomena,significance,etn) = (o,ph,sig,number) AND start_utc=item.starts
            ORDER BY source_timestamp_utc DESC,product_id DESC LIMIT 1;
            IF yr IS NULL THEN
                SELECT CASE WHEN source_status='active' AND end_utc >= item.issued
                                 AND (start_utc IS NULL OR start_utc <= item.issued)
                            THEN event_year END INTO yr
                FROM incident_history WHERE (office,phenomena,significance,etn) = (o,ph,sig,number)
                ORDER BY source_timestamp_utc DESC,product_id DESC LIMIT 1;
            END IF;
        END IF;
        yr := coalesce(yr, extract(year FROM (CASE WHEN item.is_new THEN item.issued
                      ELSE coalesce(item.starts,item.issued) END) AT TIME ZONE 'UTC')::integer);

        SELECT first_product_id INTO first_product FROM incident_history
        WHERE (office,phenomena,significance,etn,event_year) = (o,ph,sig,number,yr)
        ORDER BY source_timestamp_utc DESC, product_id DESC LIMIT 1;

        -- Insert the rollup key first so area rows can reference it; the rollup below replaces
        -- the provisional values before the next product is reduced.
        INSERT INTO incident_history (
            office, phenomena, significance, etn, event_year, product_id, source_timestamp_utc,
            first_product_id, source_status, latest_vtec_action, start_utc, end_utc
        ) VALUES (
            o, ph, sig, number, yr, item.product_id, item.source_timestamp_utc,
            coalesce(first_product, item.product_id), coalesce(item.status,'active'),
            item.last_action, item.starts, item.ends
        );

        WITH RECURSIVE current_segments AS (
            SELECT v.segment_index,
                   min(v.begin_utc) AS start_utc,
                   max(v.end_utc) AS end_utc,
                   (array_agg(v.action ORDER BY v.id DESC))[1] AS action,
                   (array_agg(CASE WHEN v.action IN ('NEW','CON','EXT','EXA','EXB') THEN 'active'
                                   WHEN v.action='CAN' THEN 'cancelled'
                                   WHEN v.action='EXP' THEN 'expired'
                                   WHEN v.action='UPG' THEN 'upgraded' END ORDER BY v.id DESC)
                     FILTER (WHERE v.action IN ('NEW','CON','EXT','EXA','EXB','CAN','EXP','UPG')))[1] AS transition_status,
                   bool_or(v.emergency) AS declaration, max(v.damage_threat) AS threat,
                   min(v.cyclone_id) AS cyclone_id, min(v.cyclone_name) AS cyclone_name,
                   min(v.id) AS first_vtec_id
            FROM product_vtec v
            WHERE v.product_id=item.product_id AND v.status='O'
              AND (v.office,v.phenomena,v.significance,v.etn) = (o,ph,sig,number)
            GROUP BY v.segment_index
        ), segment_order AS (
            SELECT cs.*,
                   row_number() OVER (
                       ORDER BY cs.segment_index ASC NULLS LAST, cs.first_vtec_id ASC
                   ) AS segment_order
            FROM current_segments cs
        ), current_transitions AS (
            SELECT so.*, scopes.ugc_code,
                   row_number() OVER (PARTITION BY scopes.ugc_code ORDER BY so.segment_order) AS n
            FROM segment_order so
            CROSS JOIN LATERAL (
                SELECT a.ugc_code
                FROM (
                    SELECT DISTINCT pua.ugc_code
                    FROM product_ugc_areas pua
                    WHERE pua.product_id=item.product_id
                      AND pua.segment_index IS NOT DISTINCT FROM so.segment_index
                ) a
                UNION ALL
                SELECT NULL::text
                WHERE NOT EXISTS (
                    SELECT 1 FROM product_ugc_areas pua
                    WHERE pua.product_id=item.product_id
                      AND pua.segment_index IS NOT DISTINCT FROM so.segment_index
                )
            ) scopes
        ), effective(ugc_code,n,state,until_time) AS (
            -- Seed each scope once, then apply same-product segments in source order.
            SELECT c.ugc_code,0::bigint,p.source_status,p.end_utc
            FROM current_transitions c LEFT JOIN incident_scopes(o,ph,sig,number,yr,item.issued) p
                ON p.ugc_code IS NOT DISTINCT FROM c.ugc_code WHERE c.n=1
            UNION ALL
            SELECT c.ugc_code,c.n,
                CASE WHEN c.action='EXP' THEN
                    CASE WHEN p.state IN ('cancelled','upgraded','expired') THEN p.state
                         WHEN p.until_time < item.issued THEN 'expired'
                         WHEN c.end_utc >= item.issued THEN 'active' ELSE 'expired' END
                     ELSE coalesce(c.transition_status,p.state) END,
                c.end_utc
            FROM effective p JOIN current_transitions c ON c.n=p.n+1
              AND c.ugc_code IS NOT DISTINCT FROM p.ugc_code
        )
        INSERT INTO incident_area_history (
            office, phenomena, significance, etn, event_year, product_id, source_timestamp_utc,
            segment_index, ugc_code, action, source_status, start_utc, end_utc,
            emergency,damage_threat,cyclone_id,cyclone_name
        )
        SELECT o,ph,sig,number,yr,item.product_id,item.source_timestamp_utc,
               c.segment_index,c.ugc_code,c.action,e.state,c.start_utc,c.end_utc,
               c.declaration,c.threat,c.cyclone_id,c.cyclone_name
        FROM current_transitions c JOIN effective e ON c.n=e.n
            AND e.ugc_code IS NOT DISTINCT FROM c.ugc_code WHERE e.state IS NOT NULL;

        WITH latest_scope AS (
            SELECT * FROM incident_scopes(o,ph,sig,number,yr,item.issued)
        ), active_scope AS (
            SELECT * FROM latest_scope WHERE source_status='active' AND (end_utc IS NULL OR end_utc>=item.issued)
        ), chosen AS (
            SELECT * FROM active_scope
            UNION ALL
            SELECT * FROM latest_scope WHERE NOT EXISTS (SELECT 1 FROM active_scope)
        )
        SELECT
            EXISTS (SELECT 1 FROM latest_scope),
            CASE WHEN EXISTS (SELECT 1 FROM active_scope) THEN 'active'
                 ELSE (SELECT CASE WHEN source_status='active' THEN 'expired' ELSE source_status END FROM latest_scope
                       ORDER BY source_timestamp_utc DESC, product_id DESC,
                                segment_index DESC NULLS LAST LIMIT 1) END,
            (SELECT min(start_utc) FROM chosen),
            CASE WHEN EXISTS (SELECT 1 FROM active_scope)
                      AND EXISTS (SELECT 1 FROM active_scope WHERE end_utc IS NULL) THEN NULL
                 ELSE (SELECT max(end_utc) FROM chosen) END
        INTO has_state, rollup_status, rollup_start, rollup_end;

        IF NOT has_state THEN
            DELETE FROM incident_history
            WHERE (office,phenomena,significance,etn,event_year,product_id) =
                  (o,ph,sig,number,yr,item.product_id);
            CONTINUE;
        END IF;
        UPDATE incident_history
        SET source_status=rollup_status, start_utc=rollup_start, end_utc=rollup_end
        WHERE (office,phenomena,significance,etn,event_year,product_id) =
              (o,ph,sig,number,yr,item.product_id);
    END LOOP;

    DELETE FROM incidents i WHERE (i.office,i.phenomena,i.significance,i.etn) = (o,ph,sig,number)
        AND NOT EXISTS (SELECT FROM incident_history h WHERE (h.office,h.phenomena,h.significance,h.etn,h.event_year)
            = (o,ph,sig,number,i.event_year));
    FOR winner IN SELECT DISTINCT ON (event_year) * FROM incident_history
        WHERE (office,phenomena,significance,etn) = (o,ph,sig,number)
        ORDER BY event_year,source_timestamp_utc DESC,product_id DESC
    LOOP
        SELECT * INTO prior FROM incidents WHERE (office,phenomena,significance,etn,event_year)
            = (o,ph,sig,number,winner.event_year);
        created := NOT FOUND;
        previous_areas := coalesce(old_areas -> winner.event_year::text,'[]');
        current_areas := incident_facts(o,ph,sig,number,winner.event_year);
        changed := created OR previous_areas IS DISTINCT FROM current_areas OR (prior.latest_product_id,prior.latest_vtec_action,prior.start_utc,prior.end_utc,
                               statuses ->> winner.event_year::text) IS DISTINCT FROM
                              (winner.product_id,winner.latest_vtec_action,winner.start_utc,winner.end_utc,winner.source_status);
        IF NOT changed THEN
            IF prior.first_product_id <> winner.first_product_id THEN
                UPDATE incidents SET first_product_id=winner.first_product_id
                WHERE (office,phenomena,significance,etn,event_year) = (o,ph,sig,number,winner.event_year);
            END IF;
            CONTINUE;
        END IF;
        INSERT INTO incidents (office,phenomena,significance,etn,event_year,current_status,latest_vtec_action,
            issued_at,start_utc,end_utc,first_product_id,latest_product_id,latest_product_timestamp_utc)
        VALUES (o,ph,sig,number,winner.event_year,
            CASE WHEN winner.source_status='active' AND
                (((incoming IS NULL OR incoming <> winner.product_id) AND winner.end_utc < now()) OR
                 (prior.current_status='expired' AND (winner.end_utc IS NULL OR winner.end_utc < now())))
                THEN 'expired' ELSE winner.source_status END,
            winner.latest_vtec_action,to_timestamp(winner.source_timestamp_utc),winner.start_utc,winner.end_utc,
            winner.first_product_id,winner.product_id,to_timestamp(winner.source_timestamp_utc))
        ON CONFLICT (office,phenomena,significance,etn,event_year) DO UPDATE SET
            current_status=excluded.current_status,latest_vtec_action=excluded.latest_vtec_action,
            issued_at=excluded.issued_at,start_utc=excluded.start_utc,end_utc=excluded.end_utc,
            last_updated_at=now(),first_product_id=excluded.first_product_id,
            latest_product_id=excluded.latest_product_id,latest_product_timestamp_utc=excluded.latest_product_timestamp_utc
        RETURNING * INTO snapshot;
        IF winner.product_id=incoming THEN
            -- Compare the new raw evidence with the last known explicit values, never
            -- copying a declaration onto a later bulletin that omitted it.
            SELECT coalesce(jsonb_agg(f || (f->'known') ORDER BY f->>'ugc_code'),'[]'::jsonb)
            INTO previous_areas FROM jsonb_array_elements(previous_areas) f;
            SELECT e.* INTO emergency,damage_threat,cyclone FROM incident_evidence(
                o,ph,sig,number,winner.event_year,snapshot.issued_at) e;
            RETURN NEXT;
        END IF;
    END LOOP;
END $$;
