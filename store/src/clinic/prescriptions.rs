use super::{visits::VisitAction, *};
use domain::clinic::clean;
use domain::drugs::drug_key;
use std::{collections::HashSet, sync::OnceLock};

const RX_UNKNOWN: &str = "RX_ALLERGY_UNKNOWN";
const RX_MATCH: &str = "RX_ALLERGY_MATCH";
const RX_STALE: &str = "RX_CONFIRMATION_STALE";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavePrescription {
    visit_id: i64,
    version: i64,
    items: Vec<RequestedLine>,
    confirmation_token: Option<String>,
    override_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestedLine {
    drug_code: String,
    dosage: String,
    quantity: i64,
}

#[derive(Serialize)]
struct SnapshotLine {
    drug_code: String,
    name: String,
    ingredient: String,
    strength: String,
    dosage: String,
    quantity: i64,
    catalog_revision: i64,
}

#[derive(Serialize)]
struct BlockingLine<'a> {
    line: usize,
    drug_code: &'a str,
    name: &'a str,
    ingredient: &'a str,
}

#[derive(Serialize)]
struct AllergySnapshot {
    id: Option<i64>,
    state: String,
    details: Option<String>,
}

#[derive(Serialize)]
struct Confirmation<'a> {
    actor: i64,
    visit: i64,
    visit_version: i64,
    prescription_version: i64,
    patient: i64,
    allergy: &'a AllergySnapshot,
    items: &'a [SnapshotLine],
    block_code: &'a str,
}

fn confirmation_mac(input: &Confirmation<'_>) -> Result<Hmac<Sha256>> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if KEY.get().is_none() {
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Unavailable)?;
        let _ = KEY.set(nonce);
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(KEY.get().ok_or(Error::Unavailable)?)
        .map_err(|_| Error::Unavailable)?;
    mac.update(b"minhduc-rx-confirmation-v1\0");
    mac.update(&serde_json::to_vec(input).map_err(|_| Error::Invalid)?);
    Ok(mac)
}

// Existing allergy history stores free text, not structured substance codes.
// Match full word sequences, including in lists or prose, rather than guessing
// semantic equivalents or treating short fragments of other names as a match.
fn words(value: &str) -> impl Iterator<Item = &str> {
    value
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
}

fn phrase_in(haystack: &[&str], canonical: &str) -> bool {
    let phrase: Vec<_> = words(canonical).collect();
    !phrase.is_empty()
        && haystack
            .windows(phrase.len())
            .any(|window| window == phrase)
}

fn field_error(line: usize, field: &'static str) -> Error {
    Error::RxLine {
        line,
        field,
        code: "RX_LINE_INVALID",
    }
}

