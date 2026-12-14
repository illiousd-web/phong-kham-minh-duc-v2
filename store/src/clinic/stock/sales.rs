//! K15 is not a second stock writer. Only the authenticated sale transaction
//! can consume the server's FEFO plan; the API never accepts lots for issue.
use super::*;
use std::collections::BTreeMap;

impl Stock {
    fn sale_line(&self, quantity: i64, plan: &[Allocation<'_>]) -> Value {
        json!({
            "name": self.name, "unit": self.unit, "revision": self.revision,
            "today": self.today.to_string(),
            "stock_version": self.lots.iter().filter_map(|l| l.version).max(),
            "quantity": quantity, "lots": allocation_lines(plan)
        })
    }
}

// Internal immutable sale/refund snapshots. Other fields (money, payment,
// etc.) are deliberately outside the stock bridge.
#[derive(Deserialize)]
struct Dispensed {
    drug_code: String,
    quantity: i64,
    lots: Value,
}

#[derive(Deserialize)]
struct ReturnedLot {
    lot_id: i64,
    quantity: i64,
}

impl Session<'_> {
    // Input is (K8 drug code, selected units, K8 revision at prescription).
    pub(in crate::clinic) async fn sale_stock(
        &self,
        items: &[(String, i64, i64)],
    ) -> Result<Value> {
        self.require(Permission::BillRead)?;
        let mut ordered = BTreeMap::new();
        for (code, quantity, revision) in items {
            if text(code, "drug_code", 64)? != *code
                || ordered.insert(code, (*quantity, *revision)).is_some()
            {
                return Err(Error::StockInvalid("drug_code"));
            }
        }
        if ordered.is_empty() {
            return Err(Error::StockInvalid("quantity"));
        }
        // Keep the K8 importer (which may process codes in CSV order) out
        // while the sale takes K14 per-drug locks in a single stable order.
        self.tx
            .batch_execute("LOCK TABLE v2.drugs IN SHARE MODE")
            .await?;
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

        let mut result = serde_json::Map::new();
        let today = self.stock_today().await?;
        for (code, (qty, revision)) in ordered {
            let stock = self.lock_stock(code).await?;
            self.check_controlled_issue(&stock.code, positive(qty, "quantity")?)
                .await?;
            if stock.revision != revision {
                return Err(Error::SaleLine {
                    drug_code: code.clone(),
                    field: "drug_code",
                    code: "STOCK_UNVERIFIED",
                });
            }
            let plan = stock.allocate(qty).map_err(|error| match error {
                Error::StockShortage => Error::SaleLine {
                    drug_code: code.clone(),
                    field: "quantity",
                    code: "STOCK_SHORTAGE",
                },
                other => other,
            })?;
            result.insert(code.clone(), stock.sale_line(qty, &plan));
        }
        if self.stock_today().await? != today {
            return Err(Error::StockStale);
        }
        Ok(Value::Object(result))
    }

