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

-- K24_IDENTITY_BINDING
-- K24: bind classifications to formulations (also the upgrade boundary
-- for databases created with the pre-review draft of 027).
LOCK TABLE v2.drugs, v2.drug_ingredients, v2.stock_units, v2.controlled_policies
    IN SHARE ROW EXCLUSIVE MODE;

-- Use K8's validated keys in the same order as its component array: a free
-- text combination strength can be positional. Do not infer equivalence
-- between dosages. Keep case for possible SI quantities (M vs m), collapse
-- repeated whitespace; only unambiguous non-unit text is case-folded.
CREATE FUNCTION v2.controlled_identity(text) RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT jsonb_build_object(
        'revision',d.revision, 'ingredients',coalesce(i.names,'[]'::jsonb),
        'ingredient_keys',coalesce(i.keys,'[]'::jsonb),
        'strength',d.strength, 'strength_key',s.value,
        'stock_unit',u.unit, 'verified',d.ingredients_verified
            AND i.n=d.ingredient_count AND i.last_part=d.ingredient_count AND s.value<>'')
    FROM v2.drugs d
    LEFT JOIN v2.stock_units u ON u.drug_code=d.code
    CROSS JOIN LATERAL (
        SELECT jsonb_agg(name ORDER BY position) AS names,
               jsonb_agg(name_key ORDER BY position) AS keys,
               count(*) AS n,max(position) AS last_part
          FROM v2.drug_ingredients WHERE drug_code=d.code
    ) i
    CROSS JOIN LATERAL (
        -- K8 strength is free text, NOT a typed unit. Fold Vietnamese
        -- prose independently of database locale; preserve alphanumeric
        -- units and quantities verbatim (even a change of case may matter).
        SELECT coalesce(string_agg(
            CASE WHEN normalize(word,NFD) COLLATE "C" ~ U&'^[a-zA-ZĐđ\0300-\036f]+$'
                       AND octet_length(word)>length(word)
                 THEN normalize(translate(normalize(word,NFD),
                        'ABCDEFGHIJKLMNOPQRSTUVWXYZĐ','abcdefghijklmnopqrstuvwxyzđ'),NFC)
                 ELSE word END, ' ' ORDER BY n),'') AS value
          FROM regexp_split_to_table(normalize(d.strength,NFC) COLLATE "C",
               U&'[[:space:]\0085\00a0\1680\2000-\200a\2028\2029\202f\205f\3000]+')
            WITH ORDINALITY w(word,n) WHERE word<>''
    ) s
    WHERE d.code=$1
$$;

-- A first receipt may establish the K14 stock unit AFTER classification.
-- K14 freezes it permanently. It is required before a ceiling can be set.
CREATE FUNCTION v2.controlled_same_identity(jsonb,jsonb) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
    SELECT coalesce($1->>'verified'='true' AND $2->>'verified'='true'
        AND $1->'ingredient_keys'=$2->'ingredient_keys'
        AND $1->>'strength_key'=$2->>'strength_key'
        AND ($1->>'stock_unit' IS NULL OR $1->>'stock_unit'=$2->>'stock_unit'), false)
$$;

ALTER TABLE v2.controlled_policies
    ADD COLUMN catalog_revision bigint,
    ADD COLUMN identity_snapshot jsonb,
    ADD COLUMN reconfirmed boolean NOT NULL DEFAULT false;
-- A database created from the draft may already hold immutable policy
-- versions. Freeze the best available baseline under the migration lock,
-- without pretending to know the exact formulation on a historic date.
ALTER TABLE v2.controlled_policies DISABLE TRIGGER keep_controlled_policies;
UPDATE v2.controlled_policies p
   SET catalog_revision=d.revision, identity_snapshot=v2.controlled_identity(d.code)
  FROM v2.drugs d WHERE p.drug_code=d.code;
