-- ECG PDFs are private, immutable attachments to a performed imaging case.
-- Canonical base64 (not bytea's hex) keeps a maximum file within K10's 8 MiB row bound.
CREATE TABLE v2.ecg_files (
    id text PRIMARY KEY CHECK (id ~ '^[0-9a-f]{32}$'),
    order_id bigint NOT NULL REFERENCES v2.imaging_cases,
    position integer NOT NULL CHECK (position BETWEEN 1 AND 3),
    file_name text NOT NULL CHECK (length(file_name) BETWEEN 5 AND 255),
    byte_size integer NOT NULL CHECK (byte_size BETWEEN 1 AND 5242880),
    pages integer NOT NULL CHECK (pages BETWEEN 1 AND 20),
    sha256 text NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    uploaded_by bigint NOT NULL REFERENCES v2.users,
    uploaded_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    data_base64 text NOT NULL CHECK (octet_length(data_base64) = ((byte_size+2)/3)*4
        AND octet_length(decode(data_base64,'base64'))=byte_size),
    UNIQUE (order_id,position),
    UNIQUE (order_id,sha256)
);
CREATE TRIGGER keep_ecg_files BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.ecg_files FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

-- The immutable row carries the audit details; no PDF bytes or names in system logs.
ALTER TABLE v2.audit_log ADD COLUMN ecg_file_id text REFERENCES v2.ecg_files,
    ADD CHECK ((ecg_file_id IS NOT NULL) =
        (action IN ('ecg.upload','ecg.view','ecg.download','ecg.integrity_failed')));
