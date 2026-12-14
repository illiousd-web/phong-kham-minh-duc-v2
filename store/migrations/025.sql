-- K22. Existing admissions are untouched; an appointment may be independent.
-- A linked visit must belong to the very same patient, including for SQL writes.
ALTER TABLE v2.visits ADD CONSTRAINT appointments_visit_patient_key UNIQUE (id, patient_id);

CREATE TABLE v2.appointments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY CHECK (id > 0),
    patient_id bigint NOT NULL REFERENCES v2.patients(id),
    visit_id bigint,
    scheduled_at timestamptz NOT NULL CHECK (isfinite(scheduled_at)),
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 500),
    preparation text CHECK (length(btrim(preparation)) BETWEEN 1 AND 1000),
    status text NOT NULL DEFAULT 'scheduled'
        CHECK (status IN ('scheduled','arrived','completed','no_show','cancelled')),
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0),
    created_by bigint NOT NULL REFERENCES v2.users(id),
    created_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    updated_by bigint NOT NULL REFERENCES v2.users(id),
    updated_at timestamptz NOT NULL DEFAULT v2.clinic_now(),
    FOREIGN KEY (visit_id, patient_id) REFERENCES v2.visits(id, patient_id)
);
CREATE UNIQUE INDEX appointments_one_active_slot ON v2.appointments(patient_id, scheduled_at)
    WHERE status IN ('scheduled','arrived');
CREATE INDEX appointments_by_time ON v2.appointments(scheduled_at, id);
CREATE INDEX appointments_by_patient ON v2.appointments(patient_id, scheduled_at, id);
CREATE INDEX appointments_by_status ON v2.appointments(status, scheduled_at, id);
CREATE INDEX appointments_by_visit ON v2.appointments(visit_id) WHERE visit_id IS NOT NULL;
CREATE TRIGGER appointments_keep_identity
    BEFORE UPDATE OF id,patient_id,visit_id,reason,preparation,created_by,created_at OR DELETE OR TRUNCATE
    ON v2.appointments FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

CREATE TABLE v2.appointment_events (
    appointment_id bigint NOT NULL REFERENCES v2.appointments(id),
    version bigint NOT NULL CHECK (version > 0),
    actor_id bigint NOT NULL REFERENCES v2.users(id),
    occurred_at timestamptz NOT NULL,
    action text NOT NULL CHECK (action IN ('create','reschedule','cancel','status')),
    old_scheduled_at timestamptz CHECK (isfinite(old_scheduled_at)),
    new_scheduled_at timestamptz NOT NULL CHECK (isfinite(new_scheduled_at)),
    old_status text CHECK (old_status IN ('scheduled','arrived','completed','no_show','cancelled')),
    new_status text NOT NULL CHECK (new_status IN ('scheduled','arrived','completed','no_show','cancelled')),
    cancel_reason text CHECK (length(btrim(cancel_reason)) BETWEEN 1 AND 500),
    PRIMARY KEY (appointment_id, version),
    CHECK (
        (action='create' AND version=1 AND old_scheduled_at IS NULL AND old_status IS NULL AND new_status='scheduled') OR
        (action<>'create' AND version>1 AND old_scheduled_at IS NOT NULL AND old_status IS NOT NULL)
    ),
    CHECK ((action='cancel') = (cancel_reason IS NOT NULL)),
    CHECK (
        action='create' OR
        (action='reschedule' AND old_status='scheduled' AND new_status='scheduled' AND old_scheduled_at<>new_scheduled_at) OR
        (action='cancel' AND old_status='scheduled' AND new_status='cancelled' AND old_scheduled_at=new_scheduled_at) OR
        (action='status' AND ((old_status='scheduled' AND new_status IN ('arrived','no_show')) OR
            (old_status='arrived' AND new_status='completed')) AND old_scheduled_at=new_scheduled_at)
    )
);
CREATE TRIGGER appointment_events_append_only
    BEFORE UPDATE OR DELETE OR TRUNCATE ON v2.appointment_events
    FOR EACH STATEMENT EXECUTE FUNCTION v2.reject_record_change();

-- Receipts contain only appointment id/version, not patient names or remarks.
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
         'appointments.create','appointments.reschedule','appointments.cancel','appointments.status'));
