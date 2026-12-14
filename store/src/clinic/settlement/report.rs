//! Q1/Q6: a per-day projection, shared by preview, handover and close.
//! The caller enforces the day/role policy and serves frozen days from their
//! saved snapshots. Nothing here reads the client's clock or mutable prices.
use crate::auth::{Error, Result};
use domain::Money;
use serde::Serialize;
use serde_json::Value;
use time::Date;
use tokio_postgres::Transaction;

const REPORT: &str = include_str!("report.sql");
// Migration 015 and K10 store a JSON-escaped jsonb string, not compact JSON.
const SNAPSHOT_BYTES: i64 = 8_300_000;

async fn check_size(tx: &Transaction<'_>, ledger: &Value) -> Result<()> {
    let fits: bool = tx
        .query_one(
            "SELECT octet_length(to_json($1::jsonb::text)::text)::bigint <= $2",
            &[ledger, &SNAPSHOT_BYTES],
        )
        .await?
        .try_get(0)?;
    fits.then_some(()).ok_or(Error::SettlementLimit)
}

#[derive(Default, Serialize)]
struct Day {
    day: String,
    service_revenue: i64,
    drug_revenue: i64,
    discount: i64,
    discount_decision_count: i64,
    cancel: i64,
    refund: i64,
    no_charge: i64,
    no_charge_count: i64,
    pending: i64,
    pending_count: i64,
    pending_unpriced_count: i64,
    correction: i64,
    cash: i64,
    transfer: i64,
    rows: Vec<Value>,
    transfers: Vec<Value>,
    lots: Vec<Value>,
}

fn add(target: &mut i64, amount: i64) -> Result<()> {
    *target = Money::from_dong(*target)
        .checked_add(Money::from_dong(amount))
        .map_err(|_| Error::SettlementCheck)?
        .dong();
    Ok(())
}

impl Day {
    fn post(&mut self, row: &Value) -> Result<()> {
        let kind = row["kind"].as_str().ok_or(Error::SettlementCheck)?;
        if kind == "pending" {
            self.pending_count += 1;
            // No service selected yet: count the visit, do not quote a
            // made-up zero price or a price from today's live catalogue.
            if row["record_id"].is_null() && row["amount"].is_null() {
                self.pending_unpriced_count += 1;
                return Ok(());
            }
        }
        let amount = row["amount"]
            .as_i64()
            .filter(|n| *n >= 0 || kind == "correction")
            .ok_or(Error::SettlementCheck)?;
        let delta = match kind {
            "pending" => return add(&mut self.pending, amount),
            "no_charge" => {
                self.no_charge_count += 1;
                return add(&mut self.no_charge, amount);
            }
            "discount" => {
                self.discount_decision_count += 1;
                return Ok(());
            }
            "payment" => {
                // Payment is already net. Include only the discount actually
                // consumed, not every approval for a superseded K15 cart.
                let discount = row["applied_discount"]
                    .as_i64()
                    .filter(|n| *n >= 0)
                    .ok_or(Error::SettlementCheck)?;
                add(&mut self.discount, discount)?;
                amount
            }
            "cancel" => {
                add(&mut self.cancel, amount)?;
                // A CLS cancellation voids an unpaid order, never a receipt.
                if row["source"] == "cls" {
                    return Ok(());
                }
                -amount
            }
            "refund" => {
                add(&mut self.refund, amount)?;
                -amount
            }
            "correction" => {
                add(&mut self.correction, amount)?;
                amount
            }
            _ => return Err(Error::SettlementCheck),
        };
        match row["source"].as_str() {
            Some("service" | "cls" | "ksk") => add(&mut self.service_revenue, delta)?,
            Some("drug") => add(&mut self.drug_revenue, delta)?,
            _ => return Err(Error::SettlementCheck),
        }
        // Voiding a document is not a payout. Likewise an accounting
        // correction does not move physical cash or create a bank transfer.
        if matches!(kind, "payment" | "refund") {
            match row["method"].as_str() {
                Some("cash") => add(&mut self.cash, delta)?,
                Some("transfer") => add(&mut self.transfer, delta)?,
                _ => return Err(Error::SettlementCheck),
            }
        }
        Ok(())
    }
}

