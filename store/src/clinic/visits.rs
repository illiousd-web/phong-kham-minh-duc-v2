use super::*;
use domain::clinic::{can_transition, clean, date};
use time::{Date, OffsetDateTime};
use tokio_postgres::Row;

// Preserve the existing 400 contract for invalid values (NUL / too long).
// Missing, null and blank reasons are semantic errors (422) in both workflows.
fn visit_reason(reason: Option<&str>, missing: Error, invalid: Error) -> Result<String> {
    let reason = reason.map(clean).filter(|s| !s.is_empty()).ok_or(missing)?;
    if reason.contains('\0') || reason.chars().count() > 500 {
        return Err(invalid);
    }
    Ok(reason)
}

fn visit_data(row: &Row) -> Value {
    json!({"id":row.get::<_,i64>("id"),"patient_id":row.get::<_,i64>("patient_id"),
        "service_date":row.get::<_,Date>("service_date").to_string(),
        "status":row.get::<_,&str>("status"),"queue_number":row.get::<_,Option<i64>>("queue_number"),
        "version":row.get::<_,i64>("version"),"doctor_id":row.get::<_,Option<i64>>("doctor_id")})
}

#[derive(Clone, Copy)]
pub(super) enum VisitAction {
    Register,
    RegisterGroup,
    Enqueue,
    Start,
    QueueFinish,
    SaveDraft,
    FinishExam,
    Correct,
    ReadExam,
    ClsRead,
    ReprintCancelledClsOrder,
    RxRead,
    RxSave,
    Cancel,
    Transfer,
    BillManage,
    BillReception,
}

