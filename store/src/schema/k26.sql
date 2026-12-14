-- Same search path and snapshot as K24. Check definitions, not generated
-- names or just whether some constraint mentions the new kind. In particular
-- an old K25 allow-list, a NOT VALID check, or a same-name no-op must fail.
WITH ledger AS (
    -- The K10 restore contract depends on the exact column layout. Do not
    -- depend on table/index OIDs, generated names, or application data.
    SELECT string_agg(
        CASE WHEN a.attidentity='a' THEN '!' WHEN a.attidentity<>'' THEN 'X' ELSE '' END
        || CASE WHEN a.attnotnull THEN '' ELSE '?' END || a.attname || ':' || t.typname,
        ' ' ORDER BY a.attnum) AS shape
    FROM pg_class c
    JOIN pg_attribute a ON a.attrelid=c.oid AND a.attnum>0 AND NOT a.attisdropped
    JOIN pg_type t ON t.oid=a.atttypid
    WHERE c.oid=to_regclass('v2.document_prints') AND c.relkind='r' AND c.relpersistence='p'
      AND NOT c.relrowsecurity AND NOT c.relispartition AND NOT c.relhassubclass
    HAVING bool_and(a.attgenerated='' AND a.atttypmod=-1 AND t.typnamespace='pg_catalog'::regnamespace)
), checks AS (
    SELECT pg_get_expr(c.conbin,c.conrelid,true) AS expr
    FROM pg_constraint c
    WHERE c.conrelid=to_regclass('v2.document_prints') AND c.contype='c'
      AND c.convalidated AND coalesce(to_jsonb(c)->>'conenforced','true')='true'
), required(expr) AS (VALUES
    ($$kind = ANY (ARRAY['exam'::text, 'prescription'::text, 'lab'::text, 'imaging'::text, 'service_receipt'::text, 'drug_receipt'::text, 'cls_order'::text, 'cls_receipt'::text, 'refund'::text, 'service_refund'::text, 'drug_refund'::text, 'settlement'::text, 'appointment'::text, 'ksk_receipt'::text, 'ksk_form03'::text])$$),
    ($$kind <> 'ksk_form03'::text OR paper = 'A4'::text$$),
    ($$kind = 'appointment'::text OR (visit_id IS NULL) = (kind = ANY (ARRAY['settlement'::text, 'ksk_receipt'::text]))$$)
)
SELECT NOT EXISTS (TABLE required EXCEPT TABLE checks)
   AND EXISTS (SELECT FROM ledger WHERE shape =
       '!id:int8 kind:text document_id:int8 ?visit_id:int8 paper:text revision:text print_number:int8 actor_id:int8 printed_at:timestamptz snapshot:jsonb')
   AND EXISTS (SELECT FROM pg_constraint c JOIN pg_index i ON i.indexrelid=c.conindid
        WHERE c.conrelid=to_regclass('v2.document_prints') AND c.contype='u'
          AND pg_get_constraintdef(c.oid)='UNIQUE (kind, document_id, print_number)'
          AND i.indisvalid AND i.indisready AND i.indislive AND i.indisunique AND i.indimmediate)
   AND EXISTS (SELECT FROM pg_trigger t WHERE t.tgrelid=to_regclass('v2.document_prints')
        AND t.tgfoid=to_regprocedure('v2.reject_record_change()')
        AND NOT t.tgisinternal AND t.tgenabled IN ('O','A') AND t.tgtype=58
        AND t.tgnargs=0 AND t.tgattr=''::int2vector AND t.tgqual IS NULL)
