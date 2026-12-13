//! Patient administrative fields use an independent version. No changes to K3
//! duplicate confirmation, allergy history, generated patient IDs or visit state.
use super::*;
use Error::AdministrativeField as Field;
use domain::clinic::{clean, compact_phone};
use std::collections::BTreeMap;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    id: i64,
    version: i64,
    patient: BTreeMap<String, Option<String>>,
}

fn merge_input(profile: &mut Value, patch: &Patch) -> Result<()> {
    if patch.patient.is_empty() {
        return Err(Field("patient"));
    }
    for (key, v) in &patch.patient {
        let (field, max) = match key.as_str() {
            "sex" => ("sex", 8),
            "ethnicity_code" => ("ethnicity_code", 80),
            "occupation_code" => ("occupation_code", 80),
            "province_code" => ("province_code", 2),
            "commune_code" => ("commune_code", 5),
            "address_detail" => ("address_detail", 300),
            "emergency_name" => ("emergency_name", 120),
            "emergency_relationship" => ("emergency_relationship", 100),
            "emergency_phone" => ("emergency_phone", 40),
            _ => return Err(Error::Invalid),
        };
        let Some(raw) = v else {
            profile[field] = Value::Null;
            continue;
        };
        // Do not turn invisible characters or blanks into a different code.
        if raw.chars().any(char::is_control)
            || raw.chars().count() > max
            || (field.ends_with("_code") && clean(raw) != *raw)
        {
            return Err(Field(field));
        }
        let s = clean(raw);
        profile[field] = if s.is_empty() {
            Value::Null
        } else if field == "emergency_phone" {
            json!(compact_phone(&s).ok_or(Field(field))?)
        } else {
            json!(s)
        };
    }
    if !matches!(
        profile["sex"].as_str(),
        None | Some("Nam" | "Nữ" | "Khác" | "Không rõ")
    ) {
        return Err(Field("sex"));
    }
    Ok(())
}

impl Session<'_> {
    pub async fn administrative(&self, id: i64) -> Result<Value> {
        self.require(Permission::AdministrativeRead)?;
        if !Permission::Reception.allows(&self.user.roles) {
            // Hold the current assignment while reading. A visit that has
            // ended or moved to another doctor does not authorize this read.
            self.tx
                .query_opt(
                    "SELECT id FROM v2.visits
                 WHERE patient_id=$1 AND doctor_id=$2
                   AND status IN ('registered','waiting','in_progress')
                 LIMIT 1 FOR SHARE",
                    &[&id, &self.user.id],
                )
                .await?
                .ok_or(Error::Forbidden)?;
        }
        let row = self
            .tx
            .query_opt(
                "SELECT v2.patient_profile(p) FROM v2.patients p WHERE p.id=$1",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        self.log_clinic("patient.administrative.view", Some(id), None)
            .await?;
        Ok(row.get(0))
    }

    // Keep historic names (including retired references) on unrelated edits.
    // A new choice comes from a locked, active catalog row, never client text.
    async fn resolve_choices(&self, old: &Value, p: &mut Value) -> Result<()> {
        // Match load_catalog's exclusive gate. Even a two-level replacement
        // cannot split parent/child validation across catalogue generations.
        self.tx
            .query_one("SELECT pg_advisory_xact_lock_shared(20261212,17)", &[])
            .await?;
        let address_changed =
            old["province_code"] != p["province_code"] || old["commune_code"] != p["commune_code"];
        for (kind, field) in [
            ("ethnicity", "ethnicity_code"),
            ("occupation", "occupation_code"),
            ("province", "province_code"),
            ("commune", "commune_code"),
        ] {
            let changed = old[field] != p[field];
            let verify_pair = address_changed
                && matches!(kind, "province" | "commune")
                && !p["commune_code"].is_null();
            if !changed && !verify_pair {
                continue;
            }
            let Some(code) = p[field].as_str() else {
                p[kind] = Value::Null;
                continue;
            };
            let row = self
                .tx
                .query_opt(
                    "SELECT name,parent_code FROM v2.standard_catalog
                 WHERE kind=$1 AND code=$2 AND active FOR SHARE",
                    &[&kind, &code],
                )
                .await?
                .ok_or(Field(field))?;
            if kind == "commune"
                && row.get::<_, Option<&str>>("parent_code") != p["province_code"].as_str()
            {
                return Err(Field(field));
            }
            if changed {
                p[kind] = json!(row.get::<_, &str>("name"));
            }
        }
        Ok(())
    }

    // Never put either snapshot in the general audit log or in a retry receipt.
    pub(super) async fn patient_history(
        &self,
        id: i64,
        before: &Value,
        after: &Value,
    ) -> Result<()> {
        self.tx.execute(
            "INSERT INTO v2.patient_administrative_history(patient_id,actor_id,before_profile,after_profile)
             VALUES ($1,$2,$3,$4)",
            &[&id,&self.user.id,before,after],
        ).await?;
        Ok(())
    }

    pub async fn patch_administrative(&self, key: &str, p: Patch) -> Result<Value> {
        self.require(Permission::Reception)?;
        self.versioned_profile_receipt(
            "patient.administrative",
            key,
            &p,
            self.apply_administrative(&p),
        )
        .await
    }

    async fn apply_administrative(&self, patch: &Patch) -> Result<Value> {
        let id = patch.id;
        let old: Value = self
            .tx
            .query_opt(
                "SELECT v2.patient_profile(p) FROM v2.patients p WHERE id=$1 FOR NO KEY UPDATE",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?
            .get(0);
        if old["version"] != patch.version {
            return Err(Error::Stale);
        }
        let mut p = old.clone();
        merge_input(&mut p, patch)?;
        self.resolve_choices(&old, &mut p).await?;
        let v = |k: &str| p[k].as_str();
        let updated: Value = self
            .tx
            .query_opt(
                "UPDATE v2.patients AS p SET administrative_version=administrative_version+1,
              sex=$3,ethnicity_code=$4,ethnicity=$5,occupation_code=$6,occupation=$7,
              province_code=$8,province=$9,commune_code=$10,commune=$11,address_detail=$12,
              emergency_name=$13,emergency_relationship=$14,emergency_phone=$15
             WHERE id=$1 AND administrative_version=$2
             RETURNING v2.patient_profile(p)",
                &[
                    &id,
                    &patch.version,
                    &v("sex"),
                    &v("ethnicity_code"),
                    &v("ethnicity"),
                    &v("occupation_code"),
                    &v("occupation"),
                    &v("province_code"),
                    &v("province"),
                    &v("commune_code"),
                    &v("commune"),
                    &v("address_detail"),
                    &v("emergency_name"),
                    &v("emergency_relationship"),
                    &v("emergency_phone"),
                ],
            )
            .await?
            .ok_or(Error::Stale)?
            .get(0);
        self.patient_history(id, &old, &updated).await?;
        self.log_clinic("patient.administrative", Some(id), None)
            .await?;
        Ok(json!({"version":updated["version"]}))
    }
}
