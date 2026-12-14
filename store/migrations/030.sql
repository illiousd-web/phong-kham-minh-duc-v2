-- KN2: trusted database binding. Populated in this migration transaction
-- by the owner CLI with an external integrity key. Runtime has SELECT only.
CREATE TABLE v2.legacy_binding (
    singleton boolean NOT NULL PRIMARY KEY CHECK (singleton),
    database_name text NOT NULL,
    database_oid bigint NOT NULL,
    schema_oid bigint NOT NULL,
    system_identifier bigint NOT NULL,
    nonce bytea NOT NULL CHECK (octet_length(nonce) = 32),
    tag bytea NOT NULL CHECK (octet_length(tag) = 32)
);
REVOKE ALL ON v2.legacy_binding FROM PUBLIC;
