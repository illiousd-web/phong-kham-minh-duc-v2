use super::*;

const RECEIPTS: &str = include_str!("receipts.sql");
const RETURNS: &str = "SELECT to_jsonb(r) FROM (
    SELECT a.id AS request_id,a.sale_id,a.actor_id,a.lines,a.amount,a.reason,a.created_at,
           f.id AS refund_id,f.method,f.transaction_code,
           CASE WHEN f.id IS NOT NULL THEN 'approved' WHEN j.request_id IS NOT NULL THEN 'rejected'
               ELSE 'pending' END AS status
    FROM v2.drug_return_requests a LEFT JOIN v2.drug_refunds f ON f.request_id=a.id
    LEFT JOIN v2.drug_rejections j ON j.request_id=a.id
    WHERE ($1::bigint IS NULL OR a.id<$1) AND ($3::bigint IS NULL OR a.id=$3)
    ORDER BY a.id DESC LIMIT $2
) r";

// Consume the provenance of the dispensed units in their original FEFO
// order. This does not modify the lot or return any quantity to stock.
fn returned_lots(lots: &Value, mut skip: i64, mut left: i64) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    for lot in list(lots)? {
        let n = number(&lot["quantity"])?;
        if n <= 0 {
            return Err(Error::BillCheck);
        }
        if skip >= n {
            skip -= n;
            continue;
        }
        let qty = (n - skip).min(left);
        let mut line = lot.clone();
        line["quantity"] = json!(qty);
        result.push(line);
        left -= qty;
        skip = 0;
        if left == 0 {
            return Ok(result);
        }
    }
    Err(Error::BillCheck)
}

// Run at both proposal and approval under the same immutable sale's lock.
// Never price a return from today's book, or round each unit separately.
fn calculate(sale: &Value, items: Vec<Returned>) -> Result<(Value, i64)> {
    if !matches!(sale["status"].as_str(), Some("paid" | "partial_return")) {
        return Err(Error::BillLocked);
    }
    if items.is_empty() {
        return Err(Error::Field("items"));
    }
    let mut selected = BTreeMap::new();
    for item in items {
        if selected
            .insert(item.drug_code.clone(), (item.quantity, item.returned))
            .is_some()
        {
            return Err(invalid(&item.drug_code, "SALE_LINE_INVALID"));
        }
    }
    let mut lines = Vec::new();
    let mut sum = Money::zero();
    for line in list(&sale["lines"])? {
        let drug = code(line)?;
        let Some((quantity, expected)) = selected.remove(drug) else {
            continue;
        };
        let sold = number(&line["quantity"])?;
        let offset = number(&line["returned"])?;
        if offset != expected {
            return Err(Error::Stale);
        }
        if quantity <= 0 || quantity > sold - offset {
            return Err(invalid(drug, "SALE_QUANTITY"));
        }
        let amount = share(number(&line["net"])?, sold, offset, quantity)?;
        sum = sum
            .checked_add(Money::from_dong(amount))
            .map_err(|_| Error::BillCheck)?;
        lines.push(json!({"drug_code":drug,"name":line["name"],"quantity":quantity,"returned":offset,
            "unit":line["unit"],"amount":amount,"lots":returned_lots(&line["lots"],offset,quantity)?}));
    }
    if let Some((drug, _)) = selected.first_key_value() {
        return Err(invalid(drug, "SALE_LINE_INVALID"));
    }
    if sum.dong() > number(&sale["total"])? - number(&sale["refunded"])? {
        return Err(Error::BillCheck);
    }
    Ok((Value::Array(lines), sum.dong()))
}

