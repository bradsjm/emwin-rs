-- Cache only the NWS areas used by local bulletins. Fire and public zones can share a code.
CREATE TABLE nws_boundaries (
    ugc_code text NOT NULL,
    fire boolean NOT NULL,
    edition date NOT NULL,
    geom geometry(MultiPolygon,4326) NOT NULL CHECK (ST_IsValid(geom) AND NOT ST_IsEmpty(geom)),
    PRIMARY KEY (ugc_code,fire)
);
