//! L1 is a separate extension. No changes to K3 duplicate confirmation,
//! visit/exam state or the patient version used for allergy history.
use super::*;
use Error::AdministrativeField as Field;
use tokio_postgres::Row;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    id: i64,
    version: i64,
    patient: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentQuery {
    document_number: String,
    after: Option<i64>,
    limit: Option<i64>,
}

// Allowlist both the full response and the only field names that may enter audit.
const FIELDS: [&str; 14] = [
    "sex",
    "document_type",
    "document_number",
    "ethnicity_code",
    "ethnicity",
    "province_code",
    "province",
    "commune_code",
    "commune",
    "official_commune_code",
    "occupation_code",
    "occupation",
    "workplace",
    "address_detail",
];

fn merge_input(profile: &mut Value, patch: &Patch) -> Result<()> {
    if patch.patient.is_empty() {
        return Err(Field("patient"));
    }
    for (key, v) in &patch.patient {
        let (field, max) = match key.as_str() {
            "sex" => ("sex", 4),
            "document_type" => ("document_type", 8),
            "document_number" => ("document_number", 40),
            "ethnicity_code" => ("ethnicity_code", 80),
            "province_code" => ("province_code", 80),
            "commune_code" => ("commune_code", 80),
            "occupation_code" => ("occupation_code", 80),
            "occupation" => ("occupation", 180),
            "workplace" => ("workplace", 300),
            "address_detail" => ("address_detail", 300),
            _ => return Err(Error::Invalid),
        };
        if v.is_null() {
            profile[field] = Value::Null;
            continue;
        }
        let s = v.as_str().ok_or(Field(field))?.trim();
        if s.chars().count() > max || s.chars().any(char::is_control) {
            return Err(Field(field));
        }
        profile[field] = json!((!s.is_empty()).then_some(s));
    }
    if !matches!(profile["sex"].as_str(), None | Some("Nam" | "Nữ" | "Khác")) {
        return Err(Field("sex"));
    }
    let n = profile["document_number"].as_str();
    let valid = match profile["document_type"].as_str() {
        Some("identity") => {
            n.is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_digit()))
        }
        Some("passport") => n.is_some_and(valid_passport),
        Some("none") | None if n.is_none() => true,
        _ => return Err(Field("document_type")),
    };
    if !valid {
        return Err(Field("document_number"));
    }
    Ok(())
}