    pub(in crate::clinic) async fn issue_sale_stock(
        &self,
        sale_id: i64,
        plan: &Value,
    ) -> Result<()> {
        self.require(Permission::Reception)?;
        let row = self
            .tx
            .query_opt(
                "SELECT lines FROM v2.drug_sales WHERE id=$1 AND actor_id=$2",
                &[&sale_id, &self.user.id],
            )
            .await?
            .ok_or(Error::BillCheck)?;
        let mut lines: Vec<Dispensed> =
            serde_json::from_value(row.get(0)).map_err(|_| Error::BillCheck)?;
        let expected = plan.as_object().ok_or(Error::BillCheck)?;
        if lines.is_empty() || lines.len() != expected.len() {
            return Err(Error::BillCheck);
        }
        lines.sort_unstable_by(|a, b| a.drug_code.cmp(&b.drug_code));
        // Never rely on a document prefix for identity or reserve a predictable
        // manual document number. The immutable FK below identifies the issue.
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| Error::Unavailable)?;
        let today = self.stock_today().await?;
        for (index, line) in lines.iter().enumerate() {
            let stock = self.lock_stock(&line.drug_code).await?;
            self.check_controlled_issue(&stock.code, positive(line.quantity, "quantity")?)
                .await?;
            let allocations = stock.allocate(line.quantity)?;
            let actual = stock.sale_line(line.quantity, &allocations);
            if expected.get(&stock.code) != Some(&actual) || line.lots != actual["lots"] {
                return Err(Error::StockStale);
            }
            let number = format!("K15-{sale_id}-{index}-{}", hex::encode(nonce));
            let (doc, _) = self
                .post_issue(&stock, line.quantity, &allocations, &number)
                .await?;
            self.tx.execute(
                "INSERT INTO v2.stock_sale_issues(sale_id,drug_code,document_id) VALUES($1,$2,$3)",
                &[&sale_id, &stock.code, &doc],
            ).await?;
            self.tx
                .execute(
                    "INSERT INTO v2.audit_log(actor_id,action,drug_sale_id,stock_document_id)
                 VALUES($1,'stock.sale_issue',$2,$3)",
                    &[&self.user.id, &sale_id, &doc],
                )
                .await?;
        }
        if self.stock_today().await? != today {
            return Err(Error::StockStale);
        }
        Ok(())
    }

    // This is a disposal order, not a second issue or a positive stock entry.
    // The original sale lock serializes all approvals for this receipt.
    pub(in crate::clinic) async fn record_disposal(&self, refund_id: i64) -> Result<()> {
        self.require(Permission::BillManage)?;
        let row = self
            .tx
            .query_opt(
                "SELECT r.sale_id,r.lines FROM v2.drug_refunds r
             JOIN v2.drug_sales s ON s.id=r.sale_id
             WHERE r.id=$1 AND r.actor_id=$2 FOR NO KEY UPDATE OF s",
                &[&refund_id, &self.user.id],
            )
            .await?
            .ok_or(Error::BillCheck)?;
        let sale_id: i64 = row.get(0);
        let lines: Vec<Dispensed> =
            serde_json::from_value(row.get(1)).map_err(|_| Error::BillCheck)?;
        if lines.is_empty() {
            return Err(Error::BillCheck);
        }
        for line in lines {
            let lots: Vec<ReturnedLot> =
                serde_json::from_value(line.lots).map_err(|_| Error::BillCheck)?;
            let mut left = positive(line.quantity, "quantity")?;
            for lot in lots {
                left = after(left, -positive(lot.quantity, "quantity")?)?;
                // Recheck the cumulative quantity at the original issue, not
                // against today's stock. Keep the exact lot even after expiry.
                let count = self.tx.execute(
                    "INSERT INTO v2.stock_return_disposals(refund_id,sale_id,document_id,lot_id,quantity)
                     SELECT $1,i.sale_id,i.document_id,e.lot_id,$5 FROM v2.stock_sale_issues i
                     JOIN v2.stock_entries e ON e.document_id=i.document_id
                     WHERE i.sale_id=$2 AND i.drug_code=$3 AND e.lot_id=$4
                       AND $5::bigint <= -e.delta - COALESCE((SELECT sum(d.quantity)::bigint
                           FROM v2.stock_return_disposals d WHERE d.document_id=e.document_id
                           AND d.lot_id=e.lot_id),0)",
                    &[&refund_id,&sale_id,&line.drug_code,&lot.lot_id,&lot.quantity],
                ).await?;
                if count != 1 {
                    return Err(Error::BillCheck);
                }
            }
            if left != 0 {
                return Err(Error::BillCheck);
            }
        }
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,drug_sale_id,drug_refund_id)
             VALUES($1,'stock.return_disposal',$2,$3)",
                &[&self.user.id, &sale_id, &refund_id],
            )
            .await?;
        Ok(())
    }

    pub async fn disposals(&self) -> Result<Value> {
        self.require(Permission::StockRead)?;
        let items: Vec<Value> = self
            .tx
            .query(
                "SELECT to_jsonb(r) FROM (
             SELECT d.refund_id,d.sale_id,s.drug_code,s.name,d.lot_id,l.lot_number,l.expires_on,
                    d.quantity,u.unit,0 AS delta,f.reason,m.display_name AS actor,d.created_at,
                    a.refund_id IS NOT NULL AS acknowledged,a.created_at AS acknowledged_at,
                    k.display_name AS acknowledged_by,a.reason AS acknowledgment_reason
             FROM v2.stock_return_disposals d JOIN v2.drug_refunds f ON f.id=d.refund_id
             JOIN v2.stock_documents s ON s.id=d.document_id
             JOIN v2.stock_lots l ON l.id=d.lot_id JOIN v2.stock_units u ON u.drug_code=s.drug_code
             JOIN v2.users m ON m.id=f.actor_id
             LEFT JOIN v2.stock_disposal_acknowledgments a ON a.refund_id=d.refund_id
             LEFT JOIN v2.users k ON k.id=a.actor_id
             ORDER BY d.refund_id DESC,s.drug_code,l.expires_on,l.id) r",
                &[],
            )
            .await?
            .into_iter()
            .map(|r| r.get(0))
            .collect();
        Ok(json!({"items":items}))
    }

    pub(in crate::clinic) async fn ack_disposal(
        &self,
        refund_id: i64,
        reason: &str,
    ) -> Result<Value> {
        self.require(Permission::StockWrite)?;
        let reason = text(reason, "reason", 500)?;
        let count = self
            .tx
            .execute(
                "INSERT INTO v2.stock_disposal_acknowledgments(refund_id,actor_id,reason)
             SELECT $1,$2,$3 WHERE EXISTS
                 (SELECT FROM v2.stock_return_disposals WHERE refund_id=$1)
             ON CONFLICT(refund_id) DO NOTHING",
                &[&refund_id, &self.user.id, &reason],
            )
            .await?;
        if count != 1 {
            return Err(Error::StockStale);
        }
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,drug_sale_id,drug_refund_id)
             SELECT $1,'stock.disposal_ack',sale_id,id FROM v2.drug_refunds WHERE id=$2",
                &[&self.user.id, &refund_id],
            )
            .await?;
        Ok(json!({"refund_id":refund_id,"acknowledged":true}))
    }
}
