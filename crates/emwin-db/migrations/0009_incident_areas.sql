-- Area-scoped incident history requires a fresh archive; old archives are not migrated.
DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM products LIMIT 1)
        OR EXISTS (SELECT 1 FROM incidents LIMIT 1)
        OR EXISTS (SELECT 1 FROM alerting.source_events LIMIT 1) THEN
        RAISE EXCEPTION 'Migration 0009 requires a fresh archive: retained products, incidents, or source events are not migrated. Create a new archive database.';
    END IF;
END $$;

-- Keep each area transition separate from the product-level history rollup.
-- NULL ugc_code is the unscoped fallback for segments without matching UGC areas.
CREATE TABLE incident_area_history (
    office text NOT NULL,
    phenomena text NOT NULL,
    significance text NOT NULL,
    etn bigint NOT NULL,
    event_year integer NOT NULL CHECK (event_year BETWEEN 1 AND 9999),
    product_id bigint NOT NULL,
    source_timestamp_utc bigint NOT NULL,
    segment_index integer,
    ugc_code text,
    action text NOT NULL,
    source_status text NOT NULL CHECK (source_status IN ('active', 'cancelled', 'expired', 'upgraded')),
    start_utc timestamptz,
    end_utc timestamptz,
    CONSTRAINT incident_area_history_history_fkey
        FOREIGN KEY (office, phenomena, significance, etn, event_year, product_id)
        REFERENCES incident_history (office, phenomena, significance, etn, event_year, product_id)
        ON DELETE CASCADE
);
CREATE UNIQUE INDEX incident_area_history_scope_idx ON incident_area_history
    (office, phenomena, significance, etn, event_year, product_id,
     COALESCE(segment_index, -1), COALESCE(ugc_code, ''));
CREATE INDEX incident_area_history_product_idx ON incident_area_history(product_id);
CREATE INDEX incident_area_history_history_idx ON incident_area_history
    (office, phenomena, significance, etn, event_year, product_id);
CREATE INDEX incident_area_history_scope_as_of_idx ON incident_area_history
    (office, phenomena, significance, etn, event_year, ugc_code,
     source_timestamp_utc DESC, product_id DESC, segment_index DESC NULLS LAST);

-- Rebuild area states and derive the product-level rollup from surviving areas.
CREATE OR REPLACE FUNCTION rebuild_incident_history(o text, ph text, sig text, number bigint, incoming bigint)
RETURNS TABLE(snapshot incidents, created boolean) LANGUAGE plpgsql AS $$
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
    -- Whether the source winner changed beyond a lineage correction.
    changed boolean;
