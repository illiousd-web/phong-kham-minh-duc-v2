//! K18. CLS uses a dedicated append-only receipt stream; K13 stays single-pay.
use super::{Error, Permission, Result, Session, page, page_size, visits::VisitAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    visit_id: Option<i64>,
    after: Option<i64>,
    limit: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Available {
    q: Option<String>,
    after: Option<String>,
    limit: Option<i64>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    visit_id: i64,
    code: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pay {
    order_id: i64,
    expected_remaining: i64,
    amount: i64,
    method: String,
    transaction_code: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Perform {
    order_id: i64,
}
#[derive(Serialize)]
pub enum Command {
    Order(Order),
    Pay(Pay),
    Perform(Perform),
}
impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        match self {
            Self::Order(_) => ("cls.order", Permission::Examine),
            Self::Pay(_) => ("cls.pay", Permission::Reception),
            Self::Perform(_) => ("cls.perform", Permission::Examine),
        }
    }
}

impl Session<'_> {
    pub async fn cls_available(&self, f: Available) -> Result<Value> {
        self.require(Permission::Examine)?;
        let limit = page_size(f.limit)?;
        let q = f.q.unwrap_or_default();
        let after = f.after.unwrap_or_default();
        if q.chars().count() > 100 || q.contains('\0') || after.len() > 7 {
            return Err(Error::Invalid);
        }
        let q = domain::clinic::search_key(&q);
        let mut items = Vec::new();
        for r in self
            .tx
            .query(
                "SELECT c.code,c.name,p.price
             FROM v2.standard_catalog c
             JOIN v2.service_prices p ON p.code='CLS_'||c.code
              AND p.version=(SELECT max(version) FROM v2.price_books)
             WHERE c.kind='clinical_index' AND c.active AND c.code>$1
               AND strpos(c.search_key,$2)>0
             ORDER BY c.code LIMIT $3",
                &[&after, &q, &(limit + 1)],
            )
            .await?
        {
            items.push(json!({"code":r.get::<_,&str>(0),"name":r.get::<_,&str>(1),"price":r.get::<_,i64>(2)}));
        }
        Ok(page(items, limit, "code"))
    }

    pub async fn cls_orders(&self, f: Filter) -> Result<Value> {
        self.require(Permission::ClsRead)?;
        if !Permission::BillRead.allows(&self.user.roles) {
            let visit = f.visit_id.ok_or(Error::Invalid)?;
            self.checked_visit(visit, None, VisitAction::ClsRead)
                .await?;
        }
        let limit = page_size(f.limit)?;
        let rows = self
            .tx
            .query(
                "SELECT jsonb_build_object('id',o.id,'visit_id',o.visit_id,'patient_code',p.code,
               'patient_name',p.full_name,'code',o.code,'name',o.name,'total',o.total,
               'paid',x.paid,'remaining',o.total-x.paid,'performed',f.order_id IS NOT NULL,
               'visit_status',v.status)
             FROM v2.cls_orders o JOIN v2.visits v ON v.id=o.visit_id
             JOIN v2.patients p ON p.id=v.patient_id
             LEFT JOIN v2.cls_performed f ON f.order_id=o.id
             CROSS JOIN LATERAL (SELECT coalesce(sum(amount),0)::bigint paid
               FROM v2.cls_payments WHERE order_id=o.id) x
             WHERE ($1::bigint IS NULL OR o.visit_id=$1) AND o.id>$2
             ORDER BY o.id LIMIT $3",
                &[&f.visit_id, &f.after.unwrap_or(0), &(limit + 1)],
            )
            .await?;
        Ok(page(rows.iter().map(|r| r.get(0)).collect(), limit, "id"))
    }

    pub(super) async fn change_cls(&self, c: Command) -> Result<Value> {
        match c {
            Command::Order(x) => self.order_cls(x).await,
            Command::Pay(x) => self.pay_cls(x).await,
            Command::Perform(x) => self.perform_cls(x).await,
        }
    }

    async fn order_cls(&self, x: Order) -> Result<Value> {
        self.checked_visit(x.visit_id, None, VisitAction::SaveDraft)
            .await?;
        if x.code.len() != 7 || !x.code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::BillService);
        }
        // Same import and publication gates used by K17 and K13.
        self.tx
            .query_one("SELECT pg_advisory_xact_lock_shared(20261212,17)", &[])
            .await?;
        self.tx
            .batch_execute("LOCK TABLE v2.price_books IN SHARE MODE")
            .await?;
        let row=self.tx.query_opt(
            "INSERT INTO v2.cls_orders(visit_id,code,name,price_version,price_key,total,actor_id)
             SELECT $1,c.code,c.name,p.version,p.code,p.price,$3
             FROM v2.standard_catalog c JOIN v2.service_prices p ON p.code='CLS_'||c.code
                AND p.version=(SELECT max(version) FROM v2.price_books)
             WHERE c.kind='clinical_index' AND c.code=$2 AND c.active
             ON CONFLICT (visit_id,code) DO NOTHING RETURNING id",
            &[&x.visit_id,&x.code,&self.user.id],
        ).await?;
        let Some(row) = row else {
            if self
                .tx
                .query_opt(
                    "SELECT 1 FROM v2.cls_orders WHERE visit_id=$1 AND code=$2",
                    &[&x.visit_id, &x.code],
                )
                .await?
                .is_some()
            {
                return Err(Error::Stale);
            }
            return Err(Error::BillService);
        };
        let id: i64 = row.get(0);
        self.log_clinic("cls.order", None, Some(x.visit_id)).await?;
        Ok(json!({"id":id}))
    }

    async fn cls_order_visit(&self, id: i64) -> Result<i64> {
        Ok(self
            .tx
            .query_opt("SELECT visit_id FROM v2.cls_orders WHERE id=$1", &[&id])
            .await?
            .ok_or(Error::MissingRecord)?
            .get(0))
    }

    async fn perform_cls(&self, x: Perform) -> Result<Value> {
        let visit = self.cls_order_visit(x.order_id).await?;
        self.checked_visit(visit, None, VisitAction::SaveDraft)
            .await?;
        // S1: clinical performance is independent of collections.
        if self
            .tx
            .execute(
                "INSERT INTO v2.cls_performed(order_id,actor_id) VALUES($1,$2)
             ON CONFLICT (order_id) DO NOTHING",
                &[&x.order_id, &self.user.id],
            )
            .await?
            != 1
        {
            return Err(Error::Stale);
        }
        self.log_clinic("cls.perform", None, Some(visit)).await?;
        Ok(json!({"id":x.order_id}))
    }

    async fn pay_cls(&self, x: Pay) -> Result<Value> {
        let visit = self.cls_order_visit(x.order_id).await?;
        let status: String = self
            .tx
            .query_one(
                "SELECT status FROM v2.visits WHERE id=$1 FOR SHARE",
                &[&visit],
            )
            .await?
            .get(0);
        if status == "cancelled" {
            return Err(Error::BillLocked);
        }
        let total: i64 = self
            .tx
            .query_one(
                "SELECT total FROM v2.cls_orders WHERE id=$1 FOR UPDATE",
                &[&x.order_id],
            )
            .await?
            .get(0);
        let paid: i64 = self
            .tx
            .query_one(
                "SELECT coalesce(sum(amount),0)::bigint FROM v2.cls_payments WHERE order_id=$1",
                &[&x.order_id],
            )
            .await?
            .get(0);
        let due = total.checked_sub(paid).ok_or(Error::BillAmount)?;
        if x.expected_remaining != due {
            return Err(Error::Stale);
        }
        if x.amount <= 0 || x.amount > due {
            return Err(Error::BillAmount);
        }
        let code = x.transaction_code.as_deref();
        match (x.method.as_str(), code) {
            ("cash", None) => {}
            ("transfer", Some(code)) => crate::transfer::validate(code)?,
            ("cash" | "transfer", _) => return Err(Error::BillTransaction),
            _ => return Err(Error::Field("method")),
        }
        let id: i64 = self
            .tx
            .query_one(
                "INSERT INTO v2.cls_payments(order_id,amount,method,transaction_code,actor_id)
             VALUES($1,$2,$3,$4,$5) RETURNING id",
                &[&x.order_id, &x.amount, &x.method, &code, &self.user.id],
            )
            .await?
            .get(0);
        if let Some(code) = code {
            crate::transfer::claim(&self.tx, code, "cls_payment", id).await?;
        }
        self.log_clinic("cls.pay", None, Some(visit)).await?;
        Ok(json!({"id":id,"order_id":x.order_id,"remaining":due-x.amount}))
    }
}
