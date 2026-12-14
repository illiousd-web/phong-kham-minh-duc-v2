-- Run with search_path = pg_catalog, under the startup locks. Compare
-- requirements, not a dump: no physical OIDs, generated constraint names,
-- index names, storage settings, unrelated tables, or row data.
WITH required_layout(tbl, shape) AS (VALUES
    -- K10 column order. ! = GENERATED ALWAYS AS IDENTITY, ? = nullable.
    ('controlled_policies',
     'drug_code:text version:int8 group_code:text ?max_quantity:int8 reason:text actor_id:int8 created_at:timestamptz=v2.clinic_now() catalog_revision:int8 identity_snapshot:jsonb reconfirmed:bool=false'),
    ('controlled_ledger',
     '!id:int8 drug_code:text lot_id:int8 policy_version:int8 ?entry_id:int8 kind:text prior_balance:int8 delta:int8 balance:int8 actor_id:int8 created_at:timestamptz ?opening_entry_id:int8'),
    ('controlled_identity_events',
     'drug_code:text policy_version:int8 observed_revision:int8 observed_identity:jsonb occurred_at:timestamptz=v2.clinic_now() reason:text')
), present_layout AS (
    SELECT r.tbl, string_agg(
        CASE WHEN a.attidentity='a' THEN '!' WHEN a.attidentity<>'' THEN 'X' ELSE '' END
        || CASE WHEN a.attnotnull THEN '' ELSE '?' END || a.attname || ':' || t.typname
        || coalesce('=' || pg_get_expr(d.adbin,d.adrelid),''),
        ' ' ORDER BY a.attnum)
    FROM required_layout r
    JOIN pg_class c ON c.oid=to_regclass('v2.'||r.tbl)
    JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
    JOIN pg_type t ON t.oid=a.atttypid AND t.typnamespace='pg_catalog'::regnamespace
    LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
    WHERE c.relkind='r' AND c.relpersistence='p' AND NOT c.relrowsecurity
      AND NOT c.relispartition AND NOT c.relhassubclass
      AND a.atttypmod=-1 AND a.attgenerated=''
    GROUP BY r.tbl
), required_keys(tbl, definition) AS (VALUES
    ('controlled_policies', 'PRIMARY KEY (drug_code, version)'),
    ('controlled_policies', 'FOREIGN KEY (drug_code) REFERENCES v2.drugs(code)'),
    ('controlled_policies', 'FOREIGN KEY (actor_id) REFERENCES v2.users(id)'),
    ('controlled_ledger', 'PRIMARY KEY (id)'),
    ('controlled_ledger', 'FOREIGN KEY (actor_id) REFERENCES v2.users(id)'),
    ('controlled_ledger', 'FOREIGN KEY (drug_code, policy_version) REFERENCES v2.controlled_policies(drug_code, version)'),
    ('controlled_ledger', 'FOREIGN KEY (lot_id, drug_code) REFERENCES v2.stock_lots(id, drug_code)'),
    ('controlled_ledger', 'FOREIGN KEY (entry_id, lot_id, balance) REFERENCES v2.stock_entries(id, lot_id, balance)'),
    ('controlled_ledger', 'FOREIGN KEY (opening_entry_id, lot_id, balance) REFERENCES v2.stock_entries(id, lot_id, balance)'),
    ('controlled_identity_events', 'PRIMARY KEY (drug_code, policy_version)'),
    ('controlled_identity_events', 'FOREIGN KEY (drug_code, policy_version) REFERENCES v2.controlled_policies(drug_code, version)')
), constraints AS (
    SELECT t.relname::text AS tbl, c.*
    FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid
    WHERE t.relnamespace='v2'::regnamespace
      AND (t.relname IN (SELECT tbl FROM required_layout) OR t.relname='request_receipts')
      AND c.convalidated AND NOT c.condeferrable
      -- PostgreSQL 18 adds NOT ENFORCED. Older supported majors lack this column.
      AND coalesce(to_jsonb(c)->>'conenforced','true')='true'
), present_keys AS (
    SELECT c.tbl, pg_get_constraintdef(c.oid)
    FROM constraints c JOIN pg_index i ON i.indexrelid=c.conindid
    WHERE c.contype IN ('p','f') AND i.indisvalid AND i.indisready AND i.indislive
      AND i.indisunique AND i.indimmediate
      AND NOT EXISTS (SELECT FROM pg_trigger t
                      WHERE t.tgconstraint=c.oid AND t.tgenabled NOT IN ('O','A'))
), required_checks(tbl, expression) AS (VALUES
    ('controlled_policies', 'version > 0'),
    ('controlled_policies', 'max_quantity > 0'),
    ('controlled_policies', 'length(btrim(reason)) >= 1 AND length(btrim(reason)) <= 500'),
    ('controlled_policies', $$group_code = ANY (ARRAY['narcotic', 'psychotropic', 'precursor', 'radioactive', 'combination_narcotic', 'combination_psychotropic', 'combination_precursor', 'toxic', 'restricted'])$$),
    ('controlled_policies', $$catalog_revision > 0 AND identity_snapshot ?& ARRAY['revision', 'ingredients', 'ingredient_keys', 'strength', 'strength_key', 'stock_unit', 'verified']
        AND (identity_snapshot -> 'revision') = to_jsonb(catalog_revision)
        AND jsonb_typeof(identity_snapshot -> 'ingredients') = 'array'
        AND jsonb_typeof(identity_snapshot -> 'ingredient_keys') = 'array'
        AND jsonb_typeof(identity_snapshot -> 'strength_key') = 'string'
        AND jsonb_typeof(identity_snapshot -> 'verified') = 'boolean'$$),
    ('controlled_policies', 'NOT reconfirmed OR version > 1'),
    ('controlled_ledger', $$kind = ANY (ARRAY['opening', 'receive', 'issue', 'adjust', 'dispose', 'reverse'])$$),
    ('controlled_ledger', 'prior_balance >= 0'),
    ('controlled_ledger', 'balance >= 0 AND balance = (prior_balance + delta)'),
    ('controlled_ledger', $$CASE WHEN kind = 'opening' THEN entry_id IS NULL AND opening_entry_id IS NOT NULL
        AND policy_version = 1 AND prior_balance = 0 ELSE entry_id IS NOT NULL AND opening_entry_id IS NULL AND delta <> 0 END$$),
    ('controlled_identity_events', 'observed_revision > 0'),
    ('controlled_identity_events', $$observed_identity ? 'revision' AND (observed_identity -> 'revision') = to_jsonb(observed_revision)$$),
    ('controlled_identity_events', $$reason = ANY (ARRAY['legacy_binding', 'identity_changed'])$$)
), present_checks AS (
    SELECT c.tbl, btrim(regexp_replace(replace(pg_get_expr(c.conbin,c.conrelid,true),
        '::text',''), '[[:space:]]+', ' ', 'g')) AS expression
    FROM constraints c WHERE c.contype='c'
), required_indexes(keys, opts, unique_key) AS (VALUES
    ('COALESCE(entry_id, opening_entry_id)', '0', true),
    ('drug_code,created_at,id', '0 0 0', false),
    ('lot_id,id', '0 3', false) -- DESC NULLS FIRST on id
), present_indexes AS (
    SELECT (SELECT string_agg(pg_get_indexdef(i.indexrelid,k,true),',' ORDER BY k)
            FROM generate_series(1,i.indnkeyatts) k),
           i.indoption::text, i.indisunique
    FROM pg_index i JOIN pg_class t ON t.oid=i.indexrelid JOIN pg_am m ON m.oid=t.relam
    WHERE i.indrelid=to_regclass('v2.controlled_ledger') AND m.amname='btree'
      AND i.indisvalid AND i.indisready AND i.indislive AND i.indimmediate AND i.indpred IS NULL
), required_triggers(tbl, name, func, bits, deferred) AS (VALUES
    -- tgtype: ROW=1 BEFORE=2 INSERT=4 DELETE=8 UPDATE=16 TRUNCATE=32
    ('controlled_policies','keep_controlled_policies','reject_record_change',58,false),
    ('controlled_policies','check_controlled_policy','guard_controlled_policy',7,false),
    ('controlled_policies','bind_controlled_policy','bind_controlled_policy',7,false),
    ('controlled_policies','open_controlled_lots','open_controlled_lots',5,false),
    ('controlled_ledger','keep_controlled_ledger','reject_record_change',58,false),
    ('controlled_ledger','check_controlled_row','guard_controlled_row',7,false),
    ('controlled_identity_events','keep_controlled_identity_events','reject_record_change',58,false),
    ('drugs','check_controlled_drug','check_controlled_catalog',17,true),
    ('drug_ingredients','check_controlled_ingredient','check_controlled_catalog',29,true),
    ('stock_entries','post_controlled_entry','post_controlled_entry',5,false)
), required_functions(signature, result, language, volatility) AS (VALUES
    ('reject_record_change()','trigger','plpgsql','v'),
    ('guard_controlled_policy()','trigger','plpgsql','v'),
    ('open_controlled_lots()','trigger','plpgsql','v'),
    ('guard_controlled_row()','trigger','plpgsql','v'),
    ('controlled_identity(text)','jsonb','sql','s'),
    ('controlled_same_identity(jsonb,jsonb)','boolean','sql','i'),
    ('controlled_reconfirmation_required(text)','boolean','sql','s'),
    ('controlled_note_identity_change(text)','void','plpgsql','v'),
    ('check_controlled_catalog()','trigger','plpgsql','v'),
    ('bind_controlled_policy()','trigger','plpgsql','v'),
    ('controlled_issue_status(text,bigint)','text','sql','v'),
    ('post_controlled_entry()','trigger','plpgsql','v')
)
SELECT r.signature, p.prosrc
FROM required_functions r
LEFT JOIN pg_proc p ON p.oid=to_regprocedure('v2.'||r.signature)
    AND p.prorettype=to_regtype(r.result) AND p.prokind='f' AND p.provolatile::text=r.volatility
    AND p.prolang=(SELECT oid FROM pg_language WHERE lanname=r.language)
    AND NOT p.prosecdef AND NOT p.proisstrict AND NOT p.proretset
    AND p.proconfig IS NULL AND p.prosqlbody IS NULL
