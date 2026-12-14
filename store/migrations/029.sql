-- K27: a draft is computed on demand. Confirmation is a single, immutable
-- insert against the K25 contract, not a new debt, receipt or posting.
-- Cap the snapshot as in K21, well within K10's 8 MiB encoded row limit.
CREATE TABLE v2.ksk_contract_settlements (
    contract_id bigint PRIMARY KEY REFERENCES v2.ksk_contracts(id),
    actor_id bigint NOT NULL REFERENCES v2.users(id),
    confirmed_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    snapshot jsonb NOT NULL CHECK (jsonb_typeof(snapshot)='object' AND octet_length(snapshot::text)<=1048576),
    source_version text COLLATE "C" NOT NULL CHECK (source_version ~ '^[0-9a-f]{64}$')
);
CREATE TRIGGER keep_ksk_contract_settlements
    BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.ksk_contract_settlements
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

ALTER TABLE v2.ksk_events DROP CONSTRAINT ksk_events_action_check,
    ADD CONSTRAINT ksk_events_action_check CHECK (action IN (
        'ksk.company','ksk.package','ksk.contract','ksk.transition','ksk.batch',
        'ksk.import','ksk.admit','ksk.link_patient','ksk.confirm_settlement'));

ALTER TABLE v2.request_receipts DROP CONSTRAINT request_receipts_operation_check,
    ADD CONSTRAINT request_receipts_operation_check CHECK(operation IN ('patients','patients/allergies','visits','queue','exam.finish','exam.correct',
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
         'ksk.company','ksk.package','ksk.contract','ksk.transition','ksk.batch','ksk.import','ksk.admit','ksk.link_patient','ksk.pay','ksk.adjust','controlled.policy',
         'ksk.confirm_settlement'));
