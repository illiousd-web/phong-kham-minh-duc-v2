-- K24. A code without a policy is ordinary. Classifying it activates a
-- permanent chain of policy versions. NULL is deliberately NOT an unlimited
-- allowance. Neither regulatory values nor a real list are seeded here.
CREATE TABLE v2.controlled_policies (
    drug_code text NOT NULL REFERENCES v2.drugs(code),
    version bigint NOT NULL CHECK (version > 0),
    group_code text NOT NULL CHECK (group_code IN (
        'narcotic','psychotropic','precursor','radioactive','combination_narcotic',
        'combination_psychotropic','combination_precursor','toxic','restricted')),
    max_quantity bigint CHECK (max_quantity > 0),
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    actor_id bigint NOT NULL REFERENCES v2.users(id),
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    PRIMARY KEY (drug_code,version)
);
CREATE TRIGGER keep_controlled_policies BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.controlled_policies
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

-- The K14 lot chain is the only physical balance. A controlled row points
-- either to an actual movement, or to the tip captured at classification.
-- The latter is not another receipt. Historic documents, approvals, sale
-- references and reversal links stay on their immutable K14/K15 records.
CREATE TABLE v2.controlled_ledger (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    drug_code text NOT NULL,
    lot_id bigint NOT NULL,
    policy_version bigint NOT NULL,
    entry_id bigint,
    kind text NOT NULL CHECK (kind IN ('opening','receive','issue','adjust','dispose','reverse')),
    prior_balance bigint NOT NULL CHECK (prior_balance >= 0),
    delta bigint NOT NULL,
    balance bigint NOT NULL CHECK (balance >= 0 AND balance=prior_balance+delta),
    actor_id bigint NOT NULL REFERENCES v2.users(id),
    created_at timestamptz NOT NULL,
    opening_entry_id bigint,
    FOREIGN KEY (drug_code,policy_version) REFERENCES v2.controlled_policies,
    FOREIGN KEY (lot_id,drug_code) REFERENCES v2.stock_lots(id,drug_code),
    FOREIGN KEY (entry_id,lot_id,balance) REFERENCES v2.stock_entries(id,lot_id,balance),
    FOREIGN KEY (opening_entry_id,lot_id,balance) REFERENCES v2.stock_entries(id,lot_id,balance),
    CHECK (CASE WHEN kind='opening' THEN entry_id IS NULL AND opening_entry_id IS NOT NULL
                AND policy_version=1 AND prior_balance=0
           ELSE entry_id IS NOT NULL AND opening_entry_id IS NULL AND delta<>0 END)
);
CREATE UNIQUE INDEX controlled_origin ON v2.controlled_ledger(COALESCE(entry_id,opening_entry_id));
CREATE INDEX controlled_drug_period ON v2.controlled_ledger(drug_code,created_at,id);
CREATE INDEX controlled_lot_chain ON v2.controlled_ledger(lot_id,id DESC);
CREATE TRIGGER keep_controlled_ledger BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.controlled_ledger
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

-- Writers take this same K14 lock before reading either the lot or policy.
CREATE FUNCTION v2.guard_controlled_policy() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM 1 FROM v2.drugs WHERE code=NEW.drug_code FOR NO KEY UPDATE;
    IF NEW.version <> COALESCE((SELECT max(version) FROM v2.controlled_policies
                                WHERE drug_code=NEW.drug_code),0)+1
       OR (NEW.max_quantity IS NOT NULL AND NOT EXISTS
           (SELECT FROM v2.stock_units WHERE drug_code=NEW.drug_code)) THEN
        RAISE EXCEPTION 'Invalid controlled policy' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER check_controlled_policy BEFORE INSERT ON v2.controlled_policies
    FOR EACH ROW EXECUTE FUNCTION v2.guard_controlled_policy();

CREATE FUNCTION v2.open_controlled_lots() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO v2.controlled_ledger(drug_code,lot_id,policy_version,kind,prior_balance,
                                      delta,balance,actor_id,created_at,opening_entry_id)
    SELECT NEW.drug_code,l.id,NEW.version,'opening',0,e.balance,e.balance,NEW.actor_id,NEW.created_at,e.id
      FROM v2.stock_lots l CROSS JOIN LATERAL (
        SELECT id,balance FROM v2.stock_entries WHERE lot_id=l.id ORDER BY id DESC LIMIT 1
      ) e WHERE l.drug_code=NEW.drug_code ORDER BY l.id;
    RETURN NEW;
END;
$$;
CREATE TRIGGER open_controlled_lots AFTER INSERT ON v2.controlled_policies
    FOR EACH ROW WHEN (NEW.version=1) EXECUTE FUNCTION v2.open_controlled_lots();

-- Per-document ceiling in the drug's frozen smallest unit, never per FEFO lot.
CREATE FUNCTION v2.controlled_issue_status(text,bigint) RETURNS text LANGUAGE sql AS $$
    SELECT CASE WHEN max_quantity IS NULL THEN 'CONTROLLED_UNCONFIGURED'
                WHEN $2 > max_quantity THEN 'CONTROLLED_LIMIT' END
      FROM v2.controlled_policies WHERE drug_code=$1 ORDER BY version DESC LIMIT 1