BEGIN
    PERFORM 1 FROM incidents WHERE (office,phenomena,significance,etn) = (o,ph,sig,number)
        ORDER BY event_year FOR UPDATE;
    SELECT jsonb_object_agg(h.event_year,h.source_status) INTO statuses
    FROM incident_history h JOIN incidents i USING (office,phenomena,significance,etn,event_year)
    WHERE (h.office,h.phenomena,h.significance,h.etn) = (o,ph,sig,number) AND h.product_id=i.latest_product_id;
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

        WITH current_segments AS (
            SELECT v.segment_index,
                   min(v.begin_utc) AS start_utc,
                   max(v.end_utc) AS end_utc,
                   (array_agg(v.action ORDER BY v.id DESC))[1] AS action,
                   (array_agg(CASE WHEN v.action IN ('NEW','CON','EXT','EXA','EXB') THEN 'active'
                                   WHEN v.action='CAN' THEN 'cancelled'
                                   WHEN v.action='EXP' THEN 'expired'
                                   WHEN v.action='UPG' THEN 'upgraded' END ORDER BY v.id DESC)
                     FILTER (WHERE v.action IN ('NEW','CON','EXT','EXA','EXB','CAN','EXP','UPG')))[1] AS transition_status,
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
            SELECT so.segment_order, so.segment_index, so.action, so.transition_status,
                   so.start_utc, so.end_utc, scopes.ugc_code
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
        ), prior_states AS (
            SELECT DISTINCT ON (ugc_code) ugc_code, source_status
            FROM incident_area_history
            WHERE (office,phenomena,significance,etn,event_year) = (o,ph,sig,number,yr)
            ORDER BY ugc_code, source_timestamp_utc DESC, product_id DESC,
                     segment_index DESC NULLS LAST
        ), combined AS (
            SELECT p.ugc_code, 0 AS seq, p.source_status AS candidate_status
            FROM prior_states p
            UNION ALL
            SELECT ct.ugc_code, ct.segment_order AS seq, ct.transition_status AS candidate_status
            FROM current_transitions ct
        ), ranked AS (
            SELECT ugc_code, seq, candidate_status,
                   count(candidate_status) OVER (
                       PARTITION BY ugc_code ORDER BY seq
                       ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW
                   ) AS status_seq
            FROM combined
        ), effective AS (
            SELECT cur.ugc_code, cur.seq, st.candidate_status AS effective_status
            FROM ranked cur
            LEFT JOIN ranked st
              ON st.ugc_code IS NOT DISTINCT FROM cur.ugc_code
             AND st.status_seq = cur.status_seq
             AND st.candidate_status IS NOT NULL
            WHERE cur.seq > 0
        )
        INSERT INTO incident_area_history (
            office, phenomena, significance, etn, event_year, product_id, source_timestamp_utc,
            segment_index, ugc_code, action, source_status, start_utc, end_utc
        )
        SELECT o, ph, sig, number, yr, item.product_id, item.source_timestamp_utc,
               ct.segment_index, ct.ugc_code, ct.action, e.effective_status,
               ct.start_utc, ct.end_utc
        FROM current_transitions ct
        JOIN effective e ON e.seq = ct.segment_order
                        AND e.ugc_code IS NOT DISTINCT FROM ct.ugc_code
        WHERE e.effective_status IS NOT NULL;

        WITH latest_scope AS (
            SELECT DISTINCT ON (ugc_code)
                   ugc_code, source_status, start_utc, end_utc,
                   source_timestamp_utc, product_id, segment_index
            FROM incident_area_history
            WHERE (office,phenomena,significance,etn,event_year) = (o,ph,sig,number,yr)
            ORDER BY ugc_code, source_timestamp_utc DESC, product_id DESC,
                     segment_index DESC NULLS LAST
        ), active_scope AS (
            SELECT * FROM latest_scope WHERE source_status='active'
        ), chosen AS (
            SELECT * FROM active_scope
            UNION ALL
            SELECT * FROM latest_scope WHERE NOT EXISTS (SELECT 1 FROM active_scope)
        )
        SELECT
            EXISTS (SELECT 1 FROM latest_scope),
            CASE WHEN EXISTS (SELECT 1 FROM active_scope) THEN 'active'
                 ELSE (SELECT source_status FROM latest_scope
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
        changed := created OR (prior.latest_product_id,prior.latest_vtec_action,prior.start_utc,prior.end_utc,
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
                 (prior.current_status='expired' AND (winner.end_utc IS NULL OR winner.end_utc <= now())))
                THEN 'expired' ELSE winner.source_status END,
            winner.latest_vtec_action,to_timestamp(winner.source_timestamp_utc),winner.start_utc,winner.end_utc,
            winner.first_product_id,winner.product_id,to_timestamp(winner.source_timestamp_utc))
        ON CONFLICT (office,phenomena,significance,etn,event_year) DO UPDATE SET
            current_status=excluded.current_status,latest_vtec_action=excluded.latest_vtec_action,
            issued_at=excluded.issued_at,start_utc=excluded.start_utc,end_utc=excluded.end_utc,
            last_updated_at=now(),first_product_id=excluded.first_product_id,
            latest_product_id=excluded.latest_product_id,latest_product_timestamp_utc=excluded.latest_product_timestamp_utc
        RETURNING * INTO snapshot;
        IF winner.product_id=incoming THEN RETURN NEXT; END IF;
    END LOOP;
END $$;
