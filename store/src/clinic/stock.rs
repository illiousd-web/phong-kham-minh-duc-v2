//! K14: one drug, one serialization point and one transaction per command.
//! No counters to repair: a lot's latest immutable entry is its balance.
use super::*;
use domain::{
    billing::receipt_text,
    clinic::{clean, date},
    drugs::drug_key,
};
use std::sync::OnceLock;
use time::Date;

mod read;
pub use read::{Ledger, Lots, Requests, Search};
mod sales;
mod write;

const LOTS: &str = include_str!("stock/lots.sql");

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receive {
    drug_code: String,
    catalog_revision: i64,
    unit: String,
    lot_number: String,
    expires_on: String,
    received_on: String,
    pack_unit: String,
    pack_count: i64,
    units_per_pack: i64,
    document: String,
    source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    drug_code: String,
    quantity: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Issue {
    drug_code: String,
    quantity: i64,
    preview_token: String,
    document: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    kind: String,
    lot_id: i64,
    version: i64,
    document: String,
    reason: Option<String>,
    quantity: Option<i64>,
    original_id: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    request_id: i64,
}

#[derive(Serialize)]
pub enum Command {
    Receive(Receive),
    Issue(Issue),
    Request(Change),
    Approve(Approve),
}

impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        match self {
            Self::Receive(_) => ("stock.receive", Permission::StockWrite),
            Self::Issue(_) => ("stock.issue", Permission::StockWrite),
            Self::Request(_) => ("stock.request", Permission::StockWrite),
            Self::Approve(_) => ("stock.approve", Permission::StockApprove),
        }
    }
}

fn text(raw: &str, field: &'static str, limit: usize) -> Result<String> {
    let value = clean(raw);
    if !receipt_text(&value, limit) {
        return Err(Error::StockInvalid(field));
    }
    Ok(value)
}

fn day(raw: &str, field: &'static str) -> Result<Date> {
    date(raw).ok_or(Error::StockInvalid(field))
}

fn positive(n: i64, field: &'static str) -> Result<i64> {
    if n <= 0 {
        return Err(Error::StockInvalid(field));
    }
    Ok(n)
}

fn after(balance: i64, delta: i64) -> Result<i64> {
    match balance.checked_add(delta) {
        None => Err(Error::StockInvalid("quantity")),
        Some(n) if n < 0 => Err(Error::StockShortage),
        Some(n) => Ok(n),
    }
}

struct Lot {
    id: i64,
    number: String,
    expiry: Date,
    version: Option<i64>,
    balance: i64,
}

struct Stock {
    code: String,
    name: String,
    unit: Option<String>,
    revision: i64,
    today: Date,
    lots: Vec<Lot>,
}

struct Allocation<'a> {
    lot: &'a Lot,
    quantity: i64,
}

fn allocation_lines(plan: &[Allocation<'_>]) -> Vec<Value> {
    plan.iter()
        .map(|a| {
            json!({"lot_id":a.lot.id,"lot_number":a.lot.number,
                   "expires_on":a.lot.expiry.to_string(),"quantity":a.quantity})
        })
        .collect()
}

impl Stock {
    fn check_total(&self, delta: i64) -> Result<()> {
        let total = self
            .lots
            .iter()
            .try_fold(0, |sum, l| after(sum, l.balance))?;
        after(total, delta)?;
        Ok(())
    }

    fn current(&self, id: i64, version: i64) -> Result<&Lot> {
        let lot = self
            .lots
            .iter()
            .find(|l| l.id == id)
            .ok_or(Error::StockInvalid("lot_id"))?;
        if lot.version != Some(version) {
            return Err(Error::StockStale);
        }
        Ok(lot)
    }

    fn allocate(&self, quantity: i64) -> Result<Vec<Allocation<'_>>> {
        let mut left = positive(quantity, "quantity")?;
        let mut plan = Vec::new();
        // SQL supplies expiry, earliest receipt, lot ID in ascending order.
        for lot in &self.lots {
            if lot.expiry < self.today || lot.balance == 0 {
                continue;
            }
            let take = lot.balance.min(left);
            plan.push(Allocation {
                lot,
                quantity: take,
            });
            left -= take;
            if left == 0 {
                return Ok(plan);
            }
        }
        Err(Error::StockShortage)
    }

    fn confirmation(
        &self,
        actor: i64,
        quantity: i64,
        plan: &[Allocation<'_>],
    ) -> Result<Hmac<Sha256>> {
        // Same lifetime as K8: a restart invalidates all outstanding previews.
        static KEY: OnceLock<[u8; 32]> = OnceLock::new();
        if KEY.get().is_none() {
            let mut key = [0u8; 32];
            getrandom::fill(&mut key).map_err(|_| Error::Unavailable)?;
            let _ = KEY.set(key);
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(KEY.get().ok_or(Error::Unavailable)?)
            .map_err(|_| Error::Unavailable)?;
        mac.update(b"minhduc-stock-fefo-v1\0");
        let allocation: Vec<_> = plan
            .iter()
            .map(|a| (a.lot.id, a.lot.version, a.quantity))
            .collect();
        // The highest committed entry for this drug changes even when a
        // receipt or correction does not change the first lot in the plan.
        let latest = self.lots.iter().filter_map(|l| l.version).max();
        mac.update(
            &serde_json::to_vec(&(
                actor,
                &self.code,
                self.revision,
                self.today.to_string(),
                latest,
                quantity,
                allocation,
            ))
            .map_err(|_| Error::Invalid)?,
        );
        Ok(mac)
    }
}

impl Session<'_> {
    async fn lock_stock(&self, code: &str) -> Result<Stock> {
        let code = text(code, "drug_code", 64)?;
        // All writers (including those creating a new earlier lot) lock the
        // same K8 parent FIRST. Read again under READ COMMITTED after waiting.
        let drug = self
            .tx
            .query_opt(
                "SELECT name,revision FROM v2.drugs WHERE code=$1 FOR NO KEY UPDATE",
                &[&code],
            )
            .await?
            .ok_or(Error::StockInvalid("drug_code"))?;
        if self
            .tx
            .query_one(
                "SELECT EXISTS(SELECT FROM v2.controlled_policies WHERE drug_code=$1)",
                &[&code],
            )
            .await?
            .get(0)
        {
            self.guard_controlled().await?;
        }
        let today = self.stock_today().await?;
        let rows = self.tx.query(LOTS, &[&code]).await?;
        let unit = rows.first().map(|r| r.get("unit"));
        let lots = rows
            .into_iter()
            .map(|r| Lot {
                id: r.get("lot_id"),
                number: r.get("lot_number"),
                expiry: r.get("expires_on"),
                version: Some(r.get("version")),
                balance: r.get("balance"),
            })
            .collect();
        Ok(Stock {
            code,
            name: drug.get(0),
            unit,
            revision: drug.get(1),
            today,
            lots,
        })
    }

    async fn stock_today(&self) -> Result<Date> {
        Ok(self
            .tx
            .query_one(
                "SELECT (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date",
                &[],
            )
            .await?
            .get(0))
    }

    pub async fn preview(&self, p: Preview) -> Result<Value> {
        self.require(Permission::StockWrite)?;
        let stock = self.lock_stock(&p.drug_code).await?;
        self.check_controlled_issue(&stock.code, positive(p.quantity, "quantity")?)
            .await?;
        let plan = stock.allocate(p.quantity)?;
        let mac = stock.confirmation(self.user.id, p.quantity, &plan)?;
        let lines = allocation_lines(&plan);
        Ok(json!({"preview_token":hex::encode(mac.finalize().into_bytes()),"allocations":lines}))
    }
}
