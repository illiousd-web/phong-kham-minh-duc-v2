use super::*;
use crate::clinic::visits::VisitAction;
use std::sync::OnceLock;

const ORDERS: &str = include_str!("orders.sql");

struct Quote {
    data: Value,
    cart_hash: Vec<u8>,
    plan: Value,
    discount_id: Option<i64>,
    mac: Hmac<Sha256>,
}

impl Quote {
    fn verify(&self, token: &str) -> Result<()> {
        let mut digest = [0u8; 32];
        hex::decode_to_slice(token, &mut digest).map_err(|_| Error::Stale)?;
        self.mac
            .clone()
            .verify_slice(&digest)
            .map_err(|_| Error::Stale)
    }
}

// The durable cart identity contains no client-supplied price or lots.
// Only a short-lived, actor-bound MAC can authorize checkout or discount.
fn preview_mac(actor: i64, hash: &[u8], discount: Option<i64>) -> Result<Hmac<Sha256>> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if KEY.get().is_none() {
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(|_| Error::Unavailable)?;
        let _ = KEY.set(key);
    }
    let mut mac = Hmac::<Sha256>::new_from_slice(KEY.get().ok_or(Error::Unavailable)?)
        .map_err(|_| Error::Unavailable)?;
    mac.update(b"minhduc-sale-preview-v1\0");
    mac.update(&actor.to_be_bytes());
    mac.update(hash);
    mac.update(&discount.unwrap_or(0).to_be_bytes());
    Ok(mac)
}

