use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdjustmentFilter {
    order_id: i64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Adjustment {
    order_id: i64,
    kind: String,
    reason: Option<String>,
    amount: Option<i64>,
    method: Option<String>,
    transaction_code: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    request_id: i64,
    decision: String,
    reason: Option<String>,
}

const HISTORY: &str = "SELECT jsonb_build_object('id',r.id,'kind',r.kind,'reason',r.reason,
      'before',r.before_amount,'after',r.after_amount,'method',r.method,
      'requested_at',r.requested_at,'requester_id',r.requester_id,
      'decision',d.decision,'decided_at',d.decided_at,'decider_id',d.decider_id,
      'decision_reason',d.reason) FROM v2.cls_adjustment_requests r
     LEFT JOIN v2.cls_adjustment_decisions d ON d.request_id=r.id
     WHERE r.order_id=$1 ORDER BY r.id DESC LIMIT 100";

fn reason(v: &str) -> Result<String> {
    let v = domain::clinic::clean(v);
    if !domain::billing::receipt_text(&v, 500) {
        return Err(Error::BillReason);
    }
    Ok(v)
}

fn proposal(state: &State, kind: &str, amount: Option<i64>) -> Result<(i64, i64)> {
    match kind {
        "refund" if state.status == "paid" => {
            let amount = amount
                .filter(|a| *a > 0 && *a <= state.paid)
                .ok_or(Error::BillAmount)?;
            Ok((state.paid, state.paid - amount))
        }
        "cancel" | "no_charge" | "discount" if state.status == "open" => {
            if kind == "cancel" && state.performed
                || kind == "discount" && (state.discounted || state.visit_status == "cancelled")
            {
                return Err(Error::BillLocked);
            }
            if kind == "discount" {
                let amount = amount
                    .filter(|a| *a > 0 && *a < state.due)
                    .ok_or(Error::BillAmount)?;
                Ok((state.due, state.due - amount))
            } else if amount.is_some() {
                Err(Error::BillAmount)
            } else {
                Ok((state.due, 0))
            }
        }
        "refund" | "cancel" | "no_charge" | "discount" => Err(Error::BillLocked),
        _ => Err(Error::Field("kind")),
    }
}

impl Session<'_> {
    pub async fn cls_adjustments(&self, f: AdjustmentFilter) -> Result<Value> {
        self.require(Permission::ClsRead)?;
        let visit = self.cls_order_visit(f.order_id).await?;
        if !Permission::BillRead.allows(&self.user.roles) {
            self.checked_visit(visit, None, VisitAction::ClsRead)
                .await?;
        }
        let rows = self.tx.query(HISTORY, &[&f.order_id]).await?;
        Ok(json!({"items":rows.iter().map(|r|r.get::<_,Value>(0)).collect::<Vec<_>>() }))
    }

    pub(super) async fn request_cls_adjustment(&self, x: Adjustment) -> Result<Value> {
        let visit = self.cls_order_visit(x.order_id).await?;
        if !Permission::BillRead.allows(&self.user.roles) {
            self.checked_visit(visit, None, VisitAction::ClsRead)
                .await?;
        } else {
            self.cls_lock_visit(visit).await?;
        }
        let state = self.cls_lock_state(x.order_id).await?;
        let why = reason(x.reason.as_deref().unwrap_or(""))?;
        let (before, after) = proposal(&state, &x.kind, x.amount)?;
        let method = x.method.as_deref();
        let code = x.transaction_code.as_deref();
        if x.kind == "refund" {
            check_method(method.ok_or(Error::Field("method"))?, code)?;
        } else if method.is_some() || code.is_some() {
            return Err(Error::Invalid);
        }
        if self
            .tx
            .query_opt(
                "SELECT 1 FROM v2.cls_adjustment_requests r LEFT JOIN v2.cls_adjustment_decisions d
              ON d.request_id=r.id WHERE r.order_id=$1 AND d.request_id IS NULL LIMIT 1",
                &[&x.order_id],
            )
            .await?
            .is_some()
        {
            return Err(Error::Stale);
        }
        let id:i64=self.tx.query_one(
            "INSERT INTO v2.cls_adjustment_requests(order_id,kind,reason,before_amount,after_amount,
                method,transaction_code,requester_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id",
            &[&x.order_id,&x.kind,&why,&before,&after,&method,&code,&self.user.id],
        ).await?.get(0);
        self.log_clinic("cls.adjustment.request", None, Some(visit))
            .await?;
        Ok(json!({"id":id}))
    }

    pub(super) async fn decide_cls_adjustment(&self, x: Decide) -> Result<Value> {
        self.require(Permission::BillManage)?;
        let row = self
            .tx
            .query_opt(
                "SELECT order_id,kind,before_amount,after_amount,transaction_code
             FROM v2.cls_adjustment_requests WHERE id=$1",
                &[&x.request_id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        let order_id: i64 = row.get(0);
        let visit = self.cls_order_visit(order_id).await?;
        self.cls_lock_visit(visit).await?;
        let state = self.cls_lock_state(order_id).await?;
        if self
            .tx
            .query_opt(
                "SELECT 1 FROM v2.cls_adjustment_decisions WHERE request_id=$1",
                &[&x.request_id],
            )
            .await?
            .is_some()
        {
            return Err(Error::Stale);
        }
        let why = match (x.decision.as_str(), x.reason.as_deref()) {
            ("reject", Some(why)) => Some(reason(why)?),
            ("reject", None) => return Err(Error::BillReason),
            ("approve", why) => why.map(reason).transpose()?,
            _ => return Err(Error::Field("decision")),
        };
        let kind: &str = row.get(1);
        if x.decision == "approve" {
            let before: i64 = row.get(2);
            let after: i64 = row.get(3);
            let change = matches!(kind, "refund" | "discount").then_some(before - after);
            let latest = proposal(&state, kind, change)?;
            if latest != (before, after) {
                return Err(Error::Stale);
            }
            if let Some(code) = row.get::<_, Option<&str>>(4) {
                crate::transfer::claim(&self.tx, code, "cls_refund", x.request_id).await?;
            }
        }
        self.tx
            .execute(
                "INSERT INTO v2.cls_adjustment_decisions(request_id,decision,reason,decider_id)
             VALUES($1,$2,$3,$4)",
                &[&x.request_id, &x.decision, &why, &self.user.id],
            )
            .await?;
        let action = if x.decision == "approve" {
            "cls.adjustment.approve"
        } else {
            "cls.adjustment.reject"
        };
        self.log_clinic(action, None, Some(visit)).await?;
        Ok(json!({"id":x.request_id,"decision":x.decision}))
    }
}
