//! Clinical operations run inside the authenticated session transaction.
pub mod administrative;
pub mod appointments;
pub mod billing;
pub mod catalogs;
pub mod cls;
pub mod controlled_stock;
mod drugs;
pub mod exam;
pub mod group_exam;
pub(crate) mod group_exam_money;
pub mod imaging;
pub mod lab;
mod patients;
pub mod prescriptions;
pub mod printing;
pub mod sales;
pub mod settlement;
pub mod stock;
mod visits;

use crate::auth::{Error, Permission, Result, Session};
use domain::clinic::Allergy;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Patient {
    full_name: String,
    birth_date: Option<String>,
    phone: Option<String>,
    // Confirmation authorizes the write, not part of its idempotent business payload.
    #[serde(skip_serializing)]
    confirm_duplicates: Option<String>,
}

// Missing PATCH fields are preserved. An explicit null clears an optional field.
fn supplied<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatientChanges {
    #[serde(default, deserialize_with = "supplied")]
    full_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "supplied")]
    birth_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "supplied")]
    phone: Option<Option<String>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Assessment {
    patient_id: i64,
    version: i64,
    state: Allergy,
    details: Option<String>,
}

#[derive(Serialize)]
pub enum Creation {
    Group(group_exam::Command),
    Appointment(appointments::Command),
    Settlement(settlement::Command),
    Cls(cls::Command),
    Lab(lab::Command),
    Imaging(imaging::Command),
    Sale(sales::Command),
    Stock(stock::Command),
    ControlledPolicy(controlled_stock::Policy),
    Prices(billing::PriceBook),
    Bill(billing::Command),
    Finish(exam::Finish),
    Correct(exam::Correction),
    Patient(Patient),
    Assessment(Assessment),
    Visit(i64),
    Enqueue { visit_id: i64, version: i64 },
}

fn page_size(limit: Option<i64>) -> Result<i64> {
    let n = limit.unwrap_or(25);
    if !(1..=100).contains(&n) {
        return Err(Error::Invalid);
    }
    Ok(n)
}

fn page(mut items: Vec<Value>, limit: i64, cursor: &str) -> Value {
    let next = if items.len() > limit as usize {
        items.pop();
        items[limit as usize - 1][cursor].clone()
    } else {
        Value::Null
    };
    json!({"items":items, "next":next})
}

// Append-only price tables are INSERT/SELECT only under KN2. Use the same
// transaction fence for publishing and for snapshots, rather than grant UPDATE
// just to take a SHARE-level relation lock on immutable rows.
const SERVICE_PRICE_FENCE: i32 = 301;
const DRUG_PRICE_FENCE: i32 = 302;