WHERE current_setting('session_replication_role')<>'replica'
  AND NOT EXISTS (TABLE required_layout EXCEPT TABLE present_layout)
  AND NOT EXISTS (TABLE required_keys EXCEPT TABLE present_keys)
  AND NOT EXISTS (SELECT tbl, regexp_replace(expression,'[[:space:]]+',' ','g')
                  FROM required_checks EXCEPT TABLE present_checks)
  -- Match an actual allow-list member, not just a string in a condition.
  AND EXISTS (SELECT FROM present_checks WHERE tbl='request_receipts'
              AND expression ~ $$^operation = ANY \(ARRAY\[('[a-z0-9_./-]+', )*'controlled\.policy'(, '[a-z0-9_./-]+')*\]\)$$)
  AND NOT EXISTS (TABLE required_indexes EXCEPT TABLE present_indexes)
  AND NOT EXISTS (
      SELECT FROM required_triggers e WHERE NOT EXISTS (
          SELECT FROM pg_trigger t
          WHERE t.tgrelid=to_regclass('v2.'||e.tbl) AND t.tgname=e.name
            AND t.tgfoid=to_regprocedure('v2.'||e.func||'()')
            AND NOT t.tgisinternal AND t.tgenabled IN ('O','A') AND t.tgtype=e.bits
            AND t.tgdeferrable=e.deferred AND t.tginitdeferred=e.deferred
            AND t.tgnargs=0 AND t.tgattr=''::int2vector
            AND CASE WHEN e.name='open_controlled_lots'
                     THEN pg_get_triggerdef(t.oid,true) LIKE '% WHEN (new.version = 1) EXECUTE %'
                     ELSE t.tgqual IS NULL END
      )
  )
