//! Appointment search accepts patient terms in JSON only, never in URLs.
use super::*;
use store::clinic::{Creation, appointments::Command};

fn id(uri: &Uri) -> Result<i64> {
    uri.path()
        .strip_prefix("/api/v2/appointments/")
        .and_then(|s| s.split('/').next())
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|&n| n > 0)
        .ok_or(Error::AppointmentField("id"))
}

pub(super) async fn perform(
    session: &Session<'_>,
    op: Endpoint,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Value> {
    let c = match op {
        AppointmentList => return session.appointment_list(query(uri)?).await,
        AppointmentSearch => return session.appointment_search(parse(body)?).await,
        AppointmentPatients => return session.appointment_patients(parse(body)?).await,
        AppointmentDetail => return session.appointment(id(uri)?).await,
        AppointmentCreate => Command::Create(parse(body)?),
        AppointmentReschedule => Command::Reschedule(id(uri)?, parse(body)?),
        AppointmentCancel => Command::Cancel(id(uri)?, parse(body)?),
        AppointmentStatus => Command::Status(id(uri)?, parse(body)?),
        _ => return Err(Error::Forbidden),
    };
    session
        .create_record(key(headers)?, Creation::Appointment(c))
        .await
}