impl Session<'_> {
    pub(super) fn authorize_visit(&self, action: VisitAction, row: Option<&Row>) -> Result<()> {
        use VisitAction::*;
        let doctor = Permission::Examine.allows(&self.user.roles);
        let manager = Permission::ManageVisit.allows(&self.user.roles);
        let reception = Permission::Reception.allows(&self.user.roles);
        let owner = row.and_then(|r| r.get::<_, Option<i64>>("doctor_id"));
        let owns = doctor && owner == Some(self.user.id);
        // Keep role denials distinct from a doctor lacking this specific visit.
        let not_owner = || {
            if doctor {
                Error::NotVisitOwner
            } else {
                Error::Forbidden
            }
        };
        let state = row.map(|r| r.get::<_, &str>("status"));
        let can_move = |to| state.is_some_and(|from| can_transition(from, to));
        match action {
            BillManage if manager => Ok(()),
            BillReception if reception => Ok(()),
            BillManage | BillReception => Err(Error::Forbidden),
            RegisterGroup if row.is_none() => self.require(Permission::GroupAdmin),
            RegisterGroup => Err(Error::Forbidden),
            Register | Enqueue if !reception => Err(Error::Forbidden),
            Register if row.is_none() => Ok(()),
            Enqueue if can_move("waiting") => Ok(()),
            Start if !doctor => Err(Error::Forbidden),
            Start if !can_move("in_progress") => Err(Error::WrongTransition),
            // The first doctor who starts an unassigned waiting visit claims it.
            Start if owner.is_none() || owns => Ok(()),
            Start => Err(not_owner()),
            QueueFinish if !can_move("completed") => Err(Error::WrongTransition),
            ReadExam if !owns => Err(Error::Forbidden),
            ClsRead | ReprintCancelledClsOrder if !owns => Err(not_owner()),
            ReprintCancelledClsOrder if state == Some("cancelled") => Ok(()),
            ReprintCancelledClsOrder => Err(Error::Forbidden),
            ClsRead if !matches!(state, Some("registered" | "waiting" | "in_progress")) => {
                Err(Error::Forbidden)
            }
            QueueFinish | SaveDraft | FinishExam | Correct | RxRead | RxSave if !owns => {
                Err(not_owner())
            }
            SaveDraft | FinishExam | RxSave if state != Some("in_progress") => {
                Err(Error::ExamLocked)
            }
            Correct if state != Some("completed") => Err(Error::ExamLocked),
            QueueFinish | SaveDraft | FinishExam | Correct | ReadExam | ClsRead | RxRead
            | RxSave => Ok(()),
            Cancel if !can_move("cancelled") => Err(Error::WrongTransition),
            Cancel if state == Some("waiting") && (owns || manager || reception) => Ok(()),
            Cancel if state == Some("in_progress") && (owns || manager) => Ok(()),
            Cancel => Err(not_owner()),
            Transfer if !matches!(state, Some("waiting" | "in_progress")) => {
                Err(Error::WrongTransition)
            }
            Transfer if owns || manager => Ok(()),
            Transfer => Err(not_owner()),
            Register | Enqueue => Err(Error::WrongTransition),
        }
    }

    pub(super) async fn checked_visit(
        &self,
        id: i64,
        version: Option<i64>,
        action: VisitAction,
    ) -> Result<Row> {
        let row = self
            .tx
            .query_opt("SELECT * FROM v2.visits WHERE id=$1 FOR UPDATE", &[&id])
            .await?
            .ok_or(Error::MissingRecord)?;
        if version.is_some_and(|v| v != row.get::<_, i64>("version")) {
            return Err(Error::Stale);
        }
        self.authorize_visit(action, Some(&row))?;
        Ok(row)
    }

    pub(super) async fn register(&self, patient: i64) -> Result<Value> {
        self.register_as(patient, VisitAction::Register).await
    }

    pub(super) async fn register_group(&self, patient: i64) -> Result<Value> {
        self.register_as(patient, VisitAction::RegisterGroup).await
    }

    async fn register_as(&self, patient: i64, action: VisitAction) -> Result<Value> {
        self.authorize_visit(action, None)?;
        self.check_patient(patient).await?;
        let row = loop {
            if let Some(row) = self
                .tx
                .query_opt(
                    "INSERT INTO v2.visits(patient_id) VALUES ($1)
                 ON CONFLICT (patient_id) WHERE status IN ('registered','waiting','in_progress')
                 DO NOTHING RETURNING *",
                    &[&patient],
                )
                .await?
            {
                break row;
            }
            // A concurrent close between INSERT and SELECT can free the slot.
            if let Some(row) = self.tx.query_opt(
                "SELECT *,service_date < (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date AS carried_over
                 FROM v2.visits WHERE patient_id=$1 AND status IN ('registered','waiting','in_progress')
                 FOR SHARE", &[&patient]).await? {
                let mut active=visit_data(&row);
                active["carried_over"]=json!(row.get::<_,bool>("carried_over"));
                return Err(Error::ActiveVisit(active));
            }
        };
        self.log_clinic("visit.register", None, Some(row.get("id")))
            .await?;
        Ok(visit_data(&row))
    }

    pub async fn visit(&self, id: i64) -> Result<Value> {
        self.require(Permission::ClinicRead)?;
        let row = self.tx.query_opt(
            "SELECT *,to_char(registered_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS utc
             FROM v2.visits WHERE id=$1",&[&id]).await?.ok_or(Error::MissingRecord)?;
        let mut data = visit_data(&row);
        data["registered_at"] = json!(row.get::<_, &str>("utc"));
        self.log_clinic("visit.view", None, Some(id)).await?;
        Ok(data)
    }

    pub async fn cancel_visit(&self, id: i64, version: i64, reason: Option<&str>) -> Result<Value> {
        let row = self
            .checked_visit(id, Some(version), VisitAction::Cancel)
            .await?;
        let previous: &str = row.get("status");
        let doctor: Option<i64> = row.get("doctor_id");
        let reason = visit_reason(reason, Error::MissingCancelReason, Error::CancelReason)?;
        let role = if doctor == Some(self.user.id) && Permission::Examine.allows(&self.user.roles) {
            "doctor"
        } else if Permission::ManageVisit.allows(&self.user.roles) {
            "manager"
        } else {
            "reception"
        };
        let updated = self
            .write_visit(&row, "cancelled", row.get("queue_number"), doctor)
            .await?;
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,visit_id,cancel_role,from_status,to_status,cancel_reason)
             VALUES ($1,'visit.cancel',$2,$3,$4,'cancelled',$5)",
            &[&self.user.id,&id,&role,&previous,&reason]).await?;
        Ok(visit_data(&updated))
    }

    pub async fn transfer_visit(
        &self,
        id: i64,
        version: i64,
        doctor: i64,
        reason: Option<&str>,
    ) -> Result<Value> {
        let row = self
            .checked_visit(id, Some(version), VisitAction::Transfer)
            .await?;
        let reason = visit_reason(reason, Error::MissingTransferReason, Error::Field("reason"))?;
        let previous: Option<i64> = row.get("doctor_id");
        if previous == Some(doctor) {
            return Err(Error::Field("doctor_id"));
        }
        // Admin changes and login lockout take FOR UPDATE on this user.
        // KEY SHARE does not block ordinary actor sessions that already wait
        // on this visit, or concurrent handoffs to an active recipient.
        self.tx
            .query_opt(
                "SELECT id FROM v2.users WHERE id=$1 FOR KEY SHARE",
                &[&doctor],
            )
            .await?
            .ok_or(Error::Field("doctor_id"))?;
        // A separate statement sees the committed roles after any lock wait.
        if self.tx.query_opt(
            "SELECT 1 FROM v2.users u JOIN v2.user_roles r ON r.user_id=u.id
             WHERE u.id=$1 AND NOT u.locked AND (u.locked_until IS NULL OR u.locked_until<=clock_timestamp())
               AND r.role_code='doctor'",
            &[&doctor]).await?.is_none() {
            return Err(Error::Field("doctor_id"));
        }
        let state: &str = row.get("status");
        let updated = self
            .write_visit(&row, state, row.get("queue_number"), Some(doctor))
            .await?;
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,visit_id,transfer_to_id,transfer_from_id,transfer_reason)
             VALUES ($1,'queue.transfer',$2,$3,$4,$5)",
            &[&self.user.id,&id,&doctor,&previous,&reason]).await?;
        Ok(visit_data(&updated))
    }

    pub async fn examine(&self, id: i64, version: i64, status: &str) -> Result<Value> {
        let action = match status {
            "in_progress" => VisitAction::Start,
            "completed" => VisitAction::QueueFinish,
            _ => return Err(Error::WrongTransition),
        };
        if matches!(action, VisitAction::QueueFinish) {
            self.enter_ledger().await?;
        }
        let row = self.checked_visit(id, Some(version), action).await?;
        if matches!(action, VisitAction::QueueFinish)
            && self
                .tx
                .query_opt("SELECT 1 FROM v2.exam_drafts WHERE visit_id=$1", &[&id])
                .await?
                .is_some()
        {
            return Err(Error::ExamLocked);
        }
        let owner = if matches!(action, VisitAction::Start) {
            Some(self.user.id)
        } else {
            row.get("doctor_id")
        };
        let updated = self
            .write_visit(&row, status, row.get("queue_number"), owner)
            .await?;
        let event = if matches!(action, VisitAction::Start) {
            "queue.start"
        } else {
            "queue.complete"
        };
        self.log_clinic(event, None, Some(id)).await?;
        Ok(visit_data(&updated))
    }

    pub(super) async fn enqueue(&self, id: i64, version: i64) -> Result<Value> {
        let row = self
            .checked_visit(id, Some(version), VisitAction::Enqueue)
            .await?;
        let day: Date = row.get("service_date");
        let number = self.tx.query_one(
            "INSERT INTO v2.queue_counters AS c(service_date,last_number) VALUES ($1,1)
             ON CONFLICT (service_date) DO UPDATE SET last_number=c.last_number+1 RETURNING last_number",
            &[&day]).await?.get(0);
        let updated = self
            .write_visit(&row, "waiting", Some(number), None)
            .await?;
        self.log_clinic("queue.enqueue", None, Some(id)).await?;
        Ok(visit_data(&updated))
    }

    pub(super) async fn complete_with_exam(&self, id: i64, version: i64) -> Result<Value> {
        let row = self
            .checked_visit(id, Some(version), VisitAction::FinishExam)
            .await?;
        let updated = self
            .write_visit(
                &row,
                "completed",
                row.get("queue_number"),
                row.get("doctor_id"),
            )
            .await?;
        self.log_clinic("queue.complete", None, Some(id)).await?;
        Ok(visit_data(&updated))
    }

    // Only called after the operation-specific authorization above, on the locked row.
    async fn write_visit(
        &self,
        row: &Row,
        status: &str,
        number: Option<i64>,
        doctor: Option<i64>,
    ) -> Result<Row> {
        let id: i64 = row.get("id");
        let version: i64 = row.get("version");
        self.tx
            .query_opt(
                "UPDATE v2.visits SET status=$3,queue_number=$4,doctor_id=$5,version=version+1
                 WHERE id=$1 AND version=$2 RETURNING *",
                &[&id, &version, &status, &number, &doctor],
            )
            .await?
            .ok_or(Error::Stale)
    }

    pub async fn queue(
        &self,
        day: Option<&str>,
        status: Option<&str>,
        after: Option<&str>,
        limit: Option<i64>,
    ) -> Result<Value> {
        self.require(Permission::ReadQueue)?;
        let day = day.map(|s| date(s).ok_or(Error::Invalid)).transpose()?;
        let limit = page_size(limit)?;
        match status {
            None | Some("registered" | "waiting" | "in_progress") => {}
            Some("completed" | "cancelled") if day.is_some() => {}
            _ => return Err(Error::Invalid),
        }
        let cursor = Cursor::parse(after, day)?;
        let rows = self.tx.query(
            "SELECT v.*,p.code,p.full_name,
                v.service_date < (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date
                  AND v.status IN ('registered','waiting','in_progress') AS carried_over
             FROM v2.visits v JOIN v2.patients p ON p.id=v.patient_id
             WHERE (($1::date IS NULL AND status IN ('registered','waiting','in_progress')) OR service_date=$1)
               AND ($2::text IS NULL OR status=$2)
               AND ($3::date IS NULL OR
                    (service_date,queue_number IS NULL,coalesce(queue_number,0),registered_at,v.id)
                    > ($3,$4::bigint IS NULL,coalesce($4,0),$5::timestamptz,$6::bigint))
             ORDER BY service_date,queue_number NULLS LAST,registered_at,v.id LIMIT $7",
            &[&day,&status,&cursor.day,&cursor.number,&cursor.time,&cursor.id,&(limit+1)]).await?;
        let next = if rows.len() > limit as usize {
            Cursor::encode(&rows[limit as usize - 1], day)
        } else {
            Value::Null
        };
        let items: Vec<_> = rows
            .iter()
            .take(limit as usize)
            .map(|row| {
                let mut item = visit_data(row);
                item["code"] = json!(row.get::<_, &str>("code"));
                item["full_name"] = json!(row.get::<_, &str>("full_name"));
                item["carried_over"] = json!(row.get::<_, bool>("carried_over"));
                item
            })
            .collect();
        self.log_clinic("queue.list", None, None).await?;
        Ok(json!({"items":items,"next":next}))
    }
}

