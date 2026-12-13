use super::*;
use domain::clinic::{can_transition, clean, date};
use time::{Date, OffsetDateTime};
use tokio_postgres::Row;

fn visit_data(row: &Row) -> Value {
    json!({"id":row.get::<_,i64>("id"),"patient_id":row.get::<_,i64>("patient_id"),
        "service_date":row.get::<_,Date>("service_date").to_string(),
        "status":row.get::<_,&str>("status"),"queue_number":row.get::<_,Option<i64>>("queue_number"),
        "version":row.get::<_,i64>("version")})
}

impl Session<'_> {
    pub(super) async fn register(&self, patient: i64) -> Result<Value> {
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
        self.require(Permission::CancelVisit)?;
        self.move_visit(id, version, "cancelled", reason).await
    }

    pub async fn examine(&self, id: i64, version: i64, status: &str) -> Result<Value> {
        self.require(Permission::Examine)?;
        if !matches!(status, "in_progress" | "completed") {
            return Err(Error::WrongTransition);
        }
        if status == "completed" {
            self.tx
                .query_opt("SELECT id FROM v2.visits WHERE id=$1 FOR UPDATE", &[&id])
                .await?;
            if self
                .tx
                .query_opt("SELECT 1 FROM v2.exam_drafts WHERE visit_id=$1", &[&id])
                .await?
                .is_some()
            {
                return Err(Error::ExamLocked);
            }
        }
        self.move_visit(id, version, status, None).await
    }

    pub(super) async fn move_visit(
        &self,
        id: i64,
        version: i64,
        status: &str,
        reason: Option<&str>,
    ) -> Result<Value> {
        // Check the client's version after acquiring the row, before allocating a number.
        let row = self.tx.query_opt(
            "SELECT version,status,service_date,queue_number FROM v2.visits WHERE id=$1 FOR UPDATE",
            &[&id]).await?.ok_or(Error::MissingRecord)?;
        if row.get::<_, i64>("version") != version {
            return Err(Error::Stale);
        }
        let previous: &str = row.get("status");
        if !can_transition(previous, status) {
            return Err(Error::WrongTransition);
        }
        let cancellation = if status == "cancelled" {
            let role = if previous == "in_progress" {
                if !Permission::Examine.allows(&self.user.roles) {
                    return Err(Error::CancelDoctorOnly);
                }
                "doctor"
            } else {
                if !Permission::Reception.allows(&self.user.roles) {
                    return Err(Error::CancelReceptionOnly);
                }
                "reception"
            };
            let reason = reason.map(clean);
            if (role == "doctor" && reason.is_none())
                || reason
                    .as_ref()
                    .is_some_and(|r| r.is_empty() || r.contains('\0') || r.chars().count() > 500)
            {
                return Err(Error::CancelReason);
            }
            Some((role, reason))
        } else {
            None
        };
        let mut number: Option<i64> = row.get("queue_number");
        let event = match status {
            "waiting" => {
                let day: Date = row.get("service_date");
                number = Some(self.tx.query_one(
                    "INSERT INTO v2.queue_counters AS c(service_date,last_number) VALUES ($1,1)
                     ON CONFLICT (service_date) DO UPDATE SET last_number=c.last_number+1
                     RETURNING last_number",&[&day]).await?.get(0));
                "queue.enqueue"
            }
            "in_progress" => "queue.start",
            "completed" => "queue.complete",
            "cancelled" => "visit.cancel",
            _ => return Err(Error::WrongTransition),
        };
        let updated = self
            .tx
            .query_opt(
                "UPDATE v2.visits SET status=$3,queue_number=$4,version=version+1
             WHERE id=$1 AND version=$2 RETURNING *",
                &[&id, &version, &status, &number],
            )
            .await?
            .ok_or(Error::Stale)?;
        if let Some((role, reason)) = cancellation {
            self.tx.execute(
                "INSERT INTO v2.audit_log(actor_id,action,visit_id,cancel_role,from_status,to_status,cancel_reason)
                 VALUES ($1,$2,$3,$4,$5,$6,$7)",
                &[&self.user.id,&event,&id,&role,&previous,&status,&reason]).await?;
        } else {
            self.log_clinic(event, None, Some(id)).await?;
        }
        Ok(visit_data(&updated))
    }

    pub async fn queue(
        &self,
        day: Option<&str>,
        status: Option<&str>,
        after: Option<&str>,
        limit: Option<i64>,
    ) -> Result<Value> {
        self.require(Permission::ClinicRead)?;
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
