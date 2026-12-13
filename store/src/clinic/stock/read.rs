//! Single-statement projections. Only the availability projection can be
//! called from reception or by a doctor; do not include lot/actor metadata.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    q: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lots {
    drug_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    drug_code: Option<String>,
    lot_number: Option<String>,
    from: Option<String>,
    to: Option<String>,
    kind: Option<String>,
    before: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requests {
    before: Option<i64>,
}

fn filter(input: Option<String>, field: &'static str, max: usize) -> Result<Option<String>> {
    input.map(|v| text(&v, field, max)).transpose()
}

fn values(rows: Vec<tokio_postgres::Row>) -> Vec<Value> {
    rows.into_iter().map(|row| row.get(0)).collect()
}

impl Session<'_> {
    pub async fn available(&self, params: Search) -> Result<Value> {
        self.require(Permission::StockAvailable)?;
        let q = drug_key(params.q.as_deref().unwrap_or(""));
        if q.len() > 1024 {
            return Err(Error::StockInvalid("q"));
        }
        let rows = self.tx.query(
            "SELECT to_jsonb(r) FROM (
             SELECT d.code AS drug_code,d.name,d.strength,d.revision AS catalog_revision,u.unit,
                 COALESCE((SELECT sum(e.balance)::bigint FROM v2.stock_lots l
                     CROSS JOIN LATERAL (SELECT balance FROM v2.stock_entries
                         WHERE lot_id=l.id ORDER BY id DESC LIMIT 1) e
                     WHERE l.drug_code=d.code AND l.expires_on >=
                         (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date),0) AS available
             FROM v2.drugs d LEFT JOIN v2.stock_units u ON u.drug_code=d.code
             WHERE strpos(lower(d.code),$1)>0 OR strpos(d.name_key,$1)>0
                 OR EXISTS(SELECT FROM v2.drug_ingredients i WHERE i.drug_code=d.code AND strpos(i.name_key,$1)>0)
             ORDER BY d.code) r",
            &[&q]).await?;
        Ok(json!({"items":values(rows)}))
    }

    pub async fn lots(&self, params: Lots, alerts_only: bool) -> Result<Value> {
        self.require(Permission::StockRead)?;
        let code = filter(params.drug_code, "drug_code", 64)?;
        let sql = format!(
            "SELECT to_jsonb(r) FROM ({LOTS}) r
             WHERE NOT $2 OR (r.balance>0 AND r.days_left<=90)
             ORDER BY r.expires_on,r.received_on,r.lot_id"
        );
        let rows = self.tx.query(&sql, &[&code, &alerts_only]).await?;
        Ok(json!({"items":values(rows)}))
    }

    pub async fn ledger(&self, params: Ledger) -> Result<Value> {
        self.require(Permission::StockRead)?;
        let code = filter(params.drug_code, "drug_code", 64)?;
        let lot = filter(params.lot_number, "lot_number", 64)?;
        let from = params.from.map(|s| day(&s, "from")).transpose()?;
        let to = params.to.map(|s| day(&s, "to")).transpose()?;
        if matches!((from,to),(Some(a),Some(b)) if a>b) {
            return Err(Error::StockInvalid("to"));
        }
        if !matches!(
            params.kind.as_deref(),
            None | Some("receive" | "issue" | "dispose" | "adjust" | "reverse")
        ) {
            return Err(Error::StockInvalid("kind"));
        }
        let rows = self
            .tx
            .query(
                "SELECT to_jsonb(r) FROM (
             SELECT e.id,e.lot_id,e.drug_code,d.name,u.unit,l.lot_number,l.expires_on,d.kind,
                    e.delta,e.balance,d.document,d.actor_id,a.display_name AS actor,e.created_at,
                    d.source,d.received_on,d.pack_unit,d.pack_count,d.units_per_pack,
                    d.reason,e.original_id,m.display_name AS approved_by,s.sale_id
             FROM v2.stock_entries e JOIN v2.stock_documents d ON d.id=e.document_id
             JOIN v2.stock_units u ON u.drug_code=e.drug_code
             JOIN v2.stock_lots l ON l.id=e.lot_id JOIN v2.users a ON a.id=d.actor_id
             LEFT JOIN v2.stock_approvals p ON p.document_id=d.id
             LEFT JOIN v2.users m ON m.id=p.manager_id
             LEFT JOIN v2.stock_sale_issues s ON s.document_id=d.id
             WHERE ($1::text IS NULL OR e.drug_code=$1) AND ($2::text IS NULL OR l.lot_number=$2)
               AND ($3::date IS NULL OR (e.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date >= $3)
               AND ($4::date IS NULL OR (e.created_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::date <= $4)
               AND ($5::text IS NULL OR d.kind=$5) AND ($6::bigint IS NULL OR e.id<$6)
             ORDER BY e.id DESC LIMIT 101) r",
                &[&code, &lot, &from, &to, &params.kind, &params.before],
            )
            .await?;
        Ok(page(values(rows), 100, "id"))
    }

    pub async fn requests(&self, params: Requests) -> Result<Value> {
        self.require(Permission::StockRead)?;
        // Stale requests remain in the immutable documents and audit, but
        // can never be approved and are not actionable queue items.
        let rows=self.tx.query(
            "SELECT to_jsonb(r) FROM (
             SELECT d.id AS request_id,d.lot_id,d.drug_code,d.name,u.unit,l.lot_number,l.expires_on,
                    d.kind,d.delta,e.balance,d.document,d.actor_id,a.display_name AS actor,
                    d.created_at,d.reason,d.original_id
             FROM v2.stock_documents d JOIN v2.stock_lots l ON l.id=d.lot_id
             JOIN v2.stock_units u ON u.drug_code=d.drug_code JOIN v2.users a ON a.id=d.actor_id
             CROSS JOIN LATERAL (SELECT id,balance FROM v2.stock_entries
                 WHERE lot_id=l.id ORDER BY id DESC LIMIT 1) e
             WHERE d.version=e.id AND NOT EXISTS (SELECT FROM v2.stock_approvals WHERE document_id=d.id)
               AND ($1::bigint IS NULL OR d.id<$1)
             ORDER BY d.id DESC LIMIT 101) r", &[&params.before]).await?;
        Ok(page(values(rows), 100, "request_id"))
    }
}
