//! K18. One immutable full collection per CLS order, with approved adjustments.
use super::{Error, Permission, Result, Session, page, page_size, visits::VisitAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
mod adjustments;
pub use adjustments::{Adjustment, AdjustmentFilter, Decide};

struct State {
    paid: i64,
    due: i64,
    discounted: bool,
    performed: bool,
    status: String,
    visit_status: String,
}

const STATE: &str = "
 LEFT JOIN v2.cls_performed f ON f.order_id=o.id
 LEFT JOIN v2.cls_payments pay ON pay.order_id=o.id
 LEFT JOIN LATERAL (
    SELECT r.kind,r.after_amount FROM v2.cls_adjustment_requests r
    JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id AND d.decision='approve'
    WHERE r.order_id=o.id AND r.kind<>'refund' ORDER BY d.decided_at DESC,r.id DESC LIMIT 1
 ) adjust ON true
 LEFT JOIN LATERAL (
    SELECT r.before_amount-r.after_amount AS amount FROM v2.cls_adjustment_requests r
    JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id AND d.decision='approve'
    WHERE r.order_id=o.id AND r.kind='refund' LIMIT 1
 ) refund ON true
 CROSS JOIN LATERAL (SELECT coalesce(adjust.after_amount,o.total) AS due,
    CASE WHEN adjust.kind='cancel' THEN 'cancelled' WHEN adjust.kind='no_charge' THEN 'no_charge'
      WHEN refund.amount IS NOT NULL THEN 'refunded' WHEN pay.id IS NOT NULL THEN 'paid' ELSE 'open' END AS status
 ) balance";

fn check_method(method: &str, code: Option<&str>) -> Result<()> {
    match (method, code) {
        ("cash", None) => Ok(()),
        ("transfer", Some(code)) => crate::transfer::validate(code),
        ("cash" | "transfer", _) => Err(Error::BillTransaction),
        _ => Err(Error::Field("method")),
    }
}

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
    Request(Adjustment),
    Decide(Decide),
}
impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        match self {
            Self::Order(_) => ("cls.order", Permission::Examine),
            Self::Pay(_) => ("cls.pay", Permission::Reception),
            Self::Perform(_) => ("cls.perform", Permission::Examine),
            Self::Request(_) => ("cls.adjustment.request", Permission::ClsRead),
            Self::Decide(_) => ("cls.adjustment.decide", Permission::BillManage),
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
        let sql=format!("SELECT jsonb_build_object('id',o.id,'visit_id',o.visit_id,'patient_code',p.code,
               'patient_name',p.full_name,'code',o.code,'name',o.name,'total',o.total,
               'paid',coalesce(pay.amount,0),'due',balance.due,'refunded',coalesce(refund.amount,0),
               'remaining',CASE WHEN balance.status='open' THEN balance.due ELSE 0 END,
               'performed',f.order_id IS NOT NULL,'status',balance.status,
               'lab_approved',(v.status<>'cancelled' OR EXISTS (SELECT FROM v2.document_prints dp
                 WHERE dp.kind='lab' AND dp.document_id=o.id)) AND balance.status<>'cancelled' AND f.order_id IS NOT NULL
                 AND EXISTS (SELECT FROM v2.lab_result_versions l JOIN v2.lab_result_approvals a ON a.version_id=l.id WHERE l.order_id=o.id),
               'imaging_approved',(v.status<>'cancelled' OR EXISTS (SELECT FROM v2.document_prints dp
                 WHERE dp.kind='imaging' AND dp.document_id=o.id)) AND balance.status<>'cancelled' AND f.order_id IS NOT NULL
                 AND EXISTS (SELECT FROM v2.imaging_reports i JOIN v2.imaging_approvals a ON a.version_id=i.id WHERE i.order_id=o.id),
               'approved_refund_id',CASE WHEN $4 THEN (SELECT r.id FROM v2.cls_adjustment_requests r
                 JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id AND d.decision='approve'
                 WHERE r.order_id=o.id AND r.kind='refund' LIMIT 1) END,
               'visit_status',v.status,'pending_adjustment',
                 (SELECT jsonb_build_object('id',r.id,'kind',r.kind,'reason',r.reason,
                   'before',r.before_amount,'after',r.after_amount,'method',r.method,
                   'requested_at',r.requested_at,'requester_id',r.requester_id)
                  FROM v2.cls_adjustment_requests r LEFT JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
                  WHERE r.order_id=o.id AND d.request_id IS NULL ORDER BY r.id DESC LIMIT 1))
             FROM v2.cls_orders o JOIN v2.visits v ON v.id=o.visit_id
             JOIN v2.patients p ON p.id=v.patient_id {STATE}
             WHERE ($1::bigint IS NULL OR o.visit_id=$1) AND o.id>$2
             ORDER BY o.id LIMIT $3");
        let rows = self
            .tx
            .query(
                &sql,
                &[
                    &f.visit_id,
                    &f.after.unwrap_or(0),
                    &(limit + 1),
                    &Permission::BillManage.allows(&self.user.roles),
                ],
            )
            .await?;
        Ok(page(rows.iter().map(|r| r.get(0)).collect(), limit, "id"))
    }

    pub(super) async fn change_cls(&self, c: Command) -> Result<Value> {
        match c {
            Command::Order(x) => self.order_cls(x).await,
            Command::Pay(x) => self.pay_cls(x).await,
            Command::Perform(x) => self.perform_cls(x).await,
            Command::Request(x) => self.request_cls_adjustment(x).await,
            Command::Decide(x) => self.decide_cls_adjustment(x).await,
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
        let state = self.cls_lock_state(x.order_id).await?;
        if matches!(state.status.as_str(), "cancelled" | "refunded") {
            return Err(Error::BillLocked);
        }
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

    async fn cls_lock_visit(&self, id: i64) -> Result<()> {
        self.tx
            .query_one("SELECT id FROM v2.visits WHERE id=$1 FOR SHARE", &[&id])
            .await?;
        Ok(())
    }

    async fn cls_lock_state(&self, id: i64) -> Result<State> {
        self.tx
            .query_one(
                "SELECT id FROM v2.cls_orders WHERE id=$1 FOR UPDATE",
                &[&id],
            )
            .await?;
        // Separate statement after taking the lock; waiters see newly
        // committed approvals and payments under READ COMMITTED.
        let sql = format!(
            "SELECT coalesce(pay.amount,0),balance.due,balance.status,
            o.total<>balance.due,f.order_id IS NOT NULL,v.status
            FROM v2.cls_orders o JOIN v2.visits v ON v.id=o.visit_id {STATE} WHERE o.id=$1"
        );
        let r = self.tx.query_one(&sql, &[&id]).await?;
        Ok(State {
            paid: r.get(0),
            due: r.get(1),
            status: r.get(2),
            discounted: r.get(3),
            performed: r.get(4),
            visit_status: r.get(5),
        })
    }

    async fn pay_cls(&self, x: Pay) -> Result<Value> {
        let visit = self.cls_order_visit(x.order_id).await?;
        self.cls_lock_visit(visit).await?;
        let state = self.cls_lock_state(x.order_id).await?;
        if state.status == "paid" || state.status == "refunded" {
            return Err(Error::Stale);
        }
        if state.status != "open" || state.visit_status == "cancelled" {
            return Err(Error::BillLocked);
        }
        if x.expected_remaining != state.due {
            return Err(Error::Stale);
        }
        if x.amount <= 0 {
            return Err(Error::BillAmount);
        }
        if x.amount != state.due {
            return Err(Error::BillFullAmount);
        }
        let code = x.transaction_code.as_deref();
        check_method(&x.method, code)?;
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
        Ok(json!({"id":id,"order_id":x.order_id,"remaining":0}))
    }
}