// With multiple days or unnumbered visits a number alone is not a cursor.
#[derive(Default)]
struct Cursor {
    day: Option<Date>,
    number: Option<i64>,
    time: Option<OffsetDateTime>,
    id: Option<i64>,
}

impl Cursor {
    fn parse(after: Option<&str>, day: Option<Date>) -> Result<Self> {
        let Some(s) = after else {
            return Ok(Self::default());
        };
        if s == "0" {
            return Ok(Self::default());
        }
        let positive = |s: &str| {
            s.parse::<i64>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or(Error::Invalid)
        };
        if !s.contains(':') {
            // Preserve existing numeric cursors. For a numbered visit the
            // (date,number) pair is unique, so NULL suffixes exclude equality.
            return Ok(Self {
                day: Some(day.ok_or(Error::Invalid)?),
                number: Some(positive(s)?),
                ..Self::default()
            });
        }
        let parts: Vec<_> = s.split(':').collect();
        let [d, n, t, i] = parts.as_slice() else {
            return Err(Error::Invalid);
        };
        let d = date(d).ok_or(Error::Invalid)?;
        if day.is_some_and(|filter| filter != d) {
            return Err(Error::Invalid);
        }
        let nanos = t.parse::<i128>().map_err(|_| Error::Invalid)?;
        let stamp = OffsetDateTime::from_unix_timestamp_nanos(nanos).map_err(|_| Error::Invalid)?;
        Ok(Self {
            day: Some(d),
            number: if *n == "0" { None } else { Some(positive(n)?) },
            time: Some(stamp),
            id: Some(positive(i)?),
        })
    }

    fn encode(row: &Row, day: Option<Date>) -> Value {
        let n: Option<i64> = row.get("queue_number");
        if day.is_some() && n.is_some() {
            return json!(n);
        }
        let d: Date = row.get("service_date");
        let t = row
            .get::<_, OffsetDateTime>("registered_at")
            .unix_timestamp_nanos();
        let id: i64 = row.get("id");
        json!(format!("{d}:{}:{t}:{id}", n.unwrap_or(0)))
    }
}
