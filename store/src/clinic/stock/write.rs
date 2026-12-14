use super::*;

// The server chooses the sign, affected lot(s) and any reversal amount.
// Only a pending request captures the version requiring a second signature.
struct Document<'a> {
    document: &'a str,
    kind: &'a str,
    lot_id: Option<i64>,
    delta: i64,
    version: Option<i64>,
    original_id: Option<i64>,
    reason: Option<String>,
    receipt: Option<Receipt>,
}

struct Receipt {
    received_on: Date,
    source: String,
    pack_unit: String,
    pack_count: i64,
    units_per_pack: i64,
}

impl Session<'_> {
    pub(in crate::clinic) async fn change_stock(&self, command: Command) -> Result<Value> {
        let (action, permission) = command.policy();
        self.require(permission)?;
        let (id, document) = match command {
            Command::Receive(r) => self.receive_stock(r).await?,
            Command::Issue(i) => self.issue_stock(i).await?,
            Command::Request(c) => self.request_stock(c).await?,
            Command::Approve(a) => self.approve_stock(a.request_id).await?,
        };
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,stock_document_id) VALUES($1,$2,$3)",
                &[&self.user.id, &action, &id],
            )
            .await?;
        Ok(json!({"document":document}))
    }

    async fn document(&self, stock: &Stock, d: Document<'_>) -> Result<(i64, String)> {
        let document = text(d.document, "document", 100)?;
        let key = drug_key(&document);
        let r = d.receipt.as_ref();
        let row=self.tx.query_opt(
            "INSERT INTO v2.stock_documents(document,document_key,kind,actor_id,drug_code,
               name,lot_id,version,delta,original_id,reason,received_on,source,pack_unit,pack_count,units_per_pack)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
             ON CONFLICT(document_key) DO NOTHING RETURNING id",
            &[&document,&key,&d.kind,&self.user.id,&stock.code,&stock.name,
              &d.lot_id,&d.version,&d.delta,&d.original_id,&d.reason,
              &r.map(|p|p.received_on),&r.map(|p|&p.source),&r.map(|p|&p.pack_unit),
              &r.map(|p|p.pack_count),&r.map(|p|p.units_per_pack)]).await?.ok_or(Error::StockDuplicate)?;
        Ok((row.get(0), document))
    }

    async fn append_stock(
        &self,
        stock: &Stock,
        doc: i64,
        lot: &Lot,
        delta: i64,
        original: Option<i64>,
    ) -> Result<()> {
        let balance = after(lot.balance, delta)?;
        self.tx
            .execute(
                "INSERT INTO v2.stock_entries(document_id,drug_code,lot_id,delta,balance,
               original_id,previous_id,prior_balance) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
                &[
                    &doc,
                    &stock.code,
                    &lot.id,
                    &delta,
                    &balance,
                    &original,
                    &lot.version,
                    &lot.balance,
                ],
            )
            .await?;
        Ok(())
    }

    async fn receive_stock(&self, r: Receive) -> Result<(i64, String)> {
        let stock = self.lock_stock(&r.drug_code).await?;
        self.check_controlled_receipt(&stock.code).await?;
        if r.catalog_revision != stock.revision {
            return Err(Error::StockStale);
        }
        // Never freeze a legacy (unverified) or incomplete ingredient set:
        // it must remain repairable by the K8 importer before first receipt.
        let parts = self
            .tx
            .query(
                "SELECT i.name,i.name_key,i.position,d.ingredient_count
             FROM v2.drug_ingredients i JOIN v2.drugs d ON d.code=i.drug_code
             WHERE i.drug_code=$1 AND d.ingredients_verified ORDER BY i.position",
                &[&stock.code],
            )
            .await?;
        if parts.is_empty()
            || parts.iter().enumerate().any(|(i, row)| {
                let key = row.get::<_, &str>(1);
                i + 1 != row.get::<_, i32>(2) as usize
                    || parts.len() != row.get::<_, i32>(3) as usize
                    || !drugs::valid_ingredient_key(key)
                    || drug_key(row.get(0)) != key
            })
        {
            return Err(Error::StockUnverified);
        }
        let unit = text(&r.unit, "unit", 32)?;
        let number = text(&r.lot_number, "lot_number", 64)?;
        let expiry = day(&r.expires_on, "expires_on")?;
        let receipt = Receipt {
            received_on: day(&r.received_on, "received_on")?,
            source: text(&r.source, "source", 200)?,
            pack_unit: text(&r.pack_unit, "pack_unit", 32)?,
            pack_count: positive(r.pack_count, "pack_count")?,
            units_per_pack: positive(r.units_per_pack, "units_per_pack")?,
        };
        if expiry < stock.today {
            return Err(Error::StockInvalid("expires_on"));
        }
        if receipt.received_on > stock.today {
            return Err(Error::StockInvalid("received_on"));
        }
        if drug_key(&receipt.pack_unit) == drug_key(&unit) && receipt.units_per_pack != 1 {
            return Err(Error::StockInvalid("units_per_pack"));
        }
        let units = receipt
            .pack_count
            .checked_mul(receipt.units_per_pack)
            .ok_or(Error::StockInvalid("pack_count"))?;
        stock
            .check_total(units)
            .map_err(|_| Error::StockInvalid("pack_count"))?;
        // K8 has no stock unit. Capture it once, even after a full issue.
        self.tx
            .execute(
                "INSERT INTO v2.stock_units(drug_code,unit,catalog_revision) VALUES($1,$2,$3)
             ON CONFLICT(drug_code) DO NOTHING",
                &[&stock.code, &unit, &stock.revision],
            )
            .await?;
        if self
            .tx
            .query_one(
                "SELECT unit FROM v2.stock_units WHERE drug_code=$1",
                &[&stock.code],
            )
            .await?
            .get::<_, String>(0)
            != unit
        {
            return Err(Error::StockUnit);
        }
        let new_lot;
        let lot = if let Some(lot) = stock
            .lots
            .iter()
            .find(|l| l.number == number && l.expiry == expiry)
        {
            lot
        } else {
            let id = self
                .tx
                .query_one(
                    "INSERT INTO v2.stock_lots(drug_code,lot_number,expires_on)
                VALUES($1,$2,$3) RETURNING id",
                    &[&stock.code, &number, &expiry],
                )
                .await?
                .get(0);
            new_lot = Lot {
                id,
                number,
                expiry,
                version: None,
                balance: 0,
            };
            &new_lot
        };
        let doc = self
            .document(
                &stock,
                Document {
                    document: &r.document,
                    kind: "receive",
                    lot_id: Some(lot.id),
                    delta: units,
                    version: None,
                    original_id: None,
                    reason: None,
                    receipt: Some(receipt),
                },
            )
            .await?;
        self.append_stock(&stock, doc.0, lot, units, None).await?;
        if self.stock_today().await? != stock.today {
            return Err(Error::StockStale);
        }
        Ok(doc)
    }

    async fn issue_stock(&self, i: Issue) -> Result<(i64, String)> {
        let stock = self.lock_stock(&i.drug_code).await?;
        self.check_controlled_issue(&stock.code, positive(i.quantity, "quantity")?)
            .await?;
        let plan = stock.allocate(i.quantity)?;
        let token = hex::decode(&i.preview_token).map_err(|_| Error::StockStale)?;
        stock
            .confirmation(self.user.id, i.quantity, &plan)?
            .verify_slice(&token)
            .map_err(|_| Error::StockStale)?;
        self.post_issue(&stock, i.quantity, &plan, &i.document)
            .await
    }

    // Internal only. Both callers have verified the actor and the signed
    // preview and use allocations from the locked stock, never client lots.
    pub(super) async fn post_issue(
        &self,
        stock: &Stock,
        quantity: i64,
        plan: &[Allocation<'_>],
        document: &str,
    ) -> Result<(i64, String)> {
        self.check_controlled_issue(&stock.code, positive(quantity, "quantity")?)
            .await?;
        let doc = self
            .document(
                stock,
                Document {
                    document,
                    kind: "issue",
                    lot_id: None,
                    delta: -quantity,
                    version: None,
                    original_id: None,
                    reason: None,
                    receipt: None,
                },
            )
            .await?;
        for line in plan {
            self.append_stock(stock, doc.0, line.lot, -line.quantity, None)
                .await?;
        }
        // A unique document or an entry insert may itself have waited across
        // local midnight. Never quietly substitute different lots.
        if self.stock_today().await? != stock.today {
            return Err(Error::StockStale);
        }
        Ok(doc)
    }

    async fn reversal(&self, lot_id: i64, original: i64) -> Result<i64> {
        // Checked both on request and approval. A K15 sale is never a
        // reversible manual issue, even when its payment was refunded.
        let row = self
            .tx
            .query_opt(
                "SELECT delta,original_id IS NOT NULL OR EXISTS
             (SELECT FROM v2.stock_entries WHERE original_id=$1)
             FROM v2.stock_entries e WHERE id=$1 AND lot_id=$2 AND NOT EXISTS
             (SELECT FROM v2.stock_sale_issues s WHERE s.document_id=e.document_id)",
                &[&original, &lot_id],
            )
            .await?
            .ok_or(Error::StockInvalid("original_id"))?;
        if row.get::<_, bool>(1) {
            return Err(Error::StockReversed);
        }
        row.get::<_, i64>(0)
            .checked_neg()
            .ok_or(Error::StockInvalid("original_id"))
    }

    async fn request_stock(&self, c: Change) -> Result<(i64, String)> {
        let reason = text(c.reason.as_deref().unwrap_or(""), "reason", 500)?;
        // Lookup only immutable identity before taking the shared drug lock.
        let code: String = self
            .tx
            .query_opt(
                "SELECT drug_code FROM v2.stock_lots WHERE id=$1",
                &[&c.lot_id],
            )
            .await?
            .ok_or(Error::StockInvalid("lot_id"))?
            .get(0);
        let stock = self.lock_stock(&code).await?;
        let lot = stock.current(c.lot_id, c.version)?;
        let delta = match (c.kind.as_str(), c.quantity, c.original_id) {
            ("dispose", Some(n), None) => -positive(n, "quantity")?,
            ("adjust", Some(n), None) if n >= 0 && n != lot.balance => n - lot.balance,
            ("reverse", None, Some(id)) => self.reversal(lot.id, id).await?,
            ("reverse", _, _) => return Err(Error::StockInvalid("original_id")),
            ("dispose" | "adjust", _, _) => return Err(Error::StockInvalid("quantity")),
            _ => return Err(Error::StockInvalid("kind")),
        };
        after(lot.balance, delta)?;
        stock.check_total(delta)?;
        self.document(
            &stock,
            Document {
                document: &c.document,
                kind: &c.kind,
                lot_id: Some(lot.id),
                delta,
                version: lot.version,
                original_id: c.original_id,
                reason: Some(reason),
                receipt: None,
            },
        )
        .await
    }

    async fn approve_stock(&self, id: i64) -> Result<(i64, String)> {
        // Requests are immutable. Authority and current balance are checked
        // again here, never read from a manager's submitted form.
        let request = self
            .tx
            .query_opt(
                "SELECT drug_code,actor_id,lot_id,version,delta,original_id,document
             FROM v2.stock_documents WHERE id=$1 AND kind IN ('dispose','adjust','reverse')",
                &[&id],
            )
            .await?
            .ok_or(Error::StockInvalid("request_id"))?;
        let requester: i64 = request.get(1);
        if requester == self.user.id {
            return Err(Error::Forbidden);
        }
        let stock = self.lock_stock(request.get(0)).await?;
        let lot = stock.current(request.get(2), request.get(3))?;
        let delta: i64 = request.get(4);
        let original: Option<i64> = request.get(5);
        if let Some(entry) = original
            && self.reversal(lot.id, entry).await? != delta
        {
            return Err(Error::StockStale);
        }
        after(lot.balance, delta)?;
        stock.check_total(delta)?;
        let inserted = self
            .tx
            .execute(
                "INSERT INTO v2.stock_approvals(document_id,requester_id,manager_id)
             VALUES($1,$2,$3) ON CONFLICT(document_id) DO NOTHING",
                &[&id, &requester, &self.user.id],
            )
            .await?;
        if inserted != 1 {
            return Err(Error::StockStale);
        }
        self.append_stock(&stock, id, lot, delta, original).await?;
        Ok((id, request.get(6)))
    }
}
