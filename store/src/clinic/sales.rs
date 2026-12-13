//! K15: only sell from frozen prescriptions. Prices, lot allocations, amounts
//! paid and refunded are calculated by the server, never by the caller.
use super::*;
use domain::{Money, billing::receipt_text, clinic::clean};
use std::collections::BTreeMap;

mod quote;
mod returns;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    before: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PricePatch {
    version: i64,
    items: Vec<Price>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Price {
    drug_code: String,
    catalog_revision: i64,
    price: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Item {
    drug_code: String,
    quantity: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    visit_id: i64,
    items: Vec<Item>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pay {
    visit_id: i64,
    items: Vec<Item>,
    preview_token: String,
    amount: i64,
    method: String,
    transaction_code: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Discount {
    visit_id: i64,
    items: Vec<Item>,
    preview_token: String,
    amount: i64,
    reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Returned {
    drug_code: String,
    quantity: i64,
    returned: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    sale_id: i64,
    items: Vec<Returned>,
    reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    request_id: i64,
    reason: Option<String>,
    method: String,
    transaction_code: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reject {
    request_id: i64,
    reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dispose {
    refund_id: i64,
    reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cancel {
    sale_id: i64,
    reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Print {
    sale_id: i64,
    print_count: i64,
    status: String,
    refunded: i64,
}

#[derive(Serialize)]
pub enum Command {
    Prices(PricePatch),
    Discount(Discount),
    Pay(Pay),
    Request(Request),
    Approve(Approve),
    Reject(Reject),
    Cancel(Cancel),
    Print(Print),
    Dispose(Dispose),
}

impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        match self {
            Self::Prices(_) => ("sale.prices", Permission::BillManage),
            Self::Discount(_) => ("sale.discount", Permission::BillManage),
            Self::Pay(_) => ("sale.pay", Permission::Reception),
            Self::Request(_) => ("sale.request", Permission::Reception),
            Self::Approve(_) => ("sale.approve", Permission::BillManage),
            Self::Reject(_) => ("sale.reject", Permission::BillManage),
            Self::Cancel(_) => ("sale.cancel", Permission::BillManage),
            Self::Print(_) => ("sale.print", Permission::Reception),
            Self::Dispose(_) => ("sale.dispose", Permission::StockWrite),
        }
    }
}

fn payment(method: &str, code: Option<&str>, amount: i64) -> Result<()> {
    match (method, code) {
        ("cash", None) => Ok(()),
        ("transfer", Some(raw)) if amount > 0 => crate::transfer::validate(raw),
        _ => Err(Error::BillTransaction),
    }
}

fn reason(value: Option<String>) -> Result<String> {
    let text = clean(value.as_deref().unwrap_or_default());
    if !receipt_text(&text, 500) {
        return Err(Error::BillReason);
    }
    Ok(text)
}

fn invalid(drug: &str, code: &'static str) -> Error {
    let field = match code {
        "SALE_QUANTITY" => "quantity",
        "SALE_PRICE_INVALID" | "SALE_PRICE_MISSING" => "price",
        _ => "drug_code",
    };
    Error::SaleLine {
        drug_code: drug.to_owned(),
        field,
        code,
    }
}

fn number(value: &Value) -> Result<i64> {
    value.as_i64().ok_or(Error::BillCheck)
}

fn list(value: &Value) -> Result<&[Value]> {
    value.as_array().map(Vec::as_slice).ok_or(Error::BillCheck)
}

fn code(line: &Value) -> Result<&str> {
    line["drug_code"].as_str().ok_or(Error::BillCheck)
}

// Cumulative floors, not rounding per unit: the final portion receives the
// exact remainder. Product of two nonnegative i64 values fits in i128.
fn share(paid: i64, size: i64, offset: i64, count: i64) -> Result<i64> {
    let end = offset.checked_add(count).ok_or(Error::BillCheck)?;
    if size <= 0 || paid < 0 || offset < 0 || count <= 0 || end > size {
        return Err(Error::BillCheck);
    }
    let floor = |x: i64| i128::from(paid) * i128::from(x) / i128::from(size);
    i64::try_from(floor(end) - floor(offset)).map_err(|_| Error::BillCheck)
}

impl Session<'_> {
    async fn sale_page(&self, f: Filter, sql: &str, cursor: &str) -> Result<Value> {
        self.require(Permission::BillRead)?;
        let limit = page_size(f.limit)?;
        let rows = self
            .tx
            .query(sql, &[&f.before, &(limit + 1), &None::<i64>])
            .await?;
        Ok(page(
            rows.into_iter().map(|r| r.get(0)).collect(),
            limit,
            cursor,
        ))
    }

    pub(super) async fn change_sale(&self, command: Command) -> Result<Value> {
        // Like K8, state after a row-lock wait must come from a new snapshot.
        self.ensure_sale_isolation().await?;
        match command {
            Command::Prices(p) => self.set_drug_prices(p).await,
            Command::Pay(p) => self.pay_sale(p).await,
            Command::Discount(d) => self.discount_sale(d).await,
            Command::Request(r) => self.request_return(r).await,
            Command::Approve(a) => self.approve_return(a).await,
            Command::Reject(r) => self.reject_return(r).await,
            Command::Cancel(c) => self.cancel_sale(c).await,
            Command::Print(p) => self.print_sale(p).await,
            Command::Dispose(d) => self.ack_disposal(d.refund_id, &reason(d.reason)?).await,
        }
    }

    async fn ensure_sale_isolation(&self) -> Result<()> {
        if self
            .tx
            .query_one(
                "SELECT current_setting('transaction_isolation')='read committed'",
                &[],
            )
            .await?
            .get::<_, bool>(0)
        {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cumulative_integer_shares_exactly_conserve_receipt() {
        for (paid, size) in [(0, 7), (1, 4), (101, 13), (i64::MAX, 11)] {
            let shares = (0..size)
                .map(|n| share(paid, size, n, 1).unwrap())
                .sum::<i64>();
            assert_eq!(shares, paid);
            assert_eq!(
                share(paid, size, 0, 2).unwrap() + share(paid, size, 2, size - 2).unwrap(),
                paid
            );
        }
        assert!(share(42, 100, 90, 11).is_err());
        assert!(share(42, 100, i64::MAX, 1).is_err());
    }
}
