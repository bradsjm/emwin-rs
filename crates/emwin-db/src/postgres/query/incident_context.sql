-- The requested key is $1..$5, and $6 is the inclusive cutoff.
WITH anchor AS (
    SELECT incident_cyclone($1,$2,$3,$4,$5,$6) AS cyclone
    WHERE EXISTS (SELECT FROM incident_history
        WHERE (office,phenomena,significance,etn,event_year)=($1,$2,$3,$4,$5)
        AND source_timestamp_utc<=extract(epoch FROM $6::timestamptz))
), members AS (
    SELECT $1 AS office,$2 AS phenomena,$3 AS significance,$4 AS etn,$5 AS event_year FROM anchor
    UNION
    SELECT DISTINCT office,phenomena,significance,etn,event_year
    FROM incident_area_history a, anchor
    WHERE a.cyclone_id=anchor.cyclone->>'id' AND a.source_timestamp_utc<=extract(epoch FROM $6::timestamptz)
      AND incident_cyclone(office,phenomena,significance,etn,event_year,$6)->>'id'=a.cyclone_id
), timeline AS (
    SELECT h.product_id,h.source_timestamp_utc,to_jsonb(k) AS incident,
           h.source_status AS status,h.latest_vtec_action AS action
    FROM incident_history h JOIN members k USING(office,phenomena,significance,etn,event_year)
    WHERE h.source_timestamp_utc<=extract(epoch FROM $6::timestamptz)
    ORDER BY h.source_timestamp_utc DESC,h.product_id DESC,office DESC,phenomena DESC,significance DESC,etn DESC,event_year DESC
    LIMIT 501
), reports AS NOT MATERIALIZED (
    -- Bind points and polygons to the same active source segment, independent of county count.
    SELECT DISTINCT a.office,a.phenomena,a.significance,a.etn,a.event_year,m.product_id,m.segment_index,
        m.time_utc,m.speed_kt,m.direction_degrees,m.path_geom
    FROM incident_area_history a JOIN product_time_mot_loc m USING(product_id,segment_index)
    WHERE $2 IN ('TO','SV') AND $3='W' AND a.phenomena=$2 AND a.significance='W'
        AND a.source_status='active' AND a.source_timestamp_utc<=extract(epoch FROM $6::timestamptz)
        AND m.time_utc<=$6 AND m.speed_kt>0 AND GeometryType(m.path_geom)='POINT'
), pairs AS (
    SELECT b.office,b.phenomena,b.significance,b.etn,b.event_year,
        a.time_utc AS source_utc,b.time_utc AS target_utc,
        CASE WHEN a.time_utc<b.time_utc THEN a.path_geom ELSE b.path_geom END AS origin,
        CASE WHEN a.time_utc<b.time_utc THEN a.speed_kt ELSE b.speed_kt END AS speed,
        CASE WHEN a.time_utc<b.time_utc THEN a.direction_degrees ELSE b.direction_degrees END AS bearing,
        CASE WHEN a.time_utc<b.time_utc THEN b.path_geom ELSE a.path_geom END AS later
    FROM reports a JOIN reports b ON b.time_utc BETWEEN a.time_utc-interval '30 min' AND a.time_utc+interval '30 min'
    WHERE (a.office,a.etn,a.event_year)=($1,$4,$5) AND (b.office,b.etn,b.event_year)<>($1,$4,$5)
        AND abs(extract(epoch FROM b.time_utc-a.time_utc))>=60 AND abs(b.speed_kt-a.speed_kt)<=20
        AND (abs(b.direction_degrees-a.direction_degrees)<=30 OR abs(b.direction_degrees-a.direction_degrees)>=330)
        AND EXISTS (SELECT FROM product_polygons x,product_polygons y
            WHERE (x.product_id,x.segment_index)=(a.product_id,a.segment_index)
              AND (y.product_id,y.segment_index)=(b.product_id,b.segment_index)
              AND ST_Intersects(ST_MakeValid(x.polygon_geom),ST_MakeValid(y.polygon_geom)))
), projected AS (
    SELECT office,phenomena,significance,etn,event_year,source_utc,target_utc,
        ST_Distance(later::geography,ST_Project(origin::geography,
          speed*1852.0*abs(extract(epoch FROM target_utc-source_utc))/3600.0,
          radians(bearing+180))) AS separation_m FROM pairs
), closest AS (
    SELECT DISTINCT ON (office,etn,event_year) * FROM projected WHERE separation_m<=15000
    ORDER BY office,etn,event_year,separation_m,source_utc,target_utc
), links AS (
    SELECT jsonb_build_object('office',office,'phenomena',phenomena,'significance',significance,
             'etn',etn,'event_year',event_year) AS incident,source_utc,target_utc,separation_m
    FROM closest ORDER BY separation_m,office,etn,event_year LIMIT 11
)
SELECT cyclone,ARRAY(SELECT to_jsonb(t) FROM timeline t) AS timeline,
       ARRAY(SELECT to_jsonb(l) FROM links l) AS links FROM anchor
