-- K15: sales consume stock once, through the K14 lot chain. The permanent
-- link is authoritative, not the human-readable stock document number.
CREATE TABLE v2.stock_sale_issues (
    sale_id bigint REFERENCES v2.drug_sales,
    drug_code text,
    document_id bigint NOT NULL UNIQUE,
    PRIMARY KEY (sale_id,drug_code),
    UNIQUE (sale_id,document_id),
    FOREIGN KEY (document_id,drug_code) REFERENCES v2.stock_documents(id,drug_code)
);

-- Separate, non-stock subledger. Each row links one approved refund to
-- exactly the sale's original K14 issue and lot. Returned units never
-- re-enter the lot chain and disposal does not deduct them a second time.
ALTER TABLE v2.drug_refunds ADD UNIQUE (id,sale_id);
CREATE TABLE v2.stock_return_disposals (
    refund_id bigint,
    sale_id bigint NOT NULL,
    document_id bigint NOT NULL,
    lot_id bigint,
    quantity bigint NOT NULL CHECK (quantity>0),
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    PRIMARY KEY (refund_id,lot_id),
    FOREIGN KEY (refund_id,sale_id) REFERENCES v2.drug_refunds(id,sale_id),
    FOREIGN KEY (sale_id,document_id) REFERENCES v2.stock_sale_issues(sale_id,document_id),
    FOREIGN KEY (document_id,lot_id) REFERENCES v2.stock_entries(document_id,lot_id)
);
CREATE INDEX stock_return_by_issue ON v2.stock_return_disposals(document_id,lot_id);
CREATE TABLE v2.stock_disposal_acknowledgments (
    refund_id bigint PRIMARY KEY REFERENCES v2.drug_refunds,
    actor_id bigint NOT NULL REFERENCES v2.users,
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now()
);
DO $$
DECLARE t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['stock_sale_issues','stock_return_disposals','stock_disposal_acknowledgments'] LOOP
        EXECUTE format('CREATE TRIGGER keep_stock BEFORE UPDATE OR DELETE OR TRUNCATE
            ON v2.%I FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change()', t);
    END LOOP;
END;
$$;

-- A future writer cannot commit a sale with missing/extra lots or a refund
-- without the matching non-stock disposal. Check at commit because the
-- parent id is generated first and K10 restores the ledgers in FK order.
CREATE FUNCTION v2.require_stock_postings() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (
        WITH expected AS (
            SELECT l.drug_code,p.lot_id,p.quantity,l.quantity AS line_total
            FROM jsonb_to_recordset(NEW.lines) l(drug_code text,quantity bigint,lots jsonb)
            LEFT JOIN LATERAL jsonb_to_recordset(l.lots) p(lot_id bigint,quantity bigint) ON true
        ), movements AS (
            SELECT i.drug_code,e.lot_id,-e.delta AS quantity,-d.delta AS issue_total
            FROM v2.stock_sale_issues i JOIN v2.stock_documents d ON d.id=i.document_id
            JOIN v2.stock_entries e ON e.document_id=i.document_id
            WHERE TG_TABLE_NAME='drug_sales' AND i.sale_id=NEW.id
              AND d.kind='issue' AND d.actor_id=NEW.actor_id
            UNION ALL
            SELECT i.drug_code,r.lot_id,r.quantity,NULL::bigint
            FROM v2.stock_return_disposals r JOIN v2.stock_sale_issues i ON i.document_id=r.document_id
            WHERE TG_TABLE_NAME='drug_refunds' AND r.refund_id=NEW.id
        ), posted AS (
            SELECT *,sum(quantity) OVER (PARTITION BY drug_code)::bigint AS line_total
            FROM movements
        )
        (SELECT * FROM expected EXCEPT ALL SELECT drug_code,lot_id,quantity,line_total FROM posted)
        UNION ALL
        (SELECT drug_code,lot_id,quantity,line_total FROM posted EXCEPT ALL SELECT * FROM expected)
        UNION ALL
        SELECT drug_code,lot_id,quantity,line_total FROM posted WHERE quantity<=0 OR line_total<>issue_total
    ) THEN
        RAISE EXCEPTION 'K15 stock postings do not match receipt' USING ERRCODE='23514';
    END IF;
    RETURN NULL;
END;
$$;
CREATE CONSTRAINT TRIGGER require_stock_postings AFTER INSERT ON v2.drug_sales
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION v2.require_stock_postings();
CREATE CONSTRAINT TRIGGER require_stock_postings AFTER INSERT ON v2.drug_refunds
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION v2.require_stock_postings();
