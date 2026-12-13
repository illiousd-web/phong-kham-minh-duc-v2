mod duplicates;
use super::*;
use domain::clinic::{clean, compact_phone, date, search_key};
use duplicates::Target;
use time::Date;
use tokio_postgres::Row;

fn summary(row: &Row) -> Value {
    json!({"id":row.get::<_,i64>("id"), "code":row.get::<_,&str>("code"),
        "full_name":row.get::<_,&str>("full_name"),
        "birth_date":row.get::<_,Option<Date>>("birth_date").map(|d|d.to_string()),
        "phone":row.get::<_,Option<&str>>("phone"), "version":row.get::<_,i64>("version")})
}

fn allergy(row: &Row) -> Value {
    let state = row.get::<_, Option<&str>>("state").unwrap_or("unknown");
    json!({"state":state, "details":row.get::<_,Option<&str>>("details"),
        "warning":(state == "unknown").then_some("Dị ứng chưa xác định")})
}

struct Fields {
    name: String,
    search: String,
    phone: Option<String>,
    birth: Option<Date>,
}

impl Session<'_> {
    async fn validate(&self, patient: Patient) -> Result<Fields> {
        let name = clean(&patient.full_name);
        let search = search_key(&name);
        if !(1..=120).contains(&name.chars().count()) || search.is_empty() || name.contains('\0') {
            return Err(Error::Invalid);
        }
        let birth = if let Some(input) = patient.birth_date {
            let day = date(&input).ok_or(Error::Invalid)?;
            let today: Date = self
                .tx
                .query_one(
                    "SELECT (clock_timestamp() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date",
                    &[],
                )
                .await?
                .get(0);
            if day > today {
                return Err(Error::Invalid);
            }
            Some(day)
        } else {
            None
        };
        let phone = patient
            .phone
            .as_deref()
            .map(|p| compact_phone(p).ok_or(Error::Invalid))
            .transpose()?;
        Ok(Fields {
            name,
            search,
            phone,
            birth,
        })
    }

    pub(super) async fn new_patient(&self, mut p: Patient, key_hash: &[u8]) -> Result<Value> {
        let confirmation = p.confirm_duplicates.take();
        let f = self.validate(p).await?;
        let reviewed = self
            .review(&f, Target::Create(key_hash), confirmation.as_deref())
            .await?;
        let row = self.tx.query_one(
            "INSERT INTO v2.patients(full_name,search_name,birth_date,phone) VALUES ($1,$2,$3,$4)
             RETURNING id,code,version", &[&f.name,&f.search,&f.birth,&f.phone]).await?;
        let id: i64 = row.get("id");
        self.tx.execute("INSERT INTO v2.allergy_history(patient_id,actor_id,state) VALUES ($1,$2,'unknown')",
            &[&id, &self.user.id]).await?;
        self.log_patient("patient.create", id, reviewed).await?;
        Ok(
            json!({"id":id,"code":row.get::<_,&str>("code"),"version":row.get::<_,i64>("version"),
            "allergy":{"state":"unknown","warning":"Dị ứng chưa xác định","details":null}}),
        )
    }

    pub async fn edit_patient(
        &self,
        id: i64,
        version: i64,
        changes: PatientChanges,
        confirmation: Option<&str>,
    ) -> Result<Value> {
        self.require(Permission::Reception)?;
        if changes.full_name.is_none() && changes.birth_date.is_none() && changes.phone.is_none() {
            return Err(Error::Invalid);
        }
        let old = self
            .tx
            .query_opt(
                "SELECT id,code,full_name,birth_date,phone,version,search_name FROM v2.patients WHERE id=$1",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        if old.get::<_, i64>("version") != version {
            return Err(Error::Stale);
        }
        let f = self
            .validate(Patient {
                confirm_duplicates: None,
                full_name: changes
                    .full_name
                    .unwrap_or_else(|| old.get("full_name"))
                    .ok_or(Error::Invalid)?,
                birth_date: changes.birth_date.unwrap_or_else(|| {
                    old.get::<_, Option<Date>>("birth_date")
                        .map(|d| d.to_string())
                }),
                phone: changes.phone.unwrap_or_else(|| old.get("phone")),
            })
            .await?;
        let reviewed = self
            .review(
                &f,
                Target::Edit {
                    id,
                    version,
                    old_name: old.get("search_name"),
                },
                confirmation,
            )
            .await?;
        let row = self.tx.query_opt(
            "UPDATE v2.patients SET full_name=$3,search_name=$4,birth_date=$5,phone=$6,version=version+1
             WHERE id=$1 AND version=$2 RETURNING version,id,code,full_name,birth_date,phone",
            &[&id,&version,&f.name,&f.search,&f.birth,&f.phone]).await?;
        let updated = row.ok_or(Error::Stale)?;
        let version = updated.get::<_, i64>(0);
        self.patient_history(id, &summary(&old), &summary(&updated))
            .await?;
        self.log_patient("patient.edit", id, reviewed).await?;
        Ok(json!({"id":id,"version":version}))
    }

    async fn patient_version(&self, id: i64, row: Option<Row>) -> Result<i64> {
        if let Some(row) = row {
            return Ok(row.get(0));
        }
        self.check_patient(id).await?;
        Err(Error::Stale)
    }

    pub(super) async fn check_patient(&self, id: i64) -> Result<()> {
        self.tx
            .query_opt("SELECT 1 FROM v2.patients WHERE id=$1", &[&id])
            .await?
            .ok_or(Error::MissingRecord)?;
        Ok(())
    }

    pub(super) async fn assess(&self, a: Assessment) -> Result<Value> {
        let details = a.details.as_deref().map(clean);
        if !a.state.valid(details.as_deref()) {
            return Err(Error::AllergyDetails);
        }
        // Serialize appends for this patient before allocating history IDs.
        let row = self.tx.query_opt(
            "UPDATE v2.patients SET version=version+1 WHERE id=$1 AND version=$2 RETURNING version",
            &[&a.patient_id, &a.version]).await?;
        let version = self.patient_version(a.patient_id, row).await?;
        let id:i64 = self.tx.query_one(
            "INSERT INTO v2.allergy_history(patient_id,actor_id,state,details) VALUES ($1,$2,$3,$4) RETURNING id",
            &[&a.patient_id,&self.user.id,&a.state.code(),&details]).await?.get(0);
        self.log_clinic("allergy.append", Some(a.patient_id), None)
            .await?;
        Ok(json!({"id":id,"patient_id":a.patient_id,"version":version}))
    }

    pub async fn patient(&self, id: i64) -> Result<Value> {
        self.require(Permission::ClinicRead)?;
        let row = self
            .tx
            .query_opt(
                "SELECT p.*,a.state,a.details,v.id AS active_visit_id FROM v2.patients p
             LEFT JOIN v2.visits v ON v.patient_id=p.id AND v.status IN ('registered','waiting','in_progress')
             LEFT JOIN LATERAL (SELECT state,details FROM v2.allergy_history
                 WHERE patient_id=p.id ORDER BY id DESC LIMIT 1) a ON true WHERE p.id=$1",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        let mut result = summary(&row);
        result["active_visit_id"] = json!(row.get::<_, Option<i64>>("active_visit_id"));
        if Permission::Clinical.allows(&self.user.roles) {
            result["allergy"] = allergy(&row);
        }
        self.log_clinic("patient.view", Some(id), None).await?;
        Ok(result)
    }

    pub async fn history(&self, id: i64, before: Option<i64>, limit: Option<i64>) -> Result<Value> {
        self.require(Permission::Clinical)?;
        let limit = page_size(limit)?;
        if before.is_some_and(|id| id <= 0) {
            return Err(Error::Invalid);
        }
        self.check_patient(id).await?;
        let rows = self
            .tx
            .query(
                "SELECT id,actor_id,state,details,
                to_char(recorded_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')
             FROM v2.allergy_history WHERE patient_id=$1 AND ($2::bigint IS NULL OR id<$2)
             ORDER BY id DESC LIMIT $3",
                &[&id, &before, &(limit + 1)],
            )
            .await?;
        let items = rows
            .iter()
            .map(|r| {
                let mut entry = allergy(r);
                entry["id"] = json!(r.get::<_, i64>(0));
                entry["actor_id"] = json!(r.get::<_, i64>(1));
                entry["recorded_at"] = json!(r.get::<_, &str>(4));
                entry
            })
            .collect();
        self.log_clinic("allergy.history", Some(id), None).await?;
        Ok(page(items, limit, "id"))
    }

    pub async fn search(&self, q: &str, after: Option<i64>, limit: Option<i64>) -> Result<Value> {
        self.require(Permission::ClinicRead)?;
        let limit = page_size(limit)?;
        let key = search_key(q);
        if key.contains('\0') || key.chars().count() > 120 || after.is_some_and(|i| i < 0) {
            return Err(Error::Invalid);
        }
        let rows = self
            .tx
            .query(
                "SELECT * FROM v2.patients WHERE id>$1 AND
             (strpos(search_name,$2)>0 OR code=$3 OR phone_key=v2.phone_key($5)) ORDER BY id LIMIT $4",
                &[
                    &after.unwrap_or(0),
                    &key,
                    &key.to_ascii_uppercase(),
                    &(limit + 1),
                    &compact_phone(q),
                ],
            )
            .await?;
        self.log_clinic("patient.search", None, None).await?;
        Ok(page(rows.iter().map(summary).collect(), limit, "id"))
    }
}
