use super::{visits::VisitAction, *};
use domain::clinic::clean;
use domain::drugs::drug_key;
use std::{collections::HashSet, sync::OnceLock};

const RX_UNKNOWN: &str = "RX_ALLERGY_UNKNOWN";
const RX_MATCH: &str = "RX_ALLERGY_MATCH";
const RX_REVIEW: &str = "RX_ALLERGY_REVIEW_REQUIRED";
const RX_STALE: &str = "RX_CONFIRMATION_STALE";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavePrescription {
    visit_id: i64,
    version: i64,
    items: Vec<RequestedLine>,
    confirmation_token: Option<String>,
    review_confirmation_token: Option<String>,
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
    ingredients: Vec<String>,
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
    matched_name: bool,
    matched_ingredients: Vec<&'a str>,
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
    mac.update(b"minhduc-rx-confirmation-v2\0");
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

enum Audit {
    View,
    Save,
    Override(Value),
    Review(Value),
}

impl Session<'_> {
    pub async fn read_prescription(&self, id: i64) -> Result<Value> {
        self.checked_visit(id, None, VisitAction::RxRead).await?;
        self.read_prescription_for_locked_visit(id).await
    }

    // Internal callers must already hold and authorize the visit.
    pub(super) async fn read_prescription_for_locked_visit(&self, id: i64) -> Result<Value> {
        let row = self
            .tx
            .query_opt(
                "SELECT version,items FROM v2.prescriptions WHERE visit_id=$1",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        let mut items: Value = row.get("items");
        // Preserve immutable historical data at rest; adapt the v7 result shape.
        if let Some(lines) = items.as_array_mut() {
            for line in lines {
                if let Some(line) = line.as_object_mut()
                    && let Some(ingredient) = line.remove("ingredient")
                {
                    line.entry("ingredients")
                        .or_insert_with(|| json!([ingredient]));
                }
            }
        }
        self.audit_prescription(id, Audit::View).await?;
        Ok(json!({"visit_id":id,"version":row.get::<_,i64>("version"),"items":items}))
    }

    pub async fn save_prescription(&self, request: SavePrescription) -> Result<Value> {
        let id = request.visit_id;
        let visit = self.checked_visit(id, None, VisitAction::RxSave).await?;
        // API opts in only for this route. Fail closed for any future caller
        // using a fixed transaction snapshot across the lock boundaries.
        if !self
            .tx
            .query_one(
                "SELECT current_setting('transaction_isolation') = 'read committed'",
                &[],
            )
            .await?
            .get::<_, bool>(0)
        {
            return Err(Error::Unavailable);
        }
        if request.confirmation_token.is_some() && request.review_confirmation_token.is_some() {
            return Err(Error::Field("review_confirmation_token"));
        }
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

        // Lock in import order. SHARE conflicts with catalog writes and keeps
        // parent rows and every component consistent through the save.
        self.tx
            .batch_execute("LOCK TABLE v2.drugs, v2.drug_ingredients IN SHARE MODE")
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
            "SELECT d.code,d.name,d.name_key,d.strength,d.revision,d.ingredients_verified,d.ingredient_count,
                ARRAY(SELECT i.name FROM v2.drug_ingredients i WHERE i.drug_code=d.code ORDER BY i.position) AS ingredients,
                ARRAY(SELECT i.name_key FROM v2.drug_ingredients i WHERE i.drug_code=d.code ORDER BY i.position) AS ingredient_keys,
                ARRAY(SELECT i.position FROM v2.drug_ingredients i WHERE i.drug_code=d.code ORDER BY i.position) AS positions
             FROM v2.drugs d WHERE d.code=ANY($1)",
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
            let name_key: &str = drug.get("name_key");
            if drug_key(&name) != name_key {
                return Err(Error::Unavailable);
            }
            let ingredients: Vec<String> = drug.get("ingredients");
            let keys: Vec<String> = drug.get("ingredient_keys");
            let expected: i32 = drug.get("ingredient_count");
            let positions: Vec<i32> = drug.get("positions");
            if !drug.get::<_, bool>("ingredients_verified")
                || ingredients.is_empty()
                || usize::try_from(expected).ok() != Some(ingredients.len())
                || !positions.into_iter().eq(1..=expected)
                || ingredients.len() != keys.len()
                || ingredients.iter().zip(&keys).any(|(name, key)| {
                    !super::drugs::valid_ingredient_key(key) || drug_key(name) != *key
                })
            {
                return Err(Error::RxLine {
                    line,
                    field: "drug_code",
                    code: "RX_INGREDIENTS_MISSING",
                });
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
            let matched_name =
                !unknown && allergy.state == "present" && phrase_in(&detail_words, name_key);
            let matched: Vec<_> = if !unknown && allergy.state == "present" {
                keys.iter()
                    .enumerate()
                    .filter_map(|(i, key)| phrase_in(&detail_words, key).then_some(i))
                    .collect()
            } else {
                vec![]
            };
            if unknown || matched_name || !matched.is_empty() {
                blocked.push((index, matched_name, matched));
            }
            lines.push(SnapshotLine {
                drug_code: item.drug_code,
                name,
                ingredients,
                strength: drug.get("strength"),
                dosage: item.dosage,
                quantity: item.quantity,
                catalog_revision: drug.get("revision"),
            });
        }
        let blocking_lines: Vec<_> = blocked
            .iter()
            .map(|(i, matched_name, matched)| {
                let row = &lines[*i];
                BlockingLine {
                    line: i + 1,
                    drug_code: &row.drug_code,
                    name: &row.name,
                    matched_name: *matched_name,
                    matched_ingredients: matched
                        .iter()
                        .map(|&j| row.ingredients[j].as_str())
                        .collect(),
                }
            })
            .collect();
        let gate = if unknown {
            Some(RX_UNKNOWN)
        } else if !blocked.is_empty() {
            Some(RX_MATCH)
        } else if allergy.state == "present" {
            Some(RX_REVIEW)
        } else {
            None
        };
        let provided_any =
            request.confirmation_token.is_some() || request.review_confirmation_token.is_some();
        let next = version.checked_add(1).ok_or(Error::Unavailable)?;
        let audit = if let Some(outcome) = gate {
            let manual = outcome == RX_REVIEW;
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
            let new_token = || hex::encode(mac.clone().finalize().into_bytes());
            let provided = if manual {
                request.review_confirmation_token.as_deref()
            } else {
                request.confirmation_token.as_deref()
            };
            if !provided.is_some_and(|token| {
                token.len() == 64
                    && hex::decode(token)
                        .is_ok_and(|bytes| mac.clone().verify_slice(&bytes).is_ok())
            }) {
                return Err(warning(
                    if provided_any { RX_STALE } else { outcome },
                    &allergy,
                    &blocking_lines,
                    &lines,
                    Some(new_token()),
                    manual,
                ));
            }
            if manual {
                if request.override_reason.is_some() {
                    return Err(Error::Field("override_reason"));
                }
                Audit::Review(json!({
                    "result":"NO_AUTOMATIC_MATCH","allergy":allergy,
                    "prescription_version":next,"review_items":lines,
                }))
            } else {
                let reason = request
                    .override_reason
                    .as_deref()
                    .map(clean)
                    .filter(|s| !drug_key(s).is_empty())
                    .ok_or(Error::RxOverrideReason)?;
                if reason.contains('\0') || reason.chars().count() > 500 {
                    return Err(Error::Field("override_reason"));
                }
                let confirmed_lines: Vec<_> = blocked.iter().map(|(i, _, _)| &lines[*i]).collect();
                Audit::Override(
                    json!({"block_code":outcome,"blocking_lines":blocking_lines,"allergy":allergy,
                     "reason":reason,"prescription_version":next,"confirmed_lines":confirmed_lines}),
                )
            }
        } else {
            if provided_any {
                return Err(warning(
                    RX_STALE,
                    &allergy,
                    &blocking_lines,
                    &lines,
                    None,
                    false,
                ));
            }
            if request.override_reason.is_some() {
                return Err(Error::Field("override_reason"));
            }
            Audit::Save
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
        self.audit_prescription(id, audit).await?;
        Ok(json!({"visit_id":id,"version":next,"items":items}))
    }

    async fn audit_prescription(&self, id: i64, detail: Audit) -> Result<()> {
        let (action, override_detail, review) = match detail {
            Audit::View => ("rx.view", None, None),
            Audit::Save => ("rx.save", None, None),
            Audit::Override(detail) => ("rx.override", Some(detail), None),
            Audit::Review(detail) => ("rx.review", None, Some(detail)),
        };
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,visit_id,prescription_id,rx_override,rx_review)
             VALUES ($1,$2,$3,$3,$4,$5)",
            &[&self.user.id,&action,&id,&override_detail,&review],
        ).await?;
        Ok(())
    }
}

fn warning(
    outcome: &'static str,
    allergy: &AllergySnapshot,
    lines: &[BlockingLine<'_>],
    review_items: &[SnapshotLine],
    token: Option<String>,
    manual: bool,
) -> Error {
    Error::RxAllergy {
        outcome,
        warning: json!({"allergy_state":allergy.state,"allergy":allergy,"blocking_lines":lines,
                        "review_items":review_items,
                        "confirmation_token":if manual {None} else {token.as_deref()},
                        "review_confirmation_token":if manual {token.as_deref()} else {None}}),
    }
}
