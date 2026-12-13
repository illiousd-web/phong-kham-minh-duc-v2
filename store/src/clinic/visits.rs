use super::*;
use domain::clinic::{can_transition, date};
use time::Date;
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
        let row = self
            .tx
            .query_opt(
                "INSERT INTO v2.visits(patient_id) VALUES ($1)
             ON CONFLICT (patient_id) WHERE status IN ('registered','waiting','in_progress')
             DO NOTHING RETURNING *",
                &[&patient],
            )
            .await?
            .ok_or(Error::ActiveVisit)?;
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

    pub async fn cancel_visit(&self, id: i64, version: i64) -> Result<Value> {
        self.require(Permission::Reception)?;
        self.move_visit(id, version, "cancelled").await
    }

    pub async fn examine(&self, id: i64, version: i64, status: &str) -> Result<Value> {
        self.require(Permission::Examine)?;
        if !matches!(status, "in_progress" | "completed") {
            return Err(Error::WrongTransition);
        }
        self.move_visit(id, version, status).await
    }

    pub(super) async fn move_visit(&self, id: i64, version: i64, status: &str) -> Result<Value> {
        // Check the client's version after acquiring the row, before allocating a number.
        let row = self.tx.query_opt(
            "SELECT version,status,service_date,queue_number FROM v2.visits WHERE id=$1 FOR UPDATE",
            &[&id]).await?.ok_or(Error::MissingRecord)?;
        if row.get::<_, i64>("version") != version {
            return Err(Error::Stale);
        }
        if !can_transition(row.get("status"), status) {
            return Err(Error::WrongTransition);
        }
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
        self.log_clinic(event, None, Some(id)).await?;
        Ok(visit_data(&updated))
    }

    pub async fn queue(
        &self,
        day: &str,
        status: Option<&str>,
        after: Option<i64>,
        limit: Option<i64>,
    ) -> Result<Value> {
        self.require(Permission::ClinicRead)?;
        let day = date(day).ok_or(Error::Invalid)?;
        let limit = page_size(limit)?;
        if !matches!(
            status,
            None | Some("waiting" | "in_progress" | "completed" | "cancelled")
        ) || after.is_some_and(|n| n < 0)
        {
            return Err(Error::Invalid);
        }
        let rows = self.tx.query(
            "SELECT v.*,p.code,p.full_name FROM v2.visits v JOIN v2.patients p ON p.id=v.patient_id
             WHERE service_date=$1 AND ($2::text IS NULL OR status=$2) AND queue_number>$3
             ORDER BY queue_number LIMIT $4",&[&day,&status,&after.unwrap_or(0),&(limit+1)]).await?;
        let items = rows
            .iter()
            .map(|row| {
                let mut item = visit_data(row);
                item["code"] = json!(row.get::<_, &str>("code"));
                item["full_name"] = json!(row.get::<_, &str>("full_name"));
                item
            })
            .collect();
        self.log_clinic("queue.list", None, None).await?;
        Ok(page(items, limit, "queue_number"))
    }
}