impl Session<'_> {
    pub async fn sale_receipts(&self, f: Filter) -> Result<Value> {
        self.sale_page(f, RECEIPTS, "sale_id").await
    }

    pub async fn sale_returns(&self, f: Filter) -> Result<Value> {
        self.sale_page(f, RETURNS, "request_id").await
    }

    async fn receipt(&self, id: i64) -> Result<Value> {
        Ok(self
            .tx
            .query_opt(RECEIPTS, &[&None::<i64>, &1i64, &id])
            .await?
            .ok_or(Error::MissingRecord)?
            .get(0))
    }

    // A single serialization point covers requests, decisions, cancellation
    // and print numbering. Reread the projection *after* waiting on the lock.
    pub(in crate::clinic) async fn lock_sale(&self, id: i64) -> Result<Value> {
        let visit: i64 = self
            .tx
            .query_opt("SELECT visit_id FROM v2.drug_sales WHERE id=$1", &[&id])
            .await?
            .ok_or(Error::MissingRecord)?
            .get(0);
        // Align legacy sale print/cancel/return with K21: visit before sale.
        let state = self
            .tx
            .query_one(
                "SELECT status FROM v2.visits WHERE id=$1 FOR NO KEY UPDATE",
                &[&visit],
            )
            .await?;
        if state.get::<_, &str>(0) == "cancelled" {
            return Err(Error::BillLocked);
        }
        self.lock_sale_for_document_print(id).await
    }

    // Only callers that already hold the visit lock may bypass the ordinary
    // visit-state gate for financial document issuance.
    pub(in crate::clinic) async fn lock_sale_for_document_print(&self, id: i64) -> Result<Value> {
        self.tx
            .query_one(
                "SELECT id FROM v2.drug_sales WHERE id=$1 FOR NO KEY UPDATE",
                &[&id],
            )
            .await?;
        self.receipt(id).await
    }

    pub(super) async fn request_return(&self, r: Request) -> Result<Value> {
        let reason = reason(r.reason)?;
        let sale = self.lock_sale(r.sale_id).await?;
        if !sale["pending_id"].is_null() {
            return Err(Error::BillLocked);
        }
        let (lines, amount) = calculate(&sale, r.items)?;
        let id: i64 = self
            .tx
            .query_one(
                "INSERT INTO v2.drug_return_requests(sale_id,actor_id,lines,amount,reason)
                VALUES($1,$2,$3,$4,$5) RETURNING id",
                &[&r.sale_id, &self.user.id, &lines, &amount, &reason],
            )
            .await?
            .get(0);
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,drug_sale_id,drug_request_id,billing_reason)
             VALUES($1,'sale.request',$2,$3,$4)",
            &[&self.user.id,&r.sale_id,&id,&reason]).await?;
        Ok(json!({"request_id":id,"amount":amount}))
    }

    async fn pending_sale(&self, request: i64) -> Result<(Value, tokio_postgres::Row)> {
        let row = self
            .tx
            .query_opt(
                "SELECT sale_id,actor_id,lines,amount FROM v2.drug_return_requests WHERE id=$1",
                &[&request],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        if self.user.id == row.get::<_, i64>("actor_id") {
            return Err(Error::Forbidden);
        }
        let sale = self.lock_sale(row.get("sale_id")).await?;
        if sale["pending_id"].as_i64() != Some(request) {
            return Err(Error::BillLocked);
        }
        Ok((sale, row))
    }

    pub(super) async fn approve_return(&self, a: Approve) -> Result<Value> {
        let reason = reason(a.reason)?;
        let (sale, row) = self.pending_sale(a.request_id).await?;
        let proposed: Value = row.get("lines");
        let mut items = Vec::new();
        for l in list(&proposed)? {
            items.push(Returned {
                drug_code: code(l)?.to_owned(),
                quantity: number(&l["quantity"])?,
                returned: number(&l["returned"])?,
            });
        }
        let (lines, amount) = calculate(&sale, items)?;
        if amount != row.get::<_, i64>("amount") || lines != proposed {
            return Err(Error::BillCheck);
        }
        payment(&a.method, a.transaction_code.as_deref(), amount)?;
        let id = number(&sale["sale_id"])?;
        let refund:i64=self.tx.query_one(
            "INSERT INTO v2.drug_refunds(request_id,sale_id,actor_id,lines,amount,reason,method,transaction_code)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id",
            &[&a.request_id,&id,&self.user.id,&lines,&amount,&reason,&a.method,&a.transaction_code]).await?.get(0);
        if let Some(raw) = a.transaction_code {
            crate::transfer::claim(&self.tx, &raw, "drug_refund", refund).await?;
        }
        self.record_disposal(refund).await?;
        let before = number(&sale["total"])? - number(&sale["refunded"])?;
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,drug_sale_id,drug_request_id,drug_refund_id,
                 amount_before,amount_after,billing_reason)
             VALUES($1,'sale.approve',$2,$3,$4,$5,$6,$7)",
            &[&self.user.id,&id,&a.request_id,&refund,&before,&(before-amount),&reason]).await?;
        Ok(json!({"refund_id":refund,"amount":amount}))
    }

    pub(super) async fn reject_return(&self, r: Reject) -> Result<Value> {
        let reason = reason(r.reason)?;
        let (sale, _) = self.pending_sale(r.request_id).await?;
        self.tx
            .execute(
                "INSERT INTO v2.drug_rejections(request_id,actor_id,reason) VALUES($1,$2,$3)",
                &[&r.request_id, &self.user.id, &reason],
            )
            .await?;
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,drug_sale_id,drug_request_id,billing_reason)
             VALUES($1,'sale.reject',$2,$3,$4)",
            &[&self.user.id,&number(&sale["sale_id"])?,&r.request_id,&reason]).await?;
        Ok(json!({"request_id":r.request_id}))
    }

    pub(super) async fn cancel_sale(&self, c: Cancel) -> Result<Value> {
        let reason = reason(c.reason)?;
        let sale = self.lock_sale(c.sale_id).await?;
        if sale["status"] != "paid" || !sale["pending_id"].is_null() {
            return Err(Error::BillLocked);
        }
        self.tx
            .execute(
                "INSERT INTO v2.drug_cancellations(sale_id,actor_id,reason) VALUES($1,$2,$3)",
                &[&c.sale_id, &self.user.id, &reason],
            )
            .await?;
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,drug_sale_id,amount_before,amount_after,billing_reason)
             VALUES($1,'sale.cancel',$2,$3,0,$4)",
            &[&self.user.id,&c.sale_id,&number(&sale["total"])?,&reason]).await?;
        Ok(json!({"sale_id":c.sale_id}))
    }

    pub(in crate::clinic) async fn advance_drug_print(&self, sale: &Value) -> Result<()> {
        let p = Print {
            sale_id: sale["sale_id"].as_i64().ok_or(Error::Unavailable)?,
            print_count: sale["print_count"].as_i64().ok_or(Error::Unavailable)?,
            status: sale["status"]
                .as_str()
                .ok_or(Error::Unavailable)?
                .to_owned(),
            refunded: sale["refunded"].as_i64().ok_or(Error::Unavailable)?,
        };
        self.record_sale_print(&p, sale).await
    }

    pub(super) async fn print_sale(&self, p: Print) -> Result<Value> {
        let sale = self.lock_sale(p.sale_id).await?;
        self.record_sale_print(&p, &sale).await?;
        self.receipt(p.sale_id).await
    }

    async fn record_sale_print(&self, p: &Print, sale: &Value) -> Result<()> {
        if sale["print_count"] != p.print_count
            || sale["status"] != p.status
            || sale["refunded"] != p.refunded
        {
            return Err(Error::Stale);
        }
        let n = p.print_count.checked_add(1).ok_or(Error::BillCheck)?;
        self.tx
            .execute(
                "INSERT INTO v2.drug_prints(sale_id,print_count,actor_id,status,refunded)
            VALUES($1,$2,$3,$4,$5)",
                &[&p.sale_id, &n, &self.user.id, &p.status, &p.refunded],
            )
            .await?;
        let action = if n == 1 && p.status == "paid" {
            "sale.print"
        } else {
            "sale.reprint"
        };
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,drug_sale_id,drug_print_count)
            VALUES($1,$2,$3,$4)",
                &[&self.user.id, &action, &p.sale_id, &n],
            )
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn returns_consume_sold_lots_not_current_fefo() {
        let lots = json!([{"lot_id":11,"quantity":2},{"lot_id":12,"quantity":4}]);
        assert_eq!(
            Value::Array(returned_lots(&lots, 1, 4).unwrap()),
            json!([{"lot_id":11,"quantity":1},{"lot_id":12,"quantity":3}])
        );
        assert!(returned_lots(&lots, 1, 6).is_err());
    }
}