pub(super) async fn report(tx: &Transaction<'_>, day: Date) -> Result<Value> {
    let mut result = Day {
        day: day.to_string(),
        ..Day::default()
    };
    let mut bank = 0;
    // Bound the in-memory projection while fetching. Compact row sizes
    // are a lower bound; check the exact escaped snapshot again below.
    let portal = tx.bind(REPORT, &[&day]).await?;
    let mut remaining = SNAPSHOT_BYTES as usize;
    loop {
        let batch = tx.query_portal(&portal, 256).await?;
        let last = batch.len() < 256;
        for row in batch {
            if !row.try_get::<_, bool>(2)? {
                return Err(Error::SettlementCheck);
            }
            let data: Value = row.try_get(1)?;
            remaining = remaining
                .checked_sub(
                    serde_json::to_vec(&data)
                        .map_err(|_| Error::SettlementCheck)?
                        .len(),
                )
                .ok_or(Error::SettlementLimit)?;
            match row.try_get::<_, &str>(0)? {
                "rows" => {
                    result.post(&data)?;
                    result.rows.push(data);
                }
                "transfers" => {
                    let code = data["transaction_code"]
                        .as_str()
                        .ok_or(Error::SettlementCheck)?;
                    if data["code_key"] != crate::transfer::key(code) {
                        return Err(Error::SettlementCheck);
                    }
                    add(
                        &mut bank,
                        data["amount"].as_i64().ok_or(Error::SettlementCheck)?,
                    )?;
                    result.transfers.push(data);
                }
                "lots" => result.lots.push(data),
                _ => return Err(Error::SettlementCheck),
            }
        }
        if last {
            break;
        }
    }
    if bank != result.transfer
        || result
            .service_revenue
            .checked_add(result.drug_revenue)
            .is_none()
    {
        return Err(Error::SettlementCheck);
    }
    let ledger = serde_json::to_value(result).map_err(|_| Error::SettlementCheck)?;
    check_size(tx, &ledger).await?;
    Ok(ledger)
}