$$;

CREATE FUNCTION v2.post_controlled_entry() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    policy bigint;
    movement text;
    actor bigint;
    quantity bigint;
    failure text;
BEGIN
    PERFORM 1 FROM v2.drugs WHERE code=NEW.drug_code FOR NO KEY UPDATE;
    SELECT version INTO policy FROM v2.controlled_policies
      WHERE drug_code=NEW.drug_code ORDER BY version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN NEW; END IF;
    SELECT d.kind,COALESCE(a.manager_id,d.actor_id),d.delta INTO STRICT movement,actor,quantity
      FROM v2.stock_documents d LEFT JOIN v2.stock_approvals a ON a.document_id=d.id
      WHERE d.id=NEW.document_id;
    IF movement='issue' THEN
        failure := v2.controlled_issue_status(NEW.drug_code,-quantity);
        IF failure='CONTROLLED_UNCONFIGURED' THEN
            RAISE EXCEPTION 'CONTROLLED_UNCONFIGURED' USING ERRCODE='MD024';
        ELSIF failure='CONTROLLED_LIMIT' THEN
            RAISE EXCEPTION 'CONTROLLED_LIMIT' USING ERRCODE='MD025';
        END IF;
        IF NEW.delta>=0 OR (SELECT sum(delta) FROM v2.stock_entries
                             WHERE document_id=NEW.document_id) < quantity THEN
            RAISE EXCEPTION 'Invalid controlled allocation' USING ERRCODE='23514';
        END IF;
    END IF;
    INSERT INTO v2.controlled_ledger(drug_code,lot_id,policy_version,entry_id,kind,
                                      prior_balance,delta,balance,actor_id,created_at)
    VALUES(NEW.drug_code,NEW.lot_id,policy,NEW.id,movement,NEW.prior_balance,
           NEW.delta,NEW.balance,actor,NEW.created_at);
    RETURN NEW;
END;
$$;
CREATE TRIGGER post_controlled_entry AFTER INSERT ON v2.stock_entries
    FOR EACH ROW EXECUTE FUNCTION v2.post_controlled_entry();

-- Reject a fabricated ledger-only posting. K10 also uses this check on replay
-- in id order, including the exact anchor of a nonzero opening balance.
CREATE FUNCTION v2.guard_controlled_row() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    last_entry bigint;
BEGIN
    SELECT COALESCE(entry_id,opening_entry_id) INTO last_entry
      FROM v2.controlled_ledger WHERE lot_id=NEW.lot_id ORDER BY id DESC LIMIT 1;
    IF NEW.kind='opening' THEN
        IF last_entry IS NOT NULL OR NOT EXISTS (
            SELECT FROM v2.controlled_policies p WHERE p.drug_code=NEW.drug_code AND p.version=1
                AND p.actor_id=NEW.actor_id AND p.created_at=NEW.created_at
        ) THEN RAISE EXCEPTION 'Invalid controlled opening' USING ERRCODE='23514'; END IF;
    ELSIF NOT EXISTS (
        SELECT FROM v2.stock_entries e JOIN v2.stock_documents d ON d.id=e.document_id
        LEFT JOIN v2.stock_approvals a ON a.document_id=d.id
        WHERE e.id=NEW.entry_id AND e.previous_id IS NOT DISTINCT FROM last_entry
          AND e.delta=NEW.delta AND e.prior_balance=NEW.prior_balance
          AND e.created_at=NEW.created_at AND d.kind=NEW.kind
          AND COALESCE(a.manager_id,d.actor_id)=NEW.actor_id
          AND (d.kind IN ('receive','issue') OR a.manager_id IS NOT NULL)
    ) THEN RAISE EXCEPTION 'Invalid controlled movement' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER check_controlled_row BEFORE INSERT ON v2.controlled_ledger
    FOR EACH ROW EXECUTE FUNCTION v2.guard_controlled_row();

ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
         'billing.prices','billing.select','billing.pay','billing.discount','billing.cancel',
         'billing.refund','billing.no_charge','billing.print',
         'stock.receive','stock.issue','stock.request','stock.approve',
         'sale.prices','sale.pay','sale.discount','sale.cancel','sale.print',
         'sale.request','sale.approve','sale.reject','sale.dispose',
         'settlement.assign','settlement.handover','settlement.return','settlement.close','settlement.match','settlement.correct',
         'patient.administrative','practitioner.update','clinic_profile.update','cls.order','cls.pay','cls.perform',
         'cls.adjustment.request','cls.adjustment.decide','lab.enter','lab.approve',
         'imaging.upload','imaging.save','imaging.approve','imaging.settings','imaging.ecg',
         'appointments.create','appointments.reschedule','appointments.cancel','appointments.status',
         'ksk.company','ksk.package','ksk.contract','ksk.transition','ksk.batch','ksk.import','ksk.admit','ksk.link_patient','ksk.pay','ksk.adjust','controlled.policy'));
