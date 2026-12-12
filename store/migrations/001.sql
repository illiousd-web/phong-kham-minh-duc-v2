CREATE SCHEMA v2;
CREATE TABLE v2.schema_migrations (
    version integer PRIMARY KEY CHECK (version > 0)
);