ALTER TABLE v2.controlled_policies ENABLE TRIGGER keep_controlled_policies;
ALTER TABLE v2.controlled_policies
    ALTER COLUMN catalog_revision SET NOT NULL,
    ALTER COLUMN identity_snapshot SET NOT NULL,
    ADD CHECK (catalog_revision>0 AND identity_snapshot ?& ARRAY[
        'revision','ingredients','ingredient_keys','strength','strength_key','stock_unit','verified']
        AND identity_snapshot->'revision'=to_jsonb(catalog_revision)
        AND jsonb_typeof(identity_snapshot->'ingredients')='array'
        AND jsonb_typeof(identity_snapshot->'ingredient_keys')='array'
        AND jsonb_typeof(identity_snapshot->'strength_key')='string'
        AND jsonb_typeof(identity_snapshot->'verified')='boolean'),
    ADD CHECK (NOT reconfirmed OR version>1);

-- The first mismatch is permanent for this version even after a revert.
-- Only a fresh, confirmed version can supersede it. No clinical limit is
-- copied, erased or defaulted by this mechanism.
CREATE TABLE v2.controlled_identity_events (
    drug_code text NOT NULL,
    policy_version bigint NOT NULL,
    observed_revision bigint NOT NULL CHECK (observed_revision>0),
    observed_identity jsonb NOT NULL CHECK (
        observed_identity ? 'revision' AND observed_identity->'revision'=to_jsonb(observed_revision)),
    occurred_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    reason text NOT NULL CHECK (reason IN ('legacy_binding','identity_changed')),
    PRIMARY KEY (drug_code,policy_version),
    FOREIGN KEY (drug_code,policy_version) REFERENCES v2.controlled_policies
);
CREATE TRIGGER keep_controlled_identity_events BEFORE UPDATE OR DELETE OR TRUNCATE
    ON v2.controlled_identity_events FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();
INSERT INTO v2.controlled_identity_events
    (drug_code,policy_version,observed_revision,observed_identity,reason)
    SELECT DISTINCT ON (drug_code) drug_code,version,catalog_revision,identity_snapshot,'legacy_binding'
      FROM v2.controlled_policies ORDER BY drug_code,version DESC;

CREATE FUNCTION v2.controlled_reconfirmation_required(text) RETURNS boolean LANGUAGE sql STABLE AS $$
    SELECT coalesce((
        SELECT e.policy_version IS NOT NULL OR
               NOT v2.controlled_same_identity(p.identity_snapshot,v2.controlled_identity($1))
          FROM v2.controlled_policies p
          LEFT JOIN v2.controlled_identity_events e
            ON (e.drug_code,e.policy_version)=(p.drug_code,p.version)
         WHERE p.drug_code=$1 ORDER BY p.version DESC LIMIT 1
    ),false)
$$;

CREATE FUNCTION v2.controlled_note_identity_change(text) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
    policy v2.controlled_policies%ROWTYPE;
    current_identity jsonb;
BEGIN
    PERFORM 1 FROM v2.drugs WHERE code=$1 FOR NO KEY UPDATE;
    SELECT * INTO policy FROM v2.controlled_policies
        WHERE drug_code=$1 ORDER BY version DESC LIMIT 1;
    IF NOT FOUND THEN RETURN; END IF;
    current_identity := v2.controlled_identity($1);
    IF NOT v2.controlled_same_identity(policy.identity_snapshot,current_identity) THEN
        INSERT INTO v2.controlled_identity_events
            (drug_code,policy_version,observed_revision,observed_identity,reason)
        VALUES ($1,policy.version,(current_identity->>'revision')::bigint,current_identity,'identity_changed')
        ON CONFLICT (drug_code,policy_version) DO NOTHING;
    END IF;
END;
$$;

-- K8 first replaces the parent, then removes and reinserts its ingredients.
-- Compare only the finished set, never the transient empty/intermediate one.
CREATE FUNCTION v2.check_controlled_catalog() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='drugs' THEN
        PERFORM v2.controlled_note_identity_change(NEW.code);
    ELSE
        -- K8 always rebuilds the complete list with its canonical keys.
        -- An out-of-band rename in place cannot vouch for a stale key.
        IF TG_OP='UPDATE' AND NEW.name<>OLD.name AND NEW.name_key=OLD.name_key
           AND EXISTS (SELECT FROM v2.controlled_policies WHERE drug_code=NEW.drug_code) THEN
            RAISE EXCEPTION 'Inconsistent controlled ingredient key' USING ERRCODE='23514';
        END IF;
        IF TG_OP<>'INSERT' THEN PERFORM v2.controlled_note_identity_change(OLD.drug_code); END IF;
        IF TG_OP='INSERT' OR (TG_OP='UPDATE' AND OLD.drug_code<>NEW.drug_code) THEN
            PERFORM v2.controlled_note_identity_change(NEW.drug_code);
        END IF;
    END IF;
    RETURN NULL;