impl Session<'_> {
    async fn price_fence(&self, book: i32, publishing: bool) -> Result<()> {
        let query = if publishing {
            "SELECT pg_advisory_xact_lock(20261212,$1)"
        } else {
            "SELECT pg_advisory_xact_lock_shared(20261212,$1)"
        };
        self.tx.query_one(query, &[&book]).await?;
        Ok(())
    }

    // K16 lock order: actor, shared ledger fence, then visit, lot, receipt
    // or transfer locks. Peer tills may proceed in parallel. Do not take
    // the shared lock and upgrade it for a close (two simultaneous closes
    // would deadlock); settlement operations start with the exclusive gate.
    async fn enter_ledger(&self) -> Result<()> {
        self.tx
            .query_one("SELECT pg_advisory_xact_lock_shared(20261212,16)", &[])
            .await?;
        Ok(())
    }

    pub(crate) fn require(&self, permission: Permission) -> Result<()> {
        permission
            .allows(&self.user.roles)
            .then_some(())
            .ok_or(Error::Forbidden)
    }

    async fn log_clinic(
        &self,
        action: &str,
        patient: Option<i64>,
        visit: Option<i64>,
    ) -> Result<()> {
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,patient_id,visit_id) VALUES ($1,$2,$3,$4)",
            &[&self.user.id,&action,&patient,&visit]).await?;
        Ok(())
    }

    pub async fn create_record(&self, key: &str, command: Creation) -> Result<Value> {
        let (op, permission) = match &command {
            Creation::Group(c) => c.policy(),
            Creation::Appointment(c) => c.policy(),
            Creation::Settlement(c) => c.policy(),
            Creation::Cls(c) => c.policy(),
            Creation::Lab(c) => c.policy(),
            Creation::Imaging(c) => c.policy(),
            Creation::Sale(c) => c.policy(),
            Creation::Stock(c) => c.policy(),
            Creation::ControlledPolicy(_) => ("controlled.policy", Permission::StockApprove),
            Creation::Prices(_) => ("billing.prices", Permission::BillManage),
            Creation::Bill(c) => c.action.policy(),
            Creation::Finish(_) => ("exam.finish", Permission::Examine),
            Creation::Correct(_) => ("exam.correct", Permission::Examine),
            Creation::Patient(_) => ("patients", Permission::Reception),
            Creation::Assessment(_) => ("patients/allergies", Permission::Clinical),
            Creation::Visit(_) => ("visits", Permission::Reception),
            Creation::Enqueue { .. } => ("queue", Permission::Reception),
        };
        self.require(permission)?;
        if !(32..=64).contains(&key.len()) || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Error::KeyRequired);
        }
        // K15 returns, cancellations and disposal acknowledgments don't
        // move stock, so they bypass lock_stock. Guard all five operations
        // even on ordinary/mixed sales, before replay and at Session::commit.
        if matches!(
            command,
            Creation::Sale(
                sales::Command::Request(_)
                    | sales::Command::Approve(_)
                    | sales::Command::Reject(_)
                    | sales::Command::Cancel(_)
                    | sales::Command::Dispose(_)
            )
        ) {
            self.guard_controlled().await?;
        }
        let key_hash = Sha256::digest(key.as_bytes());
        // Stable field order from the typed command. No raw body, key or
        // clinical data in the receipt. The random client key is never stored.
        let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).map_err(|_| Error::Invalid)?;
        mac.update(&serde_json::to_vec(&command).map_err(|_| Error::Invalid)?);

        // Session::begin holds FOR NO KEY UPDATE on this actor until commit, including
        // across distinct logins. The PK is a second guard against duplicates.
        if let Some(row) = self
            .tx
            .query_opt(
                "SELECT payload_mac,receipt FROM v2.request_receipts
             WHERE actor_id=$1 AND operation=$2 AND key_hash=$3",
                &[&self.user.id, &op, &&key_hash[..]],
            )
            .await?
        {
            mac.verify_slice(row.get(0))
                .map_err(|_| Error::KeyConflict)?;
            // Never release another unmarked original, even on an exact replay.
            if matches!(op, "billing.print" | "sale.print") {
                return Err(Error::BillPrintReplay);
            }
            let saved: Value = row.get(1);
            if matches!(command, Creation::Appointment(_)) {
                let id = saved["id"].as_i64().ok_or(Error::Unavailable)?;
                let version = saved["version"].as_i64().ok_or(Error::Unavailable)?;
                return self.replay_appointment(id, version).await;
            }
            return Ok(saved);
        }
        if matches!(
            command,
            Creation::Sale(_)
                | Creation::Stock(_)
                | Creation::Bill(_)
                | Creation::Finish(_)
                | Creation::Cls(_)
        ) {
            self.enter_ledger().await?;
        }
        let receipt = match command {
            Creation::Group(c) => self.ksk_change(c).await?,
            Creation::Appointment(c) => self.change_appointment(c).await?,
            Creation::Settlement(c) => self.change_settlement(c).await?,
            Creation::Cls(c) => self.change_cls(c).await?,
            Creation::Lab(c) => self.change_lab(c).await?,
            Creation::Imaging(c) => self.change_imaging(c).await?,
            Creation::Sale(c) => self.change_sale(c).await?,
            Creation::Stock(c) => self.change_stock(c).await?,
            Creation::ControlledPolicy(p) => self.change_controlled_policy(p).await?,
            Creation::Prices(p) => self.publish_prices(p).await?,
            Creation::Bill(c) => self.change_bill(c).await?,
            Creation::Finish(f) => self.finish(f).await?,
            Creation::Correct(c) => self.correct(c).await?,
            Creation::Patient(p) => self.new_patient(p, &key_hash).await?,
            Creation::Assessment(a) => self.assess(a).await?,
            Creation::Visit(id) => self.register(id).await?,
            Creation::Enqueue { visit_id, version } => self.enqueue(visit_id, version).await?,
        };
        let digest = mac.finalize().into_bytes();
        // Do not duplicate the printed patient snapshot or transfer reference
        // into the idempotency table. Print replays are rejected above.
        let saved = if permission == Permission::ManageAppointments {
            json!({"id":receipt["id"],"version":receipt["version"]})
        } else if op == "sale.print" {
            json!({"sale_id":receipt["sale_id"],"print_count":receipt["print_count"]})
        } else if op == "billing.print" {
            json!({"visit_id":receipt["visit_id"],"print_count":receipt["print_count"]})
        } else {
            receipt.clone()
        };
        self.tx
            .execute(
                "INSERT INTO v2.request_receipts(actor_id,operation,key_hash,payload_mac,receipt)
             VALUES ($1,$2,$3,$4,$5)",
                &[&self.user.id, &op, &&key_hash[..], &&digest[..], &saved],
            )
            .await?;
        Ok(receipt)
    }
}
