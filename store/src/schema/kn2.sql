WITH relation AS (
    SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
    WHERE n.nspname='v2' AND c.relname='legacy_binding' AND c.relkind='r'
), expected(name, type) AS (VALUES
    ('singleton','boolean'),('database_name','text'),('database_oid','bigint'),
    ('schema_oid','bigint'),('system_identifier','bigint'),('nonce','bytea'),('tag','bytea')
), required_check(expression) AS (VALUES
    ('CHECK (singleton)'),
    ('CHECK ((octet_length(nonce) = 32))'),
    ('CHECK ((octet_length(tag) = 32))')
)
SELECT EXISTS(SELECT FROM relation)
 AND NOT EXISTS (
    SELECT FROM expected e
    WHERE NOT EXISTS (
        SELECT FROM pg_attribute a JOIN relation r ON r.oid=a.attrelid
        WHERE a.attnum>0 AND NOT a.attisdropped AND a.attname=e.name
          AND a.attnotnull AND format_type(a.atttypid,a.atttypmod)=e.type
    )
 )
 AND EXISTS (
    SELECT FROM pg_constraint c JOIN relation r ON r.oid=c.conrelid
    WHERE c.contype='p' AND c.convalidated
      AND pg_get_constraintdef(c.oid)='PRIMARY KEY (singleton)'
 )
 AND NOT EXISTS (
    SELECT FROM required_check e WHERE NOT EXISTS (
        SELECT FROM pg_constraint c JOIN relation r ON r.oid=c.conrelid
        WHERE c.contype='c' AND c.convalidated AND pg_get_constraintdef(c.oid)=e.expression
    )
 )