impl Session<'_> {
    pub async fn read_prescription(&self, id: i64) -> Result<Value> {
        self.checked_visit(id, None, VisitAction::RxRead).await?;
        let row = self
            .tx
            .query_opt(
                "SELECT version,items FROM v2.prescriptions WHERE visit_id=$1",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        self.audit_prescription("rx.view", id, None).await?;
        Ok(
            json!({"visit_id":id,"version":row.get::<_,i64>("version"),"items":row.get::<_,Value>("items")}),
        )
    }

    pub async fn save_prescription(&self, request: SavePrescription) -> Result<Value> {
        let id = request.visit_id;
        let visit = self.checked_visit(id, None, VisitAction::RxSave).await?;
        let patient: i64 = visit.get("patient_id");
        let visit_version: i64 = visit.get("version");
        let version = self
            .tx
            .query_opt(
                "SELECT version FROM v2.prescriptions WHERE visit_id=$1",
                &[&id],
            )
            .await?
            .map_or(0, |r| r.get::<_, i64>(0));
        if request.version < 0 {
            return Err(Error::Field("version"));
        }
        if request.version != version {
            return Err(Error::Stale);
        }
        // Draft writes, completion, correction, transfer and cancel all take this
        // same visit lock. Checking the draft here cannot race with its removal.
        if self
            .tx
            .query_opt("SELECT 1 FROM v2.exam_drafts WHERE visit_id=$1", &[&id])
            .await?
            .is_none()
        {
            return Err(Error::RxExamRequired);
        }
        if request.items.is_empty() {
            return Err(Error::Field("items"));
        }

        // Allergy append takes a conflicting lock on this patient before writing.
        // Read latest only after obtaining the lock (new READ COMMITTED snapshot).
        self.tx
            .query_one(
                "SELECT id FROM v2.patients WHERE id=$1 FOR NO KEY UPDATE",
                &[&patient],
            )
            .await?;
        let allergy = self.tx.query_opt(
            "SELECT id,state,details FROM v2.allergy_history WHERE patient_id=$1 ORDER BY id DESC LIMIT 1", &[&patient]
        ).await?.map_or_else(|| AllergySnapshot { id: None, state: "unknown".into(), details: None },
            |row| AllergySnapshot { id: Some(row.get("id")), state: row.get("state"), details: row.get("details") });
        let detail_key = drug_key(allergy.details.as_deref().unwrap_or(""));
        let detail_words: Vec<_> = words(&detail_key).collect();
        // Do not treat an empty or purely invisible historical assessment as
        // usable evidence that no listed medicine matches.
        let unknown =
            allergy.state == "unknown" || (allergy.state == "present" && detail_words.is_empty());

        // Import obtains SHARE ROW EXCLUSIVE. The table is small and intended
        // for offline managed imports; SHARE allows parallel prescription saves
        // while providing one consistent catalog revision set for this transaction.
        self.tx
            .batch_execute("LOCK TABLE v2.drugs IN SHARE MODE")
            .await?;
        for (index, item) in request.items.iter().enumerate() {
            if item.drug_code.contains('\0') {
                return Err(field_error(index + 1, "drug_code"));
            }
        }
        let codes: Vec<_> = request
            .items
            .iter()
            .map(|item| item.drug_code.as_str())
            .collect();
        let entries = self.tx.query(
            "SELECT code,name,name_key,ingredient,ingredient_key,strength,revision FROM v2.drugs WHERE code=ANY($1)",
            &[&codes],
        ).await?;
        let by_code: std::collections::HashMap<_, _> = entries
            .iter()
            .map(|row| (row.get::<_, &str>("code"), row))
            .collect();
        let mut seen = HashSet::new();
        let mut lines = Vec::with_capacity(request.items.len());
        let mut blocked = Vec::new();
        for (index, item) in request.items.into_iter().enumerate() {
            let line = index + 1;
            let drug = by_code.get(item.drug_code.as_str()).ok_or(Error::RxLine {
                line,
                field: "drug_code",
                code: "RX_DRUG_NOT_FOUND",
            })?;
            let name: String = drug.get("name");
            let ingredient: String = drug.get("ingredient");
            let name_key: &str = drug.get("name_key");
            let ingredient_key: &str = drug.get("ingredient_key");
            if drug_key(&name) != name_key || drug_key(&ingredient) != ingredient_key {
                // Never interpret a stale derived catalog key as a non-match.
                return Err(Error::Unavailable);
            }
            if !seen.insert(name_key) {
                return Err(Error::RxLine {
                    line,
                    field: "drug_code",
                    code: "RX_DUPLICATE_DRUG",
                });
            }
            // 1 to 99 is the Dots contract for the synthetic workflow.
            if !(1..=99).contains(&item.quantity) {
                return Err(field_error(line, "quantity"));
            }
            if item.dosage.contains('\0')
                || item.dosage.chars().count() > 500
                || drug_key(&item.dosage).is_empty()
            {
                return Err(field_error(line, "dosage"));
            }
            if unknown
                || (allergy.state == "present"
                    && (phrase_in(&detail_words, name_key)
                        || phrase_in(&detail_words, ingredient_key)))
            {
                blocked.push(index);
            }
            lines.push(SnapshotLine {
                drug_code: item.drug_code,
                name,
                ingredient,
                strength: drug.get("strength"),
                dosage: item.dosage,
                quantity: item.quantity,
                catalog_revision: drug.get("revision"),
            });
        }
        let blocking_lines: Vec<_> = blocked
            .iter()
            .map(|&i| BlockingLine {
                line: i + 1,
                drug_code: &lines[i].drug_code,
                name: &lines[i].name,
                ingredient: &lines[i].ingredient,
            })
            .collect();

        let next = version.checked_add(1).ok_or(Error::Unavailable)?;
        let override_audit = if blocking_lines.is_empty() {
            if request.confirmation_token.is_some() {
                return Err(warning(RX_STALE, &allergy, &blocking_lines, &lines, None));
            }
            if request.override_reason.is_some() {
                return Err(Error::Field("override_reason"));
            }
            None
        } else {
            let outcome = if unknown { RX_UNKNOWN } else { RX_MATCH };
            let mac = confirmation_mac(&Confirmation {
                actor: self.user.id,
                visit: id,
                visit_version,
                prescription_version: version,
                patient,
                allergy: &allergy,
                items: &lines,
                block_code: outcome,
            })?;
            let token = hex::encode(mac.clone().finalize().into_bytes());
            let Some(provided) = request.confirmation_token else {
                return Err(warning(
                    outcome,
                    &allergy,
                    &blocking_lines,
                    &lines,
                    Some(token),
                ));
            };
            if provided.len() != 64
                || !hex::decode(&provided).is_ok_and(|bytes| mac.verify_slice(&bytes).is_ok())
            {
                return Err(warning(
                    RX_STALE,
                    &allergy,
                    &blocking_lines,
                    &lines,
                    Some(token),
                ));
            }
            let reason = request
                .override_reason
                .as_deref()
                .map(clean)
                .filter(|s| !drug_key(s).is_empty())
                .ok_or(Error::RxOverrideReason)?;
            if reason.contains('\0') || reason.chars().count() > 500 {
                return Err(Error::Field("override_reason"));
            }
            let confirmed_lines: Vec<_> = blocked.iter().map(|&i| &lines[i]).collect();
            Some(
                json!({"block_code":outcome,"blocking_lines":blocking_lines,"allergy":allergy,"reason":reason,
                        "prescription_version":next,"confirmed_lines":confirmed_lines}),
            )
        };
        let items = serde_json::to_value(lines).map_err(|_| Error::Invalid)?;
        let updated = if version == 0 {
            self.tx.execute(
                "INSERT INTO v2.prescriptions(visit_id,version,items) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",
                &[&id,&next,&items],
            ).await?
        } else {
            self.tx.execute(
                "UPDATE v2.prescriptions SET version=$2,items=$3 WHERE visit_id=$1 AND version=$4",
                &[&id,&next,&items,&version],
            ).await?
        };
        if updated != 1 {
            return Err(Error::Stale);
        }
        let action = if override_audit.is_some() {
            "rx.override"
        } else {
            "rx.save"
        };
        self.audit_prescription(action, id, override_audit).await?;
        Ok(json!({"visit_id":id,"version":next,"items":items}))
    }

    async fn audit_prescription(&self, action: &str, id: i64, detail: Option<Value>) -> Result<()> {
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,visit_id,prescription_id,rx_override)
             VALUES ($1,$2,$3,$3,$4)",
                &[&self.user.id, &action, &id, &detail],
            )
            .await?;
        Ok(())
    }
}

fn warning(
    outcome: &'static str,
    allergy: &AllergySnapshot,
    lines: &[BlockingLine<'_>],
    review_items: &[SnapshotLine],
    token: Option<String>,
) -> Error {
    Error::RxAllergy {
        outcome,
        warning: json!({"allergy_state":allergy.state,"allergy":allergy,"blocking_lines":lines,
                        "review_items":review_items,"confirmation_token":token}),
    }
}