// Run inside the existing migration fixture: tests must not race a second
// schema reset on CI's shared v2_store_test database.
#[cfg(test)]
pub(crate) async fn projection_test(client: &mut tokio_postgres::Client) {
    use time::Month;
    let tx = client.transaction().await.unwrap();
    // Exactly the escaped K10 byte limit is accepted; one byte above it
    // is rejected. Check before inserting any handover or closure.
    let empty = serde_json::json!({"fake":""});
    let overhead: i32 = tx
        .query_one(
            "SELECT octet_length(to_json($1::jsonb::text)::text)",
            &[&empty],
        )
        .await
        .unwrap()
        .get(0);
    let n = SNAPSHOT_BYTES as usize - overhead as usize;
    let fake = |bytes: usize| serde_json::json!({"fake":"x".repeat(bytes)});
    check_size(&tx, &fake(n)).await.unwrap();
    assert_eq!(
        check_size(&tx, &fake(n + 1)).await,
        Err(Error::SettlementLimit)
    );
    tx.batch_execute(include_str!("report_fixture.sql"))
        .await
        .unwrap();
    let date = |d| Date::from_calendar_date(2001, Month::January, d).unwrap();
    let first = report(&tx, date(1)).await.unwrap();
    assert_eq!(first["service_revenue"], 100);
    assert_eq!(first["refund"], 0);
    assert_eq!(first["discount_decision_count"], 2);
    assert_eq!(first["discount"], 0);
    assert_eq!(first["pending"], 260);
    assert_eq!(first["pending_count"], 3);
    assert_eq!(first["pending_unpriced_count"], 1);
    let second = report(&tx, date(2)).await.unwrap();
    assert_eq!(second["service_revenue"], -30);
    assert_eq!(second["drug_revenue"], 90);
    assert_eq!(second["transfer"], 150);
    assert_eq!(second["lots"].as_array().unwrap().len(), 2);
    assert_eq!(second["lots"][0]["kind"], "sale");
    assert_eq!(second["lots"][0]["quantity"], 5);
    assert_eq!(second["lots"][1]["quantity"], 5);
    assert_eq!(second["cancel"], 90);
    assert_eq!(second["refund"], 30);
    assert_eq!(second["no_charge"], 80);
    assert_eq!(second["no_charge_count"], 1);
    assert_eq!(second["pending"], 180);
    assert_eq!(second["pending_count"], 1);
    assert_eq!(second["discount_decision_count"], 1);
    assert_eq!(second["discount"], 10);
    assert_eq!(second["transfers"].as_array().unwrap().len(), 3);
    assert_eq!(second["transfers"][0]["cancelled"], true);
    assert_eq!(second["transfers"][2]["amount"], -30);
    assert_eq!(second["transfers"][2]["matched"], false);
    assert_eq!(second["transfers"][2]["actor_id"], 16000);
    assert!(
        second["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "refund" && r["original_day"] == "2001-01-01")
    );
    tx.batch_execute("SET LOCAL TIME ZONE 'Asia/Tokyo'")
        .await
        .unwrap();
    assert_eq!(report(&tx, date(2)).await.unwrap(), second);
    let third = report(&tx, date(3)).await.unwrap();
    assert_eq!(third["service_revenue"], 180);
    assert_eq!(third["cash"], 180);
    assert_eq!(third["drug_revenue"], -54);
    assert_eq!(third["refund"], 54);
    assert_eq!(third["transfer"], -54);
    assert_eq!(third["transfers"][0]["source"], "drug_refund");
    assert_eq!(third["transfers"][0]["record_id"], 16001);
    assert_eq!(third["transfers"][0]["receipt_id"], 16002);
    assert_eq!(third["lots"].as_array().unwrap().len(), 2);
    assert_eq!(third["lots"][0]["kind"], "return");
    assert_eq!(third["discount"], 20);
    assert_eq!(third["pending_count"], 0);
    let fourth = report(&tx, date(4)).await.unwrap();
    assert_eq!(fourth["drug_revenue"], 0);
    assert_eq!(fourth["lots"].as_array().unwrap().len(), 2);
    assert_eq!(fourth["lots"][0]["kind"], "disposal");
    // A rejection and an undecided cancellation do not waive anything.
    assert_eq!(fourth["service_revenue"], 0);
    assert_eq!(fourth["cash"], 0);
    assert_eq!(fourth["discount_decision_count"], 1);
    assert_eq!(fourth["discount"], 0);
    assert_eq!(fourth["pending_count"], 3);
    assert_eq!(fourth["pending"], 210);
    assert_eq!(fourth["no_charge_count"], 0);
    let fifth = report(&tx, date(5)).await.unwrap();
    assert_eq!(fifth["cancel"], 60);
    assert_eq!(fifth["service_revenue"], 70);
    assert_eq!(fifth["discount"], 30);
    assert_eq!(fifth["discount_decision_count"], 0);
    assert_eq!(fifth["cash"], 0);
    assert_eq!(fifth["transfer"], 70);
    assert_eq!(fifth["transfers"][0]["source"], "cls_payment");
    assert_eq!(fifth["transfers"][0]["record_id"], 18102);
    assert_eq!(fifth["transfers"][0]["receipt_id"], 18001);
    assert_eq!(fifth["transfers"][0]["matched"], true);
    assert_eq!(fifth["pending"], 80);
    assert_eq!(fifth["refund"], 0);
    let sixth = report(&tx, date(6)).await.unwrap();
    assert_eq!(sixth["service_revenue"], -30);
    assert_eq!(sixth["transfer"], -30);
    assert_eq!(sixth["refund"], 30);
    assert_eq!(sixth["transfers"][0]["source"], "cls_refund");
    assert_eq!(sixth["transfers"][0]["record_id"], 18205);
    assert_eq!(sixth["transfers"][0]["receipt_id"], 18001);
    assert_eq!(sixth["transfers"][0]["matched"], true);
    assert_eq!(sixth["transfers"][0]["amount"], -30);
    assert_eq!(sixth["no_charge"], 80);
    assert_eq!(sixth["no_charge_count"], 1);
    assert_eq!(sixth["pending_count"], 0);
    assert_eq!(sixth["pending"], 0);
    assert_eq!(report(&tx, date(7)).await.unwrap()["cash"], 45);
    let eighth = report(&tx, date(8)).await.unwrap();
    assert_eq!(eighth["cash"], -45);
    assert_eq!(eighth["transfer"], 0);
    assert_eq!(eighth["service_revenue"], -45);
    assert_eq!(eighth["pending_count"], 0);
    // A corrupt K13 detail sum cannot silently become a zero or allow close.
    tx.batch_execute("INSERT INTO v2.bill_items VALUES (16003,2,'EXTRA','Giả',1)")
        .await
        .unwrap();
    assert_eq!(report(&tx, date(1)).await, Err(Error::SettlementCheck));
    tx.rollback().await.unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn net_revenue_is_not_cash_and_bank_or_approval_totals() {
        let mut day = Day::default();
        for row in [
            json!({"source":"service","kind":"payment","amount":30,"method":"cash","applied_discount":4}),
            json!({"source":"drug","kind":"discount","amount":60}),
            json!({"source":"drug","kind":"payment","amount":100,"method":"transfer","applied_discount":10}),
            json!({"source":"drug","kind":"refund","amount":27,"method":"cash"}),
            json!({"source":"service","kind":"cancel","amount":30}),
            json!({"source":"drug","kind":"correction","amount":-8}),
        ] {
            day.post(&row).unwrap();
        }
        assert_eq!((day.service_revenue, day.drug_revenue), (0, 65));
        assert_eq!(
            (day.discount, day.cancel, day.refund, day.correction),
            (14, 30, 27, -8)
        );
        assert_eq!((day.cash, day.transfer), (3, 100));
    }

    #[test]
    fn amounts_must_be_whole_dong_with_checked_addition() {
        let mut day = Day::default();
        let mut row = json!({"source":"drug","kind":"payment","amount":i64::MAX,
                             "method":"cash","applied_discount":0});
        day.post(&row).unwrap();
        for value in [json!(1), json!(-1), json!("1.5"), Value::Null] {
            row["amount"] = value;
            assert_eq!(day.post(&row), Err(Error::SettlementCheck));
        }
    }
}
