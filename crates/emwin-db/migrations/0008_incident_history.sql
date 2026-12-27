-- Keep source status separate from wall-clock expiry so replay cannot undo cleanup.
CREATE TABLE incident_history (
    office text NOT NULL, phenomena text NOT NULL, significance text NOT NULL, etn bigint NOT NULL,
    event_year integer NOT NULL CHECK (event_year BETWEEN 1 AND 9999),
    product_id bigint NOT NULL REFERENCES products(id) ON DELETE CASCADE,
    source_timestamp_utc bigint NOT NULL,
    first_product_id bigint NOT NULL,
    source_status text NOT NULL,
    latest_vtec_action text NOT NULL,
    start_utc timestamptz, end_utc timestamptz,
    PRIMARY KEY (office, phenomena, significance, etn, event_year, product_id)
);
CREATE INDEX incident_history_product_idx ON incident_history(product_id);
CREATE INDEX incident_history_as_of_idx ON incident_history
    (office, phenomena, significance, etn, event_year, source_timestamp_utc DESC, product_id DESC);
CREATE INDEX product_vtec_operational_key_idx ON product_vtec
    (office, phenomena, significance, etn, product_id) WHERE status = 'O';

-- Save the cleanup result before replacing the old merged projection.
CREATE TEMP TABLE previous_expirations ON COMMIT DROP AS
    SELECT office, phenomena, significance, etn, latest_product_id, last_updated_at
    FROM incidents WHERE current_status = 'expired';
DELETE FROM incidents;
ALTER TABLE incidents DROP CONSTRAINT incidents_pkey,
    ADD COLUMN event_year integer NOT NULL,
    ADD PRIMARY KEY (office, phenomena, significance, etn, event_year);

-- Recompute one locked tuple from the same retained records on upgrade and live replacement.
CREATE FUNCTION rebuild_incident_history(o text, ph text, sig text, number bigint, incoming bigint)
RETURNS TABLE(snapshot incidents, created boolean) LANGUAGE plpgsql AS $$
DECLARE
    -- One operational product with all of its matching segments combined.
    item record;
    -- Resolved year for this product, in UTC.
    yr integer;
    -- Last source state for the resolved year.
    previous incident_history;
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
        SELECT product_id, source_timestamp_utc, to_timestamp(source_timestamp_utc) AS issued,
               min(begin_utc) AS starts, max(end_utc) AS ends, bool_or(action='NEW') AS is_new,
               (array_agg(action ORDER BY v.id DESC))[1] AS last_action,
               (array_agg(CASE WHEN action IN ('NEW','CON','EXT','EXA','EXB') THEN 'active'
                               WHEN action='CAN' THEN 'cancelled' WHEN action='EXP' THEN 'expired'
                               WHEN action='UPG' THEN 'upgraded' END ORDER BY v.id DESC)
                 FILTER (WHERE action IN ('NEW','CON','EXT','EXA','EXB','CAN','EXP','UPG')))[1] AS status
        FROM product_vtec v JOIN products p ON p.id=v.product_id
        WHERE v.status='O' AND (v.office,v.phenomena,v.significance,v.etn) = (o,ph,sig,number)
        GROUP BY product_id,source_timestamp_utc ORDER BY source_timestamp_utc,product_id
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
        SELECT * INTO previous FROM incident_history
        WHERE (office,phenomena,significance,etn,event_year) = (o,ph,sig,number,yr)
        ORDER BY source_timestamp_utc DESC, product_id DESC LIMIT 1;
        IF item.status IS NULL AND NOT FOUND THEN CONTINUE; END IF;
        INSERT INTO incident_history VALUES (o,ph,sig,number,yr,item.product_id,item.source_timestamp_utc,
            coalesce(previous.first_product_id,item.product_id),coalesce(item.status,previous.source_status),
            item.last_action,item.starts,item.ends);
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

-- No source events or deliveries are created by the migration.
DO $$
DECLARE
    -- Four-part tuple whose products can span multiple issuance years.
    k record;
    -- Count legacy snapshots without a surviving matching product.
    unmatched bigint;
BEGIN
    FOR k IN SELECT DISTINCT office,phenomena,significance,etn FROM product_vtec WHERE status='O' LOOP
        PERFORM rebuild_incident_history(k.office,k.phenomena,k.significance,k.etn,NULL);
    END LOOP;
    UPDATE incidents i SET current_status='expired',last_updated_at=e.last_updated_at
    FROM previous_expirations e WHERE (i.office,i.phenomena,i.significance,i.etn,i.latest_product_id)
        = (e.office,e.phenomena,e.significance,e.etn,e.latest_product_id) AND i.current_status IN ('active','expired');

    WITH legacy AS (
        SELECT id,payload_json->'incident' AS s,payload_json->>'action' AS action
        FROM alerting.source_events WHERE source_kind='incident_change'
    ), resolved AS (
        SELECT l.*,h.event_year IS NULL AS fallback,coalesce(h.event_year,
            extract(year FROM (s->>'latest_product_timestamp_utc')::timestamptz AT TIME ZONE 'UTC')::integer) AS yr
        FROM legacy l LEFT JOIN incident_history h ON h.product_id=(s->>'latest_product_id')::bigint
          AND (h.office,h.phenomena,h.significance,h.etn) = (s->>'office',s->>'phenomena',s->>'significance',(s->>'etn')::bigint)
    ), patched AS (
        UPDATE alerting.source_events e SET payload_json=jsonb_set(e.payload_json,'{incident,event_year}',to_jsonb(r.yr)),
          source_id=(s->>'office')||'/'||(s->>'phenomena')||'/'||(s->>'significance')||'/'||(s->>'etn')||'/'||r.yr||':'||r.action
        FROM resolved r WHERE e.id=r.id RETURNING r.fallback
    ) SELECT count(*) INTO unmatched FROM patched WHERE fallback;
    RAISE NOTICE 'Incident snapshots assigned by issue year: %', unmatched;
END $$;