fn valid_passport(s: &str) -> bool {
    (6..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Session<'_> {
    async fn administrative_row(&self, id: i64) -> Result<Value> {
        let row = self
            .tx
            .query_opt(
                "SELECT a.* FROM v2.patient_administrative a WHERE patient_id=$1",
                &[&id],
            )
            .await?;
        let version = row.as_ref().map_or(0, |r| r.get::<_, i64>("version"));
        let mut profile = json!({"id":id, "version":version});
        for field in FIELDS {
            profile[field] = json!(row.as_ref().and_then(|r| r.get::<_, Option<&str>>(field)));
        }
        Ok(profile)
    }

    pub async fn administrative(&self, id: i64) -> Result<Value> {
        self.require(Permission::AdministrativeRead)?;
        if Permission::Reception.allows(&self.user.roles) {
            self.check_patient(id).await?;
        } else {
            // A doctor needs their own assigned visit. Hold it until the access
            // audit commits so a concurrent transfer cannot race the disclosure.
            self.tx.query_opt(
                "SELECT id FROM v2.visits WHERE patient_id=$1 AND doctor_id=$2 LIMIT 1 FOR SHARE",
                &[&id,&self.user.id],
            ).await?.ok_or(Error::Forbidden)?;
        }
        let result = self.administrative_row(id).await?;
        let action = if result["document_number"].is_null() {
            "patient_administrative_viewed"
        } else {
            "patient_document_viewed"
        };
        self.log_clinic(action, Some(id), None).await?;
        Ok(result)
    }

    pub async fn document_search(&self, q: DocumentQuery) -> Result<Value> {
        self.require(Permission::AdministrativeRead)?;
        let number = q.document_number.trim();
        if !valid_passport(number) {
            return Err(Field("document_number"));
        }
        let limit = page_size(q.limit)?;
        let after = q.after.unwrap_or(0);
        if after < 0 {
            return Err(Error::Invalid);
        }
        let reception = Permission::Reception.allows(&self.user.roles);
        // Never return the unmasked number via this path. No LIKE pattern,
        // accent folding, case folding, or conversion to a numeric identifier.
        let rows = self
            .tx
            .query(
                "SELECT p.*,a.document_type,'••••'||right(a.document_number,4) AS document_masked
             FROM v2.patient_administrative a JOIN v2.patients p ON p.id=a.patient_id
             WHERE a.document_number=$1 AND p.id>$2 AND ($3 OR EXISTS
                (SELECT 1 FROM v2.visits v WHERE v.patient_id=p.id AND v.doctor_id=$4))
             ORDER BY p.id LIMIT $5",
                &[&number, &after, &reception, &self.user.id, &(limit + 1)],
            )
            .await?;
        let items = rows
            .iter()
            .map(|r| {
                let mut p = patients::summary(r);
                p["document_type"] = json!(r.get::<_, &str>("document_type"));
                p["document_masked"] = json!(r.get::<_, &str>("document_masked"));
                p
            })
            .collect();
        self.log_clinic("patient_document_search", None, None)
            .await?;
        Ok(page(items, limit, "id"))
    }

    async fn active_choice(&self, kind: &str, code: &str, field: &'static str) -> Result<Row> {
        self.tx
            .query_opt(
                "SELECT name,parent_code,official_code FROM v2.standard_catalog
             WHERE kind=$1 AND code=$2 AND active FOR SHARE",
                &[&kind, &code],
            )
            .await?
            .ok_or(Field(field))
    }

    // Only resolve new choices. An unrelated edit must preserve original names,
    // including retired entries and the exact historical TMS / official pair.
    async fn resolve_choices(&self, old: &Value, p: &mut Value, patch: &Patch) -> Result<()> {
        let province_changed = old["province_code"] != p["province_code"];
        let commune_changed = old["commune_code"] != p["commune_code"];
        if province_changed || (commune_changed && !p["commune_code"].is_null()) {
            if let Some(code) = p["province_code"].as_str() {
                let row = self
                    .active_choice("province", code, "province_code")
                    .await?;
                if province_changed {
                    p["province"] = json!(row.get::<_, &str>("name"));
                }
            } else {
                p["province"] = Value::Null;
            }
        }
        if province_changed || commune_changed {
            if let Some(code) = p["commune_code"].as_str() {
                let row = self.active_choice("commune", code, "commune_code").await?;
                if row.get::<_, Option<&str>>("parent_code") != p["province_code"].as_str() {
                    return Err(Field("commune_code"));
                }
                p["commune"] = json!(row.get::<_, &str>("name"));
                p["official_commune_code"] = json!(row.get::<_, Option<&str>>("official_code"));
            } else {
                p["commune"] = Value::Null;
                p["official_commune_code"] = Value::Null;
            }
        }
        if old["ethnicity_code"] != p["ethnicity_code"] {
            p["ethnicity"] = if let Some(code) = p["ethnicity_code"].as_str() {
                let row = self
                    .active_choice("ethnicity", code, "ethnicity_code")
                    .await?;
                json!(row.get::<_, &str>("name"))
            } else {
                Value::Null
            };
        }
        // Free text is an explicit alternative, never an inferred standard code.
        if patch.patient.contains_key("occupation")
            && !patch.patient.contains_key("occupation_code")
        {
            p["occupation_code"] = Value::Null;
        }
        if let Some(code) = p["occupation_code"].as_str() {
            if p["occupation_code"] != old["occupation_code"] {
                let row = self
                    .active_choice("occupation", code, "occupation_code")
                    .await?;
                p["occupation"] = json!(row.get::<_, &str>("name"));
            } else {
                p["occupation"] = old["occupation"].clone();
            }
        } else if !old["occupation_code"].is_null() && !patch.patient.contains_key("occupation") {
            p["occupation"] = Value::Null;
        }
        Ok(())
    }

    async fn duplicate_document(&self, id: i64, number: Option<&str>) -> Result<bool> {
        let Some(number) = number else {
            return Ok(false);
        };
        // Serialize equal-number proposals, not all admissions. Different
        // patients can still legitimately share a document; warn, do not merge.
        self.tx
            .query_one(
                "SELECT pg_advisory_xact_lock(hashtextextended($1,17))",
                &[&number],
            )
            .await?;
        Ok(self
            .tx
            .query_opt(
                "SELECT patient_id FROM v2.patient_administrative
             WHERE document_number=$1 AND patient_id<>$2 LIMIT 1",
                &[&number, &id],
            )
            .await?
            .is_some())
    }

    pub async fn patch_administrative(&self, patch: Patch) -> Result<Value> {
        self.require(Permission::Reception)?;
        let id = patch.id;
        // The parent is present even for a first PATCH. Read the extension in
        // a second statement after the row lock, under READ COMMITTED.
        self.tx
            .query_opt(
                "SELECT id FROM v2.patients WHERE id=$1 FOR NO KEY UPDATE",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        let old = self.administrative_row(id).await?;
        if old["version"] != patch.version {
            return Err(Error::Stale);
        }
        let mut p = old.clone();
        merge_input(&mut p, &patch)?;
        // A numeric identity can also look like a passport. Never reinterpret
        // an existing value just because the operator changed the type.
        if p["document_type"] != old["document_type"]
            && !old["document_number"].is_null()
            && !patch.patient.contains_key("document_number")
        {
            return Err(Field("document_number"));
        }
        self.resolve_choices(&old, &mut p, &patch).await?;
        let value = |k: &str| p[k].as_str();
        let duplicate = self
            .duplicate_document(id, value("document_number"))
            .await?;
        let changed: Vec<_> = FIELDS.into_iter().filter(|&k| p[k] != old[k]).collect();
        let version = patch.version.checked_add(1).ok_or(Error::Stale)?;
        let count = self.tx.execute(
            "INSERT INTO v2.patient_administrative AS a
              (patient_id,version,sex,document_type,document_number,ethnicity_code,ethnicity,
               province_code,province,commune_code,commune,official_commune_code,
               occupation_code,occupation,workplace,address_detail)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
             ON CONFLICT (patient_id) DO UPDATE SET
              version=excluded.version,sex=excluded.sex,document_type=excluded.document_type,
              document_number=excluded.document_number,ethnicity_code=excluded.ethnicity_code,
              ethnicity=excluded.ethnicity,province_code=excluded.province_code,province=excluded.province,
              commune_code=excluded.commune_code,commune=excluded.commune,
              official_commune_code=excluded.official_commune_code,occupation_code=excluded.occupation_code,
              occupation=excluded.occupation,workplace=excluded.workplace,address_detail=excluded.address_detail
             WHERE a.version=$17",
            &[&id,&version,&value("sex"),&value("document_type"),&value("document_number"),
              &value("ethnicity_code"),&value("ethnicity"),&value("province_code"),&value("province"),
              &value("commune_code"),&value("commune"),&value("official_commune_code"),
              &value("occupation_code"),&value("occupation"),&value("workplace"),&value("address_detail"),
              &patch.version],
        ).await?;
        if count != 1 {
            return Err(Error::Stale);
        }
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,patient_id,administrative_fields)
             VALUES ($1,'patient_administrative_updated',$2,$3)",
                &[&self.user.id, &id, &changed],
            )
            .await?;
        let mut warnings = Vec::new();
        if duplicate {
            warnings.push("Trùng số giấy tờ với hồ sơ khác; cần kiểm tra lại. Hồ sơ vẫn được lưu.");
        }
        Ok(json!({"id":id,"version":version,"warnings":warnings}))
    }
}
