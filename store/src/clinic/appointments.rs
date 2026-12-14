use super::*;
use domain::clinic::{clean, date, search_key};
use time::{Date, OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
use tokio_postgres::{Row, error::SqlState};

pub const REASON_LIMIT: usize = 500;
pub const PREPARATION_LIMIT: usize = 1000;

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Scheduled,
    Arrived,
    Completed,
    NoShow,
    Cancelled,
}
impl Status {
    fn code(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Arrived => "arrived",
            Self::Completed => "completed",
            Self::NoShow => "no_show",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub from: String,
    pub to: String,
    pub status: Option<Status>,
    pub patient_id: Option<i64>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    pub from: String,
    pub to: String,
    pub status: Option<Status>,
    pub q: Option<String>,
    pub offset: Option<i64>,
    pub limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatientSearch {
    q: String,
    after: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NewAppointment {
    patient_id: i64,
    visit_id: Option<i64>,
    scheduled_at: Option<String>,
    reason: String,
    preparation: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reschedule {
    version: i64,
    scheduled_at: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cancel {
    version: i64,
    reason: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    version: i64,
    status: Status,
}

#[derive(Serialize)]
pub enum Command {
    Create(NewAppointment),
    Reschedule(i64, Reschedule),
    Cancel(i64, Cancel),
    Status(i64, Transition),
}
impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        let op = match self {
            Self::Create(_) => "appointments.create",
            Self::Reschedule(..) => "appointments.reschedule",
            Self::Cancel(..) => "appointments.cancel",
            Self::Status(..) => "appointments.status",
        };
        (op, Permission::ManageAppointments)
    }
}

// Keep dates within the civil range shared with the Windows client.
fn supported_date(day: Date) -> bool {
    (1601..=9999).contains(&day.year())
}

pub(super) fn supported_time(t: OffsetDateTime) -> bool {
    let vietnam = UtcOffset::from_hms(7, 0, 0).expect("fixed Vietnam offset");
    t.checked_to_offset(vietnam)
        .is_some_and(|local| supported_date(local.date()))
}

fn parse_time(input: Option<&str>) -> Result<OffsetDateTime> {
    let input = input.ok_or(Error::AppointmentField("scheduled_at"))?;
    // PostgreSQL persists microseconds. Reject lossy precision before an insert
    // or comparison can collapse two different RFC 3339 inputs to one instant.
    if input.len() > 40 {
        return Err(Error::AppointmentField("scheduled_at"));
    }
    let t = OffsetDateTime::parse(input, &Rfc3339)
        .map_err(|_| Error::AppointmentField("scheduled_at"))?;
    let utc = t
        .checked_to_offset(UtcOffset::UTC)
        .ok_or(Error::AppointmentField("scheduled_at"))?;
    if !supported_time(utc) || !utc.nanosecond().is_multiple_of(1000) {
        return Err(Error::AppointmentField("scheduled_at"));
    }
    Ok(utc)
}

fn cleaned(input: &str, max: usize, field: &'static str) -> Result<String> {
    // Retain a readable one-line reason; no invisible controls in printed text.
    if input.chars().count() > max || input.chars().any(char::is_control) {
        return Err(Error::AppointmentField(field));
    }
    Ok(if field == "q" {
        clean(input)
    } else {
        domain::clinic::clean_preserving_composition(input)
    })
}

fn required(input: &str, field: &'static str) -> Result<String> {
    let value = cleaned(input, REASON_LIMIT, field)?;
    (!value.is_empty())
        .then_some(value)
        .ok_or(Error::AppointmentField(field))
}

fn utc(t: OffsetDateTime) -> Result<String> {
    t.to_offset(UtcOffset::UTC)
        .format(&Rfc3339)
        .map_err(|_| Error::Unavailable)
}

// Declaration and lookup use a single policy; no broad patient directory or contact data.
const CURRENT_COLUMNS: &str = "a.id,a.patient_id,p.full_name,p.code,a.visit_id,v.service_date::text,
    a.scheduled_at,a.reason,a.preparation,a.status,a.version,e.cancel_reason,a.created_at,a.updated_at,
    a.created_by,a.updated_by";
const JOINS: &str = " FROM v2.appointments a JOIN v2.patients p ON a.patient_id=p.id
    LEFT JOIN v2.visits v ON a.visit_id=v.id
    JOIN v2.appointment_events e ON e.appointment_id=a.id AND e.version=a.version ";

fn item(row: Row) -> Result<Value> {
    // Legacy invalid dates stay visible but cannot be passed into a date
    // control, edited, or printed. Do not substitute a plausible date.
    let scheduled = row
        .try_get::<_, OffsetDateTime>(6)
        .ok()
        .filter(|&t| supported_time(t))
        .map(utc)
        .transpose()?;
    Ok(json!({
        "id":row.get::<_,i64>(0), "patient_id":row.get::<_,i64>(1),
        "patient_name":row.get::<_,String>(2), "patient_code":row.get::<_,String>(3),
        "visit_id":row.get::<_,Option<i64>>(4), "visit_date":row.get::<_,Option<String>>(5),
        "scheduled_at":scheduled, "reason":row.get::<_,String>(7),
        "preparation":row.get::<_,Option<String>>(8), "status":row.get::<_,String>(9),
        "version":row.get::<_,i64>(10), "cancel_reason":row.get::<_,Option<String>>(11),
        "created_at":utc(row.get(12))?, "updated_at":utc(row.get(13))?,
        "created_by":row.get::<_,i64>(14), "updated_by":row.get::<_,i64>(15),
    }))
}

#[derive(Debug)]
struct Event {
    id: i64,
    patient: i64,
    visit: Option<i64>,
    version: i64,
    action: &'static str,
    audit_action: &'static str,
    old_at: Option<OffsetDateTime>,
    new_at: OffsetDateTime,
    from: Option<String>,
    to: &'static str,
    reason: Option<String>,
    occurred_at: OffsetDateTime,
}

fn conflict(e: tokio_postgres::Error) -> Error {
    if e.code() == Some(&SqlState::UNIQUE_VIOLATION)
        && e.as_db_error().and_then(|err| err.constraint()) == Some("appointments_one_active_slot")
    {
        Error::AppointmentDuplicate
    } else {
        e.into()
    }
}

impl Session<'_> {
    pub async fn appointment_list(&self, f: Filter) -> Result<Value> {
        self.list_for_appointment(f, None).await
    }

    pub async fn appointment_search(&self, f: Search) -> Result<Value> {
        let q = f.q.as_ref().map(|q| cleaned(q, 120, "q")).transpose()?;
        self.list_for_appointment(
            Filter {
                from: f.from,
                to: f.to,
                status: f.status,
                patient_id: None,
                offset: f.offset,
                limit: f.limit,
            },
            q.filter(|q| !q.is_empty()),
        )
        .await
    }

    async fn list_for_appointment(&self, f: Filter, q: Option<String>) -> Result<Value> {
        self.require(Permission::ManageAppointments)?;
        let start = date(&f.from)
            .filter(|&d| supported_date(d))
            .ok_or(Error::AppointmentField("from"))?;
        let end = date(&f.to)
            .filter(|&d| supported_date(d))
            .ok_or(Error::AppointmentField("to"))?;
        if !(0..=30).contains(&(end - start).whole_days()) {
            return Err(Error::AppointmentField("to"));
        }
        let offset = f.offset.unwrap_or(0);
        if !(0..=100_000).contains(&offset) {
            return Err(Error::AppointmentField("offset"));
        }
        if f.patient_id.is_some_and(|id| id <= 0) {
            return Err(Error::AppointmentField("patient_id"));
        }
        let limit = page_size(f.limit).map_err(|_| Error::AppointmentField("limit"))?;
        let keys = q.map(|q| (search_key(&q), q.to_ascii_uppercase()));
        if keys.as_ref().is_some_and(|(name, _)| name.is_empty()) {
            return Err(Error::AppointmentField("q"));
        }
        let term = keys.as_ref().map(|(name, _)| name);
        let code = keys.as_ref().map(|(_, code)| code);
        let sql = format!(
            "SELECT {CURRENT_COLUMNS} {JOINS}
            WHERE a.scheduled_at >= ($1::date::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh')
              AND a.scheduled_at < (($2::date+1)::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh')
              AND ($3::text IS NULL OR a.status=$3)
              AND ($4::bigint IS NULL OR a.patient_id=$4)
              AND ($5::text IS NULL OR strpos(p.search_name,$5)>0 OR starts_with(p.code,$6))
            ORDER BY a.scheduled_at,a.id LIMIT $7 OFFSET $8"
        );
        let rows = self
            .tx
            .query(
                &sql,
                &[
                    &start,
                    &end,
                    &f.status.map(Status::code),
                    &f.patient_id,
                    &term,
                    &code,
                    &(limit + 1),
                    &offset,
                ],
            )
            .await?;
        let next =
            (rows.len() as i64 > limit && offset + limit <= 100_000).then_some(offset + limit);
        let items = rows
            .into_iter()
            .take(limit as usize)
            .map(item)
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"items":items,"next":next}))
    }

    pub async fn appointment_patients(&self, s: PatientSearch) -> Result<Value> {
        self.require(Permission::ManageAppointments)?;
        let q = cleaned(&s.q, 120, "q")?;
        let name = search_key(&q);
        if name.is_empty() || s.after.is_some_and(|id| id <= 0) {
            return Err(Error::AppointmentField(if name.is_empty() {
                "q"
            } else {
                "after"
            }));
        }
        let limit = page_size(s.limit).map_err(|_| Error::AppointmentField("limit"))?;
        let code = q.to_ascii_uppercase();
        let rows = self
            .tx
            .query(
                "SELECT id,code,full_name FROM v2.patients
             WHERE id>$1 AND (starts_with(search_name,$2) OR starts_with(code,$3))
             ORDER BY id LIMIT $4",
                &[&s.after.unwrap_or(0), &name, &code, &(limit + 1)],
            )
            .await?;
        Ok(page(rows.into_iter().map(|r| json!({
            "id":r.get::<_,i64>(0),"code":r.get::<_,String>(1),"full_name":r.get::<_,String>(2)
        })).collect(), limit, "id"))
    }

    pub async fn appointment(&self, id: i64) -> Result<Value> {
        self.require(Permission::ManageAppointments)?;
        if id <= 0 {
            return Err(Error::AppointmentField("id"));
        }
        let sql = format!("SELECT {CURRENT_COLUMNS} {JOINS} WHERE a.id=$1");
        item(
            self.tx
                .query_opt(&sql, &[&id])
                .await?
                .ok_or(Error::AppointmentMissing)?,
        )
    }

    pub(super) async fn replay_appointment(&self, id: i64, version: i64) -> Result<Value> {
        // Reconstruct the committed version from history, not current time/state.
        // The private remarks remain in the appointment only; no receipt copies.
        let row = self
            .tx
            .query_opt(
                "SELECT a.id,a.patient_id,p.full_name,p.code,a.visit_id,v.service_date::text,
                 e.new_scheduled_at,a.reason,a.preparation,e.new_status,e.version,e.cancel_reason,
                 a.created_at,e.occurred_at,a.created_by,e.actor_id
             FROM v2.appointments a JOIN v2.patients p ON a.patient_id=p.id
             LEFT JOIN v2.visits v ON a.visit_id=v.id
             JOIN v2.appointment_events e ON e.appointment_id=a.id
             WHERE a.id=$1 AND e.version=$2",
                &[&id, &version],
            )
            .await?
            .ok_or(Error::AppointmentMissing)?;
        item(row)
    }

    pub(super) async fn change_appointment(&self, c: Command) -> Result<Value> {
        self.require(Permission::ManageAppointments)?;
        let ev = match c {
            Command::Create(p) => self.make_appointment(p).await?,
            Command::Reschedule(id, p) => {
                self.edit_appointment(
                    id,
                    p.version,
                    Edit::Reschedule(parse_time(p.scheduled_at.as_deref())?),
                )
                .await?
            }
            Command::Cancel(id, p) => {
                self.edit_appointment(id, p.version, Edit::Cancel(required(&p.reason, "reason")?))
                    .await?
            }
            Command::Status(id, p) => {
                self.edit_appointment(id, p.version, Edit::Status(p.status))
                    .await?
            }
        };
        self.tx.execute(
            "INSERT INTO v2.appointment_events
                (appointment_id,version,actor_id,occurred_at,action,old_scheduled_at,new_scheduled_at,old_status,new_status,cancel_reason)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
            &[&ev.id,&ev.version,&self.user.id,&ev.occurred_at,&ev.action,&ev.old_at,&ev.new_at,&ev.from,&ev.to,&ev.reason],
        ).await?;
        self.log_clinic(
            ev.audit_action,
            ev.visit.is_none().then_some(ev.patient),
            ev.visit,
        )
        .await?;
        self.appointment(ev.id).await
    }

    async fn make_appointment(&self, p: NewAppointment) -> Result<Event> {
        if p.patient_id <= 0
            || self
                .tx
                .query_opt("SELECT id FROM v2.patients WHERE id=$1", &[&p.patient_id])
                .await?
                .is_none()
        {
            return Err(Error::AppointmentField("patient_id"));
        }
        if let Some(visit) = p.visit_id
            && (visit <= 0 || self.tx.query_opt(
                "SELECT id FROM v2.visits WHERE id=$1 AND patient_id=$2 AND status <> 'cancelled' FOR SHARE",
                &[&visit,&p.patient_id],
            ).await?.is_none())
        {
            return Err(Error::AppointmentField("visit_id"));
        }
        let scheduled = parse_time(p.scheduled_at.as_deref())?;
        let reason = required(&p.reason, "reason")?;
        let prep = p
            .preparation
            .map(|s| cleaned(&s, PREPARATION_LIMIT, "preparation"))
            .transpose()?
            .filter(|s| !s.is_empty());
        let row = self.tx.query_opt(
            "INSERT INTO v2.appointments(patient_id,visit_id,scheduled_at,reason,preparation,created_by,updated_by)
             SELECT $1,$2,$3,$4,$5,$6,$6 WHERE $3>v2.clinic_now() RETURNING id,updated_at",
            &[&p.patient_id,&p.visit_id,&scheduled,&reason,&prep,&self.user.id],
        ).await.map_err(conflict)?.ok_or(Error::AppointmentField("scheduled_at"))?;
        Ok(Event {
            id: row.get(0),
            patient: p.patient_id,
            visit: p.visit_id,
            version: 1,
            action: "create",
            audit_action: "appointment.create",
            old_at: None,
            new_at: scheduled,
            from: None,
            to: "scheduled",
            reason: None,
            occurred_at: row.get(1),
        })
    }

    async fn edit_appointment(&self, id: i64, version: i64, edit: Edit) -> Result<Event> {
        if id <= 0 || version <= 0 {
            return Err(Error::AppointmentField(if id <= 0 {
                "id"
            } else {
                "version"
            }));
        }
        let row=self.tx.query_opt(
            "SELECT patient_id,visit_id,scheduled_at,status,version FROM v2.appointments WHERE id=$1 FOR UPDATE",
            &[&id],
        ).await?.ok_or(Error::AppointmentMissing)?;
        if row.get::<_, i64>(4) != version {
            return Err(Error::Stale);
        }
        let old_at: OffsetDateTime = row
            .try_get(2)
            .ok()
            .filter(|&t| supported_time(t))
            .ok_or(Error::AppointmentField("scheduled_at"))?;
        let from: String = row.get(3);
        let (new_at, to, reason, action, audit_action) = match edit {
            Edit::Reschedule(at) if from == "scheduled" && at != old_at => (
                at,
                "scheduled",
                None,
                "reschedule",
                "appointment.reschedule",
            ),
            Edit::Reschedule(at) if from == "scheduled" && at == old_at => {
                return Err(Error::AppointmentField("scheduled_at"));
            }
            Edit::Cancel(reason) if from == "scheduled" => (
                old_at,
                "cancelled",
                Some(reason),
                "cancel",
                "appointment.cancel",
            ),
            Edit::Status(Status::Arrived) if from == "scheduled" => {
                (old_at, "arrived", None, "status", "appointment.status")
            }
            Edit::Status(Status::NoShow) if from == "scheduled" => {
                (old_at, "no_show", None, "status", "appointment.status")
            }
            Edit::Status(Status::Completed) if from == "arrived" => {
                (old_at, "completed", None, "status", "appointment.status")
            }
            _ => return Err(Error::AppointmentState),
        };
        let row2=self.tx.query_opt(
            "UPDATE v2.appointments SET scheduled_at=$2,status=$3,version=version+1,updated_by=$4,updated_at=v2.clinic_now()
             WHERE id=$1 AND (NOT $5::boolean OR $2>v2.clinic_now())
                         AND ($3<>'no_show' OR scheduled_at<=v2.clinic_now())
             RETURNING version,updated_at",
            &[&id,&new_at,&to,&self.user.id,&(action=="reschedule")],
        ).await.map_err(conflict)?.ok_or(if action=="reschedule" { Error::AppointmentField("scheduled_at") } else { Error::AppointmentState })?;
        Ok(Event {
            id,
            patient: row.get(0),
            visit: row.get(1),
            version: row2.get(0),
            action,
            audit_action,
            old_at: Some(old_at),
            new_at,
            from: Some(from),
            to,
            reason,
            occurred_at: row2.get(1),
        })
    }
}

enum Edit {
    Reschedule(OffsetDateTime),
    Cancel(String),
    Status(Status),
}