impl Session<'_> {
    pub async fn drug_prices(&self) -> Result<Value> {
        self.require(Permission::StockAvailable)?;
        Ok(self.tx.query_one(
            "SELECT jsonb_build_object('version',COALESCE((SELECT max(version) FROM v2.drug_price_books),0),
                'items',COALESCE(jsonb_agg(jsonb_build_object('drug_code',d.code,'name',d.name,'catalog_revision',d.revision,
                'price',(SELECT price FROM v2.drug_prices WHERE drug_code=d.code
                    AND catalog_revision=d.revision ORDER BY version DESC LIMIT 1))
                ORDER BY d.code),'[]'::jsonb)) FROM v2.drugs d", &[]).await?.get(0))
    }

    pub(super) async fn set_drug_prices(&self, patch: PricePatch) -> Result<Value> {
        if patch.items.is_empty() {
            return Err(Error::Field("items"));
        }
        // Concurrent checkouts take the shared lock until their payment commits.
        self.tx
            .batch_execute(
                "LOCK TABLE v2.drug_price_books IN SHARE ROW EXCLUSIVE MODE;
                               LOCK TABLE v2.drugs IN SHARE MODE",
            )
            .await?;
        let current: i64 = self
            .tx
            .query_one(
                "SELECT COALESCE(max(version),0) FROM v2.drug_price_books",
                &[],
            )
            .await?
            .get(0);
        if patch.version != current {
            return Err(Error::Stale);
        }
        let version = current.checked_add(1).ok_or(Error::BillCheck)?;
        self.tx
            .execute(
                "INSERT INTO v2.drug_price_books(version,actor_id) VALUES($1,$2)",
                &[&version, &self.user.id],
            )
            .await?;
        let mut seen = std::collections::HashSet::new();
        for p in patch.items {
            let code = p.drug_code;
            if !seen.insert(code.clone()) || code.contains('\0') {
                return Err(invalid(&code, "SALE_LINE_INVALID"));
            }
            if p.price <= 0 {
                return Err(invalid(&code, "SALE_PRICE_INVALID"));
            }
            if self
                .tx
                .execute(
                    "INSERT INTO v2.drug_prices(version,drug_code,catalog_revision,price)
                 SELECT $1,code,revision,$3 FROM v2.drugs WHERE code=$2 AND revision=$4",
                    &[&version, &code, &p.price, &p.catalog_revision],
                )
                .await?
                != 1
            {
                return Err(invalid(&code, "STOCK_UNVERIFIED"));
            }
        }
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,drug_price_version)
            VALUES($1,'sale.prices',$2)",
                &[&self.user.id, &version],
            )
            .await?;
        Ok(json!({"version":version}))
    }

    pub async fn sale_orders(&self, filter: Filter) -> Result<Value> {
        self.sale_page(filter, ORDERS, "visit_id").await
    }

    pub async fn preview_sale(&self, p: Preview) -> Result<Value> {
        self.require(Permission::BillRead)?;
        self.ensure_sale_isolation().await?;
        let mut q = self.sale_quote(p.visit_id, p.items).await?;
        q.data["preview_token"] = json!(hex::encode(q.mac.finalize().into_bytes()));
        Ok(q.data)
    }

    async fn sale_quote(&self, id: i64, items: Vec<Item>) -> Result<Quote> {
        let role = if Permission::Reception.allows(&self.user.roles) {
            VisitAction::BillReception
        } else {
            VisitAction::BillManage
        };
        let visit = self.checked_visit(id, None, role).await?;
        if visit.get::<_, &str>("status") != "completed" {
            return Err(Error::SaleRxLocked);
        }
        if items.is_empty() {
            return Err(Error::Field("items"));
        }
        self.tx
            .batch_execute("LOCK TABLE v2.drug_price_books IN SHARE MODE")
            .await?;
        // Lock the patient against concurrent renames while snapshotting the
        // identity. The visit lock serializes sales and exam corrections.
        self.tx
            .query_one(
                "SELECT id FROM v2.patients WHERE id=$1 FOR SHARE",
                &[&visit.get::<_, i64>("patient_id")],
            )
            .await?;
        let mut order: Value = self
            .tx
            .query_opt(ORDERS, &[&None::<i64>, &1i64, &id])
            .await?
            .ok_or(Error::SaleRxLocked)?
            .get(0);
        let mut selected = BTreeMap::new();
        for item in items {
            if item.quantity <= 0 {
                return Err(invalid(&item.drug_code, "SALE_QUANTITY"));
            }
            if selected
                .insert(item.drug_code.clone(), item.quantity)
                .is_some()
            {
                return Err(invalid(&item.drug_code, "SALE_LINE_INVALID"));
            }
        }
        let mut picks = Vec::new();
        let mut lines = Vec::new();
        let mut gross = Money::zero();
        let mut sold = Vec::new();
        for line in list(&order["lines"])? {
            let drug = code(line)?;
            let previous = number(&line["sold"])?;
            sold.push(previous);
            let Some(qty) = selected.remove(drug) else {
                continue;
            };
            if qty > number(&line["prescribed"])? - previous {
                return Err(invalid(drug, "SALE_QUANTITY"));
            }
            let revision = line["catalog_revision"]
                .as_i64()
                .ok_or_else(|| invalid(drug, "STOCK_UNVERIFIED"))?;
            let price = line["price"]
                .as_i64()
                .ok_or_else(|| invalid(drug, "SALE_PRICE_MISSING"))?;
            let subtotal = Money::from_dong(price)
                .checked_mul(qty)
                .map_err(|_| invalid(drug, "SALE_PRICE_INVALID"))?;
            gross = gross
                .checked_add(subtotal)
                .map_err(|_| invalid(drug, "SALE_PRICE_INVALID"))?;
            picks.push((drug.to_owned(), qty, revision));
            lines.push(
                json!({"drug_code":drug,"quantity":qty,"price":price,"subtotal":subtotal.dong()}),
            );
        }
        if let Some((drug, _)) = selected.first_key_value() {
            return Err(invalid(drug, "SALE_LINE_INVALID"));
        }
        // Re-read authoritative FEFO balances after waiting on every K14 lock.
        // The availability value used by the browsing UI never authorizes sale.
        let plan = self.sale_stock(&picks).await?;
        for (line, (drug, _, _)) in lines.iter_mut().zip(&picks) {
            let planned = &plan[drug];
            for key in ["name", "unit", "lots"] {
                line[key] = planned[key].clone()
            }
        }
        order["lines"] = json!(lines);
        order["gross"] = json!(gross.dong());
        let encoded = serde_json::to_vec(&(&order, &plan, sold)).map_err(|_| Error::BillCheck)?;
        let cart_hash = Sha256::digest(encoded).to_vec();
        let approved=self.tx.query_opt(
            "SELECT id,amount FROM v2.drug_discounts WHERE visit_id=$1 AND cart_hash=$2 ORDER BY id DESC LIMIT 1",
            &[&id,&cart_hash]).await?;
        let discount_id = approved.as_ref().map(|r| r.get(0));
        let discount = approved.map_or(0, |r| r.get::<_, i64>(1));
        let total = gross
            .checked_sub(Money::from_dong(discount))
            .map_err(|_| Error::BillCheck)?
            .dong();
        let mut offset = 0;
        for line in &mut lines {
            let n = number(&line["subtotal"])?;
            line["net"] = json!(share(total, gross.dong(), offset, n)?);
            offset += n; // share verified this prefix does not exceed gross
        }
        order["lines"] = json!(lines);
        order["discount"] = json!(discount);
        order["total"] = json!(total);
        let mac = preview_mac(self.user.id, &cart_hash, discount_id)?;
        Ok(Quote {
            data: order,
            cart_hash,
            plan,
            discount_id,
            mac,
        })
    }

    pub(super) async fn discount_sale(&self, d: Discount) -> Result<Value> {
        let reason = reason(d.reason)?;
        let q = self.sale_quote(d.visit_id, d.items).await?;
        q.verify(&d.preview_token)?;
        let gross = number(&q.data["gross"])?;
        if !(0..=gross).contains(&d.amount) {
            return Err(Error::BillAmount);
        }
        // The amounts below are bounded by gross; retain any earlier decisions.
        let after = gross - d.amount;
        let mut lines = q.data["lines"].clone();
        for line in lines.as_array_mut().ok_or(Error::BillCheck)? {
            line.as_object_mut().ok_or(Error::BillCheck)?.remove("net");
        }
        let id:i64=self.tx.query_one(
            "INSERT INTO v2.drug_discounts(visit_id,cart_hash,lines,gross,amount,actor_id,reason)
             VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING id",
             &[&d.visit_id,&q.cart_hash,&lines,&gross,&d.amount,&self.user.id,&reason]).await?.get(0);
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,visit_id,drug_discount_id,
                     amount_before,amount_after,billing_reason)
             VALUES($1,'sale.discount',$2,$3,$4,$5,$6)",
                &[
                    &self.user.id,
                    &d.visit_id,
                    &id,
                    &number(&q.data["total"])?,
                    &after,
                    &reason,
                ],
            )
            .await?;
        Ok(json!({"discount_id":id}))
    }

    pub(super) async fn pay_sale(&self, p: Pay) -> Result<Value> {
        let q = self.sale_quote(p.visit_id, p.items).await?;
        q.verify(&p.preview_token)?;
        let d = &q.data;
        if p.amount != number(&d["total"])? {
            return Err(Error::BillFullAmount);
        }
        payment(&p.method, p.transaction_code.as_deref(), p.amount)?;
        let sale_id:i64=self.tx.query_one(
            "INSERT INTO v2.drug_sales(visit_id,patient_id,patient_name,patient_code,rx_version,exam_revision,
                price_version,cart_hash,discount_id,lines,gross,discount,total,actor_id,seller,method,transaction_code)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17) RETURNING id",
            &[&p.visit_id,&number(&d["patient_id"])?,&d["patient_name"].as_str(),&d["patient_code"].as_str(),
            &number(&d["rx_version"])?,&number(&d["exam_revision"])?,&number(&d["price_version"])?,
            &q.cart_hash,&q.discount_id,&d["lines"],&number(&d["gross"])?,&number(&d["discount"])?,
            &p.amount,&self.user.id,&self.user.display_name,&p.method,&p.transaction_code]).await?.get(0);
        if let Some(raw) = p.transaction_code {
            crate::transfer::claim(&self.tx, &raw, "drug_sale", sale_id).await?;
        }
        self.issue_sale_stock(sale_id, &q.plan).await?;
        self.tx.execute("INSERT INTO v2.audit_log(actor_id,action,visit_id,drug_sale_id,drug_discount_id,amount_before,amount_after)
            VALUES($1,'sale.pay',$2,$3,$4,0,$5)",&[&self.user.id,&p.visit_id,&sale_id,&q.discount_id,&p.amount]).await?;
        Ok(json!({"sale_id":sale_id}))
    }
}
