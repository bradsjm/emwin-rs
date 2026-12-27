-- Weather Wire can issue multiple messages for one filename in one second.
-- Unidentified messages and QBT retain the shared filename and timestamp key.
CREATE UNIQUE INDEX products_source_identity_idx ON products
    (filename, source_timestamp_utc,
        (CASE WHEN source_receiver = 'wxwire' THEN COALESCE(source_message_id, '') ELSE '' END));

ALTER TABLE products DROP CONSTRAINT products_filename_source_timestamp_key;
