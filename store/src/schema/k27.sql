-- Evaluate under the same catalog snapshot and pg_catalog-only search path
-- as K24/K26. No writes or calls to application routines during readiness.
WITH layout AS (
    SELECT string_agg(a.attname || ':' || t.typname
        || coalesce('=' || pg_get_expr(d.adbin,d.adrelid),''), ' ' ORDER BY a.attnum) AS shape
    FROM pg_class c
    JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
    JOIN pg_type t ON t.oid=a.atttypid
    LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
    WHERE c.oid=to_regclass('v2.ksk_contract_settlements') AND c.relkind='r'
      AND c.relpersistence='p' AND NOT c.relrowsecurity AND NOT c.relispartition AND NOT c.relhassubclass
    HAVING bool_and(a.attnotnull AND a.attidentity='' AND a.attgenerated=''
        AND a.atttypmod=-1 AND t.typnamespace='pg_catalog'::regnamespace
        AND (a.attname<>'source_version' OR a.attcollation='"C"'::regcollation))
), constraints AS (
    SELECT t.relname AS tbl, c.*
    FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid
    WHERE t.relnamespace='v2'::regnamespace
      AND t.relname IN ('ksk_contract_settlements','ksk_postings','ksk_events','request_receipts')
      AND c.convalidated AND NOT c.condeferrable
      AND coalesce(to_jsonb(c)->>'conenforced','true')='true'
), required_keys(tbl, definition) AS (VALUES
    ('ksk_contract_settlements','PRIMARY KEY (contract_id)'),
    ('ksk_contract_settlements','FOREIGN KEY (contract_id) REFERENCES v2.ksk_contracts(id)'),
    ('ksk_contract_settlements','FOREIGN KEY (actor_id) REFERENCES v2.users(id)'),
    -- K25 already indexes postings in batch order for contract totals.
    ('ksk_postings','UNIQUE (batch_id, id)'),
    ('request_receipts','PRIMARY KEY (actor_id, operation, key_hash)')
), present_keys AS (
    SELECT c.tbl::text, pg_get_constraintdef(c.oid)
    FROM constraints c JOIN pg_index i ON i.indexrelid=c.conindid
    WHERE c.contype IN ('p','f','u') AND i.indisvalid AND i.indisready
      AND i.indislive AND i.indisunique AND i.indimmediate
      AND NOT EXISTS (SELECT FROM pg_trigger t
                      WHERE t.tgconstraint=c.oid AND t.tgenabled NOT IN ('O','A'))
), checks AS (
    SELECT tbl, pg_get_expr(conbin,conrelid,true) AS expr
    FROM constraints WHERE contype='c'
), immutable AS (
    SELECT t.tgrelid FROM pg_trigger t
    WHERE t.tgfoid=to_regprocedure('v2.reject_record_change()')
      AND NOT t.tgisinternal AND t.tgenabled IN ('O','A') AND t.tgtype=58
      AND t.tgnargs=0 AND t.tgattr=''::int2vector AND t.tgqual IS NULL
)
SELECT EXISTS (SELECT FROM layout WHERE shape =
        'contract_id:int8 actor_id:int8 confirmed_at:timestamptz=v2.clinic_now() snapshot:jsonb source_version:text')
   AND NOT EXISTS (TABLE required_keys EXCEPT TABLE present_keys)
   AND EXISTS (SELECT FROM checks WHERE tbl='ksk_contract_settlements'
       AND expr=$$source_version ~ '^[0-9a-f]{64}$'::text$$)
   AND EXISTS (SELECT FROM checks WHERE tbl='ksk_contract_settlements'
       AND expr=$$jsonb_typeof(snapshot) = 'object'::text AND octet_length(snapshot::text) <= 1048576$$)
   AND EXISTS (SELECT FROM checks WHERE tbl='ksk_events'
       AND replace(expr,'::text','') ~ $$^action = ANY \(ARRAY\[('[a-z0-9_./-]+', )*'ksk\.confirm_settlement'(, '[a-z0-9_./-]+')*\]\)$$)
   AND EXISTS (SELECT FROM checks WHERE tbl='request_receipts'
       AND replace(expr,'::text','') ~ $$^operation = ANY \(ARRAY\[('[a-z0-9_./-]+', )*'ksk\.confirm_settlement'(, '[a-z0-9_./-]+')*\]\)$$)
   AND EXISTS (SELECT FROM immutable WHERE tgrelid=to_regclass('v2.ksk_contract_settlements'))
   AND EXISTS (SELECT FROM immutable WHERE tgrelid=to_regclass('v2.ksk_events'))
