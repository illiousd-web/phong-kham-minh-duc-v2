//! Service billing is a projection over append-only receipts and adjustments.
//! Session authentication, permission checks, the visit lock, the financial
//! event, its audit and the idempotency receipt share one PostgreSQL tx.
use super::{visits::VisitAction, *};
use domain::{
    Money,
    billing::{Balance, balance, receipt_text, total},
    clinic::clean,
};
use std::collections::HashSet;
use tokio_postgres::Row;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    code: String,
    name: String,
    price: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PriceBook {
    version: i64,
    items: Vec<Service>,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq, Debug)]
pub enum Action {
    Select,
    Pay,
    Discount,
    Cancel,
    Refund,
    NoCharge,
    Print,
}

impl Action {
    pub(super) fn policy(self) -> (&'static str, Permission) {
        match self {
            Self::Select => ("billing.select", Permission::Reception),
            Self::Pay => ("billing.pay", Permission::Reception),
            Self::Print => ("billing.print", Permission::Reception),
            Self::Discount => ("billing.discount", Permission::BillManage),
            Self::Cancel => ("billing.cancel", Permission::BillManage),
            Self::Refund => ("billing.refund", Permission::BillManage),
            Self::NoCharge => ("billing.no_charge", Permission::BillManage),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    visit_id: i64,
    visit_version: i64,
    version: i64,
    price_version: Option<i64>,
    codes: Option<Vec<String>>,
    amount: Option<i64>,
    method: Option<String>,
    transaction_code: Option<String>,
    reason: Option<String>,
}

// Endpoint determines the action; never deserialize authority from the client.
#[derive(Serialize)]
pub struct Command {
    pub action: Action,
    pub request: Request,
}

impl Request {
    fn validate_shape(&self, action: Action) -> Result<()> {
        use Action::*;
        if (action != Select && (self.price_version.is_some() || self.codes.is_some()))
            || (!matches!(action, Pay | Refund)
                && (self.method.is_some() || self.transaction_code.is_some()))
            || (!matches!(action, Pay | Discount | Refund) && self.amount.is_some())
            || (!matches!(action, Discount | Cancel | Refund | NoCharge) && self.reason.is_some())
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn reason(&self) -> Result<String> {
        let value = clean(self.reason.as_deref().unwrap_or_default());
        if !receipt_text(&value, 500) {
            return Err(Error::BillReason);
        }
        Ok(value)
    }
    fn payment(&self) -> Result<(&str, Option<String>)> {
        let code = self.transaction_code.as_deref().unwrap_or_default();
        match self.method.as_deref() {
            Some("cash") if code.trim().is_empty() => Ok(("cash", None)),
            Some("transfer") if self.amount != Some(0) => {
                crate::transfer::validate(code)?;
                Ok(("transfer", Some(code.to_owned())))
            }
            Some("transfer" | "cash") => Err(Error::BillTransaction),
            _ => Err(Error::Field("method")),
        }
    }
}

const LEDGER: &str = include_str!("billing.sql");

struct Bill {
    data: Value,
    amounts: Option<Balance>,
    id: Option<i64>,
    version: i64,
}

impl Bill {
    fn read_for_document(row: &Row, allow_cancelled_paid: bool) -> Self {
        let m = Money::from_dong;
        let id = row.get::<_, Option<i64>>("receipt_id");
        let selected_version = row.get::<_, Option<i64>>("selected_version").unwrap_or(0);
        let discount = row
            .get::<_, Option<i64>>("discount_before")
            .map(|a| (m(a), m(row.get("discount_after"))));
        let terminal = row.get::<_, Option<&str>>("kind").map(|kind| {
            (
                kind,
                m(row.get("terminal_before")),
                m(row.get("terminal_after")),
            )
        });
        let payment = row.get::<_, Option<i64>>("paid").map(m);
        let print_count = row.get::<_, i64>("print_count");
        let version = selected_version.checked_add(print_count).and_then(|v| {
            v.checked_add(
                i64::from(discount.is_some())
                    + i64::from(terminal.is_some())
                    + i64::from(payment.is_some()),
            )
        });
        let lines: Value = row.get("items");
        let items = lines.as_array().expect("SQL aggregate is an array");
        let sum = total(
            items
                .iter()
                .map(|item| m(item["price"].as_i64().expect("BIGINT"))),
        );
        let expected = m(row.get::<_, Option<i64>>("total").unwrap_or(0));
        let clinical_status = row.get::<_, &str>("visit_status");
        let matching_visit = match row.get::<_, &str>("status") {
            "active" => id.is_none(),
            "no_charge" => matches!(clinical_status, "completed" | "cancelled"),
            "paid" | "refunded" if allow_cancelled_paid && clinical_status == "cancelled" => {
                payment.is_some()
            }
            _ => clinical_status == "completed",
        };
        let consistent = matching_visit
            && version.is_some()
            && sum == Ok(expected)
            && row.get::<_, bool>("same_bill")
            && (id.is_none() || !items.is_empty() || row.get::<_, &str>("status") == "no_charge");
        let amounts = if consistent {
            balance(expected, discount, payment, terminal)
        } else {
            None
        };
        let version = version.unwrap_or(0);
        let mut data = json!({
            "visit_id":row.get::<_,i64>("visit_id"),
            "visit_status":row.get::<_,&str>("visit_status"),
            "visit_version":row.get::<_,i64>("visit_version"),
            "service_date":row.get::<_,time::Date>("service_date").to_string(),
            "patient_id":row.get::<_,i64>("patient_id"),
            "code":row.get::<_,&str>("code"),
            "full_name":row.get::<_,&str>("full_name"),
            "exam_revision":row.get::<_,Option<i64>>("exam_revision"),
            "receipt_id":id,"version":version,
            "price_version":row.get::<_,Option<i64>>("price_version"),
            "status":if amounts.is_some(){row.get::<_,&str>("status")}else{"anomaly"},
            "total":amounts.map(|s|s.total.dong()),"discount":amounts.map(|s|s.discount.dong()),
            "paid":amounts.map(|s|s.paid.dong()),"due":amounts.map(|s|s.due.dong()),
            "refund":amounts.map(|s|s.refund.dong()),
            "print_count":print_count,
            "items":if amounts.is_some(){lines}else{json!([])}
        });
        for name in [
            "method",
            "transaction_code",
            "collector",
            "paid_at",
            "printed_at",
            "refund_method",
            "refund_transaction_code",
        ] {
            data[name] = json!(row.get::<_, Option<&str>>(name));
        }
        Self {
            data,
            amounts,
            id,
            version,
        }
    }

    fn status(&self) -> &str {
        self.data["status"].as_str().expect("status")
    }
    fn receipt(&self) -> Result<i64> {
        self.id.ok_or(Error::BillLocked)
    }
}

impl Session<'_> {
    pub async fn prices(&self) -> Result<Value> {
        self.require(Permission::PriceRead)?;
        let row = self.tx.query_opt(
            "SELECT b.version,b.created_by,to_char(b.effective_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),
                (SELECT jsonb_agg(jsonb_build_object('code',s.code,'name',s.name,'price',s.price)
                ORDER BY s.code<>'KHAM',s.code) FROM v2.service_prices s WHERE s.version=b.version)
             FROM v2.price_books b ORDER BY version DESC LIMIT 1", &[]).await?;
        self.log_clinic("billing.prices.view", None, None).await?;
        Ok(match row {
            None => json!({"version":0,"effective_at":null,"created_by":null,"items":[]}),
            Some(r) => {
                json!({"version":r.get::<_,i64>(0),"created_by":r.get::<_,i64>(1),"effective_at":r.get::<_,&str>(2),"items":r.get::<_,Value>(3)})
            }
        })
    }

    async fn check_book(&self, expected: i64) -> Result<()> {
        let active: i64 = self
            .tx
            .query_one("SELECT coalesce(max(version),0) FROM v2.price_books", &[])
            .await?
            .get(0);
        if expected != active {
            return Err(Error::Stale);
        }
        Ok(())
    }

    pub(super) async fn publish_prices(&self, p: PriceBook) -> Result<Value> {
        self.require(Permission::BillManage)?;
        self.tx
            .batch_execute("LOCK TABLE v2.price_books IN SHARE ROW EXCLUSIVE MODE")
            .await?;
        self.check_book(p.version).await?;
        let version = p.version.checked_add(1).ok_or(Error::BillCheck)?;
        if !(1..=30).contains(&p.items.len())
            || !p
                .items
                .iter()
                .any(|i| i.code == "KHAM" && clean(&i.name) == "Khám bệnh")
        {
            return Err(Error::BillService);
        }
        self.tx
            .execute(
                "INSERT INTO v2.price_books(version,created_by) VALUES ($1,$2)",
                &[&version, &self.user.id],
            )
            .await?;
        let mut seen = HashSet::new();
        for item in p.items {
            let name = clean(&item.name);
            if !receipt_text(&name, 80)
                || !(1..=24).contains(&item.code.len())
                || !item.code.bytes().all(|b| {
                    b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')
                })
                || !seen.insert(item.code.clone())
            {
                return Err(Error::BillService);
            }
            if item.price <= 0 {
                return Err(Error::BillAmount);
            }
            self.tx
                .execute(
                    "INSERT INTO v2.service_prices(version,code,name,price) VALUES ($1,$2,$3,$4)",
                    &[&version, &item.code, &name, &item.price],
                )
                .await?;
        }
        self.tx.execute("INSERT INTO v2.audit_log(actor_id,action,price_version) VALUES ($1,'billing.prices',$2)",&[&self.user.id,&version]).await?;
        Ok(json!({"version":version}))
    }

    async fn bill_detail(&self, id: i64) -> Result<Bill> {
        self.bill_detail_for_read(id, false).await
    }

    async fn bill_detail_for_read(
        &self,
        id: i64,
        preserve_cancelled_receipt: bool,
    ) -> Result<Bill> {
        let row = self
            .tx
            .query_opt(LEDGER, &[&Some(id), &0i64, &None::<&str>, &1i64])
            .await?
            .ok_or(Error::BillLocked)?;
        Ok(Bill::read_for_document(&row, preserve_cancelled_receipt))
    }

    pub async fn bills(
        &self,
        visit: Option<i64>,
        status: Option<&str>,
        after: Option<i64>,
        limit: Option<i64>,
    ) -> Result<Value> {
        self.require(Permission::BillRead)?;
        if let Some(id) = visit {
            if status.is_some() || after.is_some() || limit.is_some() {
                return Err(Error::Invalid);
            }
            let bill = self.bill_detail_for_read(id, true).await?;
            if matches!(
                bill.data["visit_status"].as_str(),
                Some("waiting" | "in_progress")
            ) {
                self.require(Permission::BillManage)?;
            }
            self.log_clinic("billing.view", None, Some(id)).await?;
            return Ok(bill.data);
        }
        let status = status.unwrap_or("pending");
        match status {
            "active" => self.require(Permission::BillManage)?,
            "pending" | "paid" | "cancelled" | "refunded" | "no_charge" => (),
            _ => return Err(Error::Invalid),
        }
        let limit = page_size(limit)?;
        let after = after.unwrap_or(0);
        if after < 0 {
            return Err(Error::Invalid);
        }
        let rows = self
            .tx
            .query(LEDGER, &[&None::<i64>, &after, &Some(status), &(limit + 1)])
            .await?;
        self.log_clinic("billing.list", None, None).await?;
        Ok(page(
            rows.iter()
                .map(|row| Bill::read_for_document(row, true).data)
                .collect(),
            limit,
            "visit_id",
        ))
    }

    async fn new_header(
        &self,
        visit: i64,
        price_version: Option<i64>,
        version: i64,
        total: Money,
    ) -> Result<i64> {
        let row=self.tx.query_one(
            "INSERT INTO v2.bills(visit_id,patient_id,patient_code,patient_name,exam_revision,price_version,version,total,actor_id)
             SELECT v.id,v.patient_id,p.code,p.full_name,
                (SELECT max(revision) FROM v2.exam_snapshots WHERE visit_id=v.id),$2,$3,$4,$5
             FROM v2.visits v JOIN v2.patients p ON p.id=v.patient_id WHERE v.id=$1 RETURNING id",
            &[&visit,&price_version,&version,&total.dong(),&self.user.id]).await?;
        Ok(row.get(0))
    }

    async fn select_services(&self, r: &Request, next: i64, previous: Money) -> Result<()> {
        let version = r.price_version.ok_or(Error::BillService)?;
        let codes = r.codes.as_ref().ok_or(Error::BillService)?;
        if !(1..=20).contains(&codes.len())
            || codes.iter().collect::<HashSet<_>>().len() != codes.len()
            || codes.iter().any(|code| code.starts_with("CLS_"))
        {
            return Err(Error::BillService);
        }
        // A publisher cannot swap the effective list in the middle of a quote.
        self.tx
            .batch_execute("LOCK TABLE v2.price_books IN SHARE MODE")
            .await?;
        self.check_book(version).await?;
        let lines = self
            .tx
            .query(
                "SELECT s.code,s.name,s.price,c.n::integer
             FROM unnest($1::text[]) WITH ORDINALITY c(code,n)
             JOIN v2.service_prices s ON s.code=c.code AND s.version=$2 ORDER BY c.n",
                &[codes, &version],
            )
            .await?;
        if lines.len() != codes.len() {
            return Err(Error::BillService);
        }
        let amount = total(lines.iter().map(|line| Money::from_dong(line.get(2))))
            .map_err(|_| Error::BillAmount)?;
        let id = self
            .new_header(r.visit_id, Some(version), next, amount)
            .await?;
        for line in lines {
            self.tx.execute("INSERT INTO v2.bill_items(bill_id,position,code,name,price) VALUES ($1,$2,$3,$4,$5)",
                &[&id,&line.get::<_,i32>(3),&line.get::<_,&str>(0),&line.get::<_,&str>(1),&line.get::<_,i64>(2)]).await?;
        }
        self.tx.execute("INSERT INTO v2.audit_log(actor_id,action,visit_id,bill_id,price_version,amount_before,amount_after)
            VALUES ($1,'billing.select',$2,$3,$4,$5,$6)",&[&self.user.id,&r.visit_id,&id,&version,&previous.dong(),&amount.dong()]).await?;
        Ok(())
    }

    async fn collect(&self, r: &Request, id: i64, due: Money) -> Result<()> {
        if r.amount.is_none_or(|amount| amount < 0) {
            return Err(Error::BillAmount);
        }
        if r.amount != Some(due.dong()) {
            return Err(Error::BillFullAmount);
        }
        let (method, code) = r.payment()?;
        if let Some(original) = &code {
            crate::transfer::claim(&self.tx, original, "service_payment", id).await?;
        }
        self.tx.execute("INSERT INTO v2.payments(visit_id,bill_id,amount,method,transaction_code,collector_id,collector_name)
            VALUES ($1,$2,$3,$4,$5,$6,$7)",&[&r.visit_id,&id,&due.dong(),&method,&code,&self.user.id,&self.user.display_name]).await?;
        self.tx.execute("INSERT INTO v2.audit_log(actor_id,action,visit_id,bill_id,amount_before,amount_after)
            VALUES ($1,'billing.pay',$2,$3,$4,0)",&[&self.user.id,&r.visit_id,&id,&due.dong()]).await?;
        Ok(())
    }

    async fn adjust_bill(
        &self,
        action: Action,
        r: &Request,
        bill: &Bill,
        amounts: Balance,
    ) -> Result<()> {
        use Action::*;
        let reason = r.reason()?;
        let (kind, before) = match action {
            Discount
                if bill.status() == "pending"
                    && bill.id.is_some()
                    && amounts.discount == Money::zero() =>
            {
                ("discount", amounts.due)
            }
            Cancel if bill.status() == "paid" => ("cancel", amounts.paid),
            Refund if bill.status() == "paid" => ("refund", amounts.paid),
            NoCharge if matches!(bill.status(), "active" | "pending") => ("no_charge", amounts.due),
            _ => return Err(Error::BillLocked),
        };
        let after = match action {
            Discount | Refund => {
                let amount = r
                    .amount
                    .filter(|&n| n > 0 && n <= before.dong())
                    .ok_or(Error::BillAmount)?;
                before
                    .checked_sub(Money::from_dong(amount))
                    .map_err(|_| Error::BillAmount)?
            }
            _ => Money::zero(),
        };
        let (method, code) = if action == Refund {
            let (method, code) = r.payment()?;
            (Some(method), code)
        } else {
            (None, None)
        };
        if bill.status() == "active" {
            // Same K3 transition, ownership/manager check, visit audit and version
            // increment; the original draft survives as a locked clinical record.
            self.cancel_visit(r.visit_id, r.visit_version, Some(&reason))
                .await?;
        }
        let id = match bill.id {
            Some(id) => id,
            None if action == NoCharge => {
                self.new_header(r.visit_id, None, 0, Money::zero()).await?
            }
            None => return Err(Error::BillLocked),
        };
        if let Some(original) = &code {
            crate::transfer::claim(&self.tx, original, "service_refund", id).await?;
        }
        self.tx.execute("INSERT INTO v2.bill_adjustments(visit_id,bill_id,kind,actor_id,amount_before,amount_after,reason,method,transaction_code)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)",&[&r.visit_id,&id,&kind,&self.user.id,&before.dong(),&after.dong(),&reason,&method,&code]).await?;
        self.tx.execute("INSERT INTO v2.audit_log(actor_id,action,visit_id,bill_id,amount_before,amount_after,billing_reason)
            VALUES ($1,$2,$3,$4,$5,$6,$7)",&[&self.user.id,&action.policy().0,&r.visit_id,&id,&before.dong(),&after.dong(),&reason]).await?;
        Ok(())
    }

    async fn bill_for_document_print(&self, visit: i64, cancelled: bool) -> Result<Bill> {
        self.authorize_visit(VisitAction::BillReception, None)?;
        // The outer print flow already locks the owning visit.
        self.tx.query_opt(
            "SELECT id FROM v2.bills WHERE visit_id=$1 ORDER BY version DESC LIMIT 1 FOR UPDATE",
            &[&visit],
        ).await?.ok_or(Error::Print("PRINT_NOT_READY"))?;
        let row = self
            .tx
            .query_opt(LEDGER, &[&Some(visit), &0i64, &None::<&str>, &1i64])
            .await?
            .ok_or(Error::Print("PRINT_NOT_READY"))?;
        Ok(Bill::read_for_document(&row, cancelled))
    }

    pub(super) async fn service_receipt_for_print(
        &self,
        visit: i64,
        cancelled: bool,
    ) -> Result<Value> {
        let bill = self.bill_for_document_print(visit, cancelled).await?;
        if bill.amounts.is_none()
            || bill.data["paid_at"].is_null()
            || !matches!(bill.status(), "paid" | "cancelled" | "refunded")
        {
            return Err(Error::Print("PRINT_NOT_READY"));
        }
        Ok(bill.data)
    }

    pub(super) async fn advance_service_print(&self, visit: i64, cancelled: bool) -> Result<()> {
        let bill = self.bill_for_document_print(visit, cancelled).await?;
        self.record_service_print(visit, &bill).await
    }

    async fn issue_print(&self, visit: i64, bill: &Bill) -> Result<Value> {
        self.record_service_print(visit, bill).await?;
        Ok(self.bill_detail(visit).await?.data)
    }

    async fn record_service_print(&self, visit: i64, bill: &Bill) -> Result<()> {
        let id = bill.receipt()?;
        let n = bill.data["print_count"]
            .as_i64()
            .and_then(|v| v.checked_add(1))
            .ok_or(Error::BillCheck)?;
        let status = bill.status();
        if !matches!(status, "paid" | "cancelled" | "refunded") {
            return Err(Error::BillLocked);
        }
        let event = if n == 1 && status == "paid" {
            "billing.print"
        } else {
            "billing.reprint"
        };
        self.tx
            .execute(
                "INSERT INTO v2.bill_prints(visit_id,bill_id,print_number,actor_id,status)
            VALUES ($1,$2,$3,$4,$5)",
                &[&visit, &id, &n, &self.user.id, &status],
            )
            .await?;
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,visit_id,bill_id,print_number)
            VALUES ($1,$2,$3,$4,$5)",
                &[&self.user.id, &event, &visit, &id, &n],
            )
            .await?;
        Ok(())
    }

    pub(super) async fn change_bill(&self, command: Command) -> Result<Value> {
        use Action::*;
        let Command { action, request: r } = command;
        let permission = action.policy().1;
        self.require(permission)?;
        r.validate_shape(action)?;
        let visit_action = match permission {
            Permission::Reception => VisitAction::BillReception,
            Permission::BillManage => VisitAction::BillManage,
            _ => return Err(Error::Forbidden),
        };
        // Cross-actor serialization. The second statement under READ COMMITTED
        // sees any winner even if it did not mutate the clinical row itself.
        let row = self
            .checked_visit(r.visit_id, Some(r.visit_version), visit_action)
            .await?;
        if action == Print && row.get::<_, &str>("status") == "cancelled" {
            return Err(Error::BillLocked);
        }
        let bill = self.bill_detail(r.visit_id).await?;
        let amounts = bill.amounts.ok_or(Error::BillCheck)?;
        if bill.version != r.version {
            return Err(Error::Stale);
        }
        let next = bill.version.checked_add(1).ok_or(Error::BillCheck)?;
        match action {
            Select if bill.status() == "pending" && amounts.discount == Money::zero() => {
                self.select_services(&r, next, amounts.total).await?
            }
            Pay if bill.status() == "pending" => {
                self.collect(&r, bill.receipt()?, amounts.due).await?
            }
            Discount | Cancel | Refund | NoCharge => {
                self.adjust_bill(action, &r, &bill, amounts).await?
            }
            Print => return self.issue_print(r.visit_id, &bill).await,
            _ => return Err(Error::BillLocked),
        }
        Ok(json!({"visit_id":r.visit_id,"version":next}))
    }
}