END;
$$;
CREATE CONSTRAINT TRIGGER check_controlled_drug AFTER UPDATE ON v2.drugs
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION v2.check_controlled_catalog();
CREATE CONSTRAINT TRIGGER check_controlled_ingredient AFTER INSERT OR UPDATE OR DELETE ON v2.drug_ingredients
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION v2.check_controlled_catalog();

CREATE FUNCTION v2.bind_controlled_policy() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    current_identity jsonb;
    previous_identity jsonb;
BEGIN
    PERFORM 1 FROM v2.drugs WHERE code=NEW.drug_code FOR NO KEY UPDATE;
    current_identity := v2.controlled_identity(NEW.drug_code);
    IF (current_identity->>'verified') IS DISTINCT FROM 'true'
        OR (NEW.catalog_revision IS NOT NULL AND
            NEW.catalog_revision<>(current_identity->>'revision')::bigint)
        OR (NEW.identity_snapshot IS NOT NULL AND NEW.identity_snapshot<>current_identity)
        OR NEW.reconfirmed<>v2.controlled_reconfirmation_required(NEW.drug_code) THEN
        RAISE EXCEPTION 'CONTROLLED_RECONFIRM' USING ERRCODE='MD026';
    END IF;
    IF NEW.reconfirmed AND current_identity->>'stock_unit' IS NOT NULL THEN
        SELECT identity_snapshot INTO STRICT previous_identity FROM v2.controlled_policies
            WHERE drug_code=NEW.drug_code ORDER BY version DESC LIMIT 1;
        IF NOT v2.controlled_same_identity(previous_identity,current_identity) THEN
            RAISE EXCEPTION 'CONTROLLED_IDENTITY_IN_STOCK' USING ERRCODE='MD027';
        END IF;
    END IF;
    NEW.catalog_revision := (current_identity->>'revision')::bigint;
    NEW.identity_snapshot := current_identity;
    RETURN NEW;
END;
$$;
CREATE TRIGGER bind_controlled_policy BEFORE INSERT ON v2.controlled_policies
    FOR EACH ROW EXECUTE FUNCTION v2.bind_controlled_policy();

-- Per-document ceiling in the drug's frozen smallest unit, never per FEFO lot.
CREATE OR REPLACE FUNCTION v2.controlled_issue_status(text,bigint) RETURNS text LANGUAGE sql AS $$
    SELECT CASE WHEN v2.controlled_reconfirmation_required($1) THEN 'CONTROLLED_RECONFIRM'
                WHEN max_quantity IS NULL THEN 'CONTROLLED_UNCONFIGURED'
                WHEN $2 > max_quantity THEN 'CONTROLLED_LIMIT' END
      FROM v2.controlled_policies WHERE drug_code=$1 ORDER BY version DESC LIMIT 1
$$;

CREATE OR REPLACE FUNCTION v2.post_controlled_entry() RETURNS trigger LANGUAGE plpgsql AS $$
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
    -- Corrections for historical lots remain possible; no new receipt or
    -- issue (including pharmacy sales) may use an unconfirmed classification.
    IF movement IN ('receive','issue') AND v2.controlled_reconfirmation_required(NEW.drug_code) THEN
        RAISE EXCEPTION 'CONTROLLED_RECONFIRM' USING ERRCODE='MD026';
    END IF;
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
DROP TRIGGER IF EXISTS post_controlled_entry ON v2.stock_entries;
CREATE TRIGGER post_controlled_entry AFTER INSERT ON v2.stock_entries
    FOR EACH ROW EXECUTE FUNCTION v2.post_controlled_entry();
