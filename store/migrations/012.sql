-- K15. One append-only namespace, including reversals and cancelled receipts.
-- The explicit migration runner stages and checks existing K13 rows under
-- lock before executing this DDL. Restore recreates an empty schema instead.
-- Refuse a standalone SQL replay over live historical references: only the
-- migration runner can compute the exact same Unicode keys as the API.
DO $$
BEGIN
    IF to_regclass('pg_temp.k15_references') IS NULL AND
       (EXISTS (SELECT FROM v2.payments WHERE transaction_code IS NOT NULL)
        OR EXISTS (SELECT FROM v2.bill_adjustments WHERE transaction_code IS NOT NULL))
    THEN
        RAISE EXCEPTION 'Use the explicit migrate command for existing transfer references';
    END IF;
END;
$$;
CREATE TABLE v2.transfer_references (
    code_key text COLLATE "C" PRIMARY KEY CHECK (code_key <> ''),
    original text COLLATE "C" NOT NULL CHECK (length(btrim(original)) BETWEEN 1 AND 100),
    source text NOT NULL CHECK (source IN ('service_payment','service_refund','drug_sale','drug_refund')),
    record_id bigint NOT NULL CHECK (record_id > 0),
    UNIQUE (source,record_id)
);
CREATE TRIGGER keep_transfer BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.transfer_references
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

-- Deferring lets inserts with generated IDs claim the reference in the same
-- transaction. A missed claim (including from an older server) fails closed.
CREATE FUNCTION v2.require_transfer() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS (
        SELECT FROM v2.transfer_references
        WHERE source = TG_ARGV[0] AND record_id = (to_jsonb(NEW)->>TG_ARGV[1])::bigint
          AND original = NEW.transaction_code COLLATE "C"
    ) THEN
        RAISE EXCEPTION 'Missing transfer reference' USING ERRCODE = '23503';
    END IF;
    RETURN NULL;
END;
$$;
CREATE CONSTRAINT TRIGGER require_transfer AFTER INSERT ON v2.payments
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.transaction_code IS NOT NULL)
    EXECUTE FUNCTION v2.require_transfer('service_payment','bill_id');
CREATE CONSTRAINT TRIGGER require_transfer AFTER INSERT ON v2.bill_adjustments
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.transaction_code IS NOT NULL)
    EXECUTE FUNCTION v2.require_transfer('service_refund','bill_id');
