//! K24: versioned per-drug policy and read-only reconciliation of the
//! controlled subledger. K14/K15 remain the only stock writers.
use super::*;
use domain::{
    billing::receipt_text,
    clinic::{clean, date},
    drugs::drug_key,
};
use time::Date;

const GROUPS: &[&str] = &[
    "narcotic",
    "psychotropic",
    "precursor",
    "radioactive",
    "combination_narcotic",
    "combination_psychotropic",
    "combination_precursor",
    "toxic",
    "restricted",
];

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    drug_code: String,
    group_code: String,
    // Missing and explicit null must not be interchangeable when a manager
    // confirms a changed formulation. Null intentionally keeps issue blocked.
    #[serde(deserialize_with = "explicit_limit")]
    max_quantity: Option<i64>,
    version: i64,
    catalog_revision: i64,
    identity_token: Option<String>,
    #[serde(default)]
    confirm_identity: bool,
    reason: String,
}

fn explicit_limit<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<i64>, D::Error> {
    Option::deserialize(d)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Query {
    Catalog {
        q: Option<String>,
        offset: Option<i64>,
        limit: Option<i64>,
    },
    Ledger(Filter),
    Balance(Filter),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    drug_code: String,
    lot_id: Option<i64>,
    from: Option<String>,
    to: Option<String>,
    offset: Option<i64>,
    limit: Option<i64>,
}

fn field(v: &str, name: &'static str, size: usize) -> Result<String> {
    let value = clean(v);
    if !receipt_text(&value, size) {
        return Err(Error::StockInvalid(name));
    }
    Ok(value)
}

fn pagination(offset: Option<i64>, limit: Option<i64>) -> Result<(i64, i64)> {
    let offset = offset.unwrap_or(0);
    let limit = limit.unwrap_or(25);
    if !(0..=1_000_000).contains(&offset) || !(1..=100).contains(&limit) {
        return Err(Error::StockInvalid("page"));
    }
    Ok((offset, limit))
}

fn page(rows: Vec<tokio_postgres::Row>, offset: i64, limit: i64) -> Value {
    let next = (rows.len() > limit as usize).then_some(offset + limit);
    let items: Vec<Value> = rows
        .into_iter()
        .take(limit as usize)
        .map(|r| r.get(0))
        .collect();
    json!({"items":items,"next_offset":next})
}

fn bound(input: Option<&str>, name: &'static str) -> Result<Option<Date>> {
    input
        .map(|s| {
            date(s)
                .filter(|d| (1900..=9999).contains(&d.year()))
                .ok_or(Error::StockInvalid(name))
        })
        .transpose()
}

impl Session<'_> {
    /// Called under the same drug lock used for FEFO and stock writes. Even
    /// unknown policies do not turn a classified drug into ordinary stock.
    pub(in crate::clinic) async fn check_controlled_issue(
        &self,
        drug_code: &str,
        quantity: i64,
    ) -> Result<()> {
        let status: Option<String> = self
            .tx
            .query_one(
                "SELECT v2.controlled_issue_status($1,$2)",
                &[&drug_code, &quantity],
            )
            .await?
            .try_get(0)?;
        match status.as_deref() {
            None => Ok(()),
            Some("CONTROLLED_UNCONFIGURED") => Err(Error::ControlledUnconfigured),
            Some("CONTROLLED_LIMIT") => Err(Error::ControlledLimit),
            Some("CONTROLLED_RECONFIRM") => Err(Error::ControlledReconfirm),
            _ => Err(Error::Unavailable),
        }
    }

    /// Used before inserting a lot or receipt. Corrections to existing
    /// K14 lots do not create a new physical identity and remain available.
    pub(in crate::clinic) async fn check_controlled_receipt(&self, drug_code: &str) -> Result<()> {
        let pending: bool = self
            .tx
            .query_one(
                "SELECT v2.controlled_reconfirmation_required($1)",
                &[&drug_code],
            )
            .await?
            .get(0);
        if pending {
            return Err(Error::ControlledReconfirm);
        }
        Ok(())
    }

    pub(super) async fn change_controlled_policy(&self, p: Policy) -> Result<Value> {
        self.require(Permission::StockApprove)?;
        let code = field(&p.drug_code, "drug_code", 64)?;
        let reason = field(&p.reason, "reason", 500)?;
        if !GROUPS.contains(&p.group_code.as_str()) {
            return Err(Error::StockInvalid("group_code"));
        }
        if p.max_quantity.is_some_and(|n| n <= 0) {
            return Err(Error::StockInvalid("max_quantity"));
        }
        // K8 import and all K14/K15 writers serialize on the same drug.
        let revision: i64 = self
            .tx
            .query_opt(
                "SELECT revision FROM v2.drugs WHERE code=$1 FOR NO KEY UPDATE",
                &[&code],
            )
            .await?
            .ok_or(Error::StockInvalid("drug_code"))?
            .get(0);
        if p.catalog_revision != revision {
            return Err(Error::StockStale);
        }
        self.guard_controlled().await?;
        let current = self
            .tx
            .query_one(
                "SELECT i.image,v2.controlled_reconfirmation_required($1),
                    encode(sha256(convert_to(i.image::text,'UTF8')),'hex')
             FROM (SELECT v2.controlled_identity($1) AS image) i",
                &[&code],
            )
            .await?;
        let identity: Value = current.try_get(0)?;
        let pending: bool = current.try_get(1)?;
        let token: &str = current.try_get(2)?;
        if p.identity_token.as_deref().is_some_and(|v| v != token)
            || (p.confirm_identity && p.identity_token.is_none())
        {
            return Err(Error::StockStale);
        }
        let previous = self.tx.query_opt(
            "SELECT version,group_code,max_quantity,COALESCE(v2.controlled_same_identity(identity_snapshot,$2),false)
             FROM v2.controlled_policies WHERE drug_code=$1 ORDER BY version DESC LIMIT 1",
            &[&code,&identity],
        ).await?;
        let version = previous.as_ref().map_or(0, |row| row.get::<_, i64>(0));
        if p.version != version || (p.confirm_identity && !pending) {
            return Err(Error::StockStale);
        }
        if pending && !p.confirm_identity {
            return Err(Error::ControlledReconfirm);
        }
        if identity["verified"] != true {
            return Err(Error::StockUnverified);
        }
        let has_unit = identity["stock_unit"].is_string();
        if pending && has_unit && previous.as_ref().is_some_and(|row| !row.get::<_, bool>(3)) {
            return Err(Error::ControlledIdentityInStock);
        }
        if p.max_quantity.is_some() && !has_unit {
            return Err(Error::StockInvalid("unit"));
        }
        let same = !pending
            && previous.as_ref().is_some_and(|row| {
                row.get::<_, &str>(1) == p.group_code
                    && row.get::<_, Option<i64>>(2) == p.max_quantity
            });
        let version = if same {
            version
        } else {
            let next = version.checked_add(1).ok_or(Error::Unavailable)?;
            self.tx.execute(
                "INSERT INTO v2.controlled_policies(drug_code,version,group_code,max_quantity,reason,
                    actor_id,catalog_revision,identity_snapshot,reconfirmed)
                 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)",
                &[&code,&next,&p.group_code,&p.max_quantity,&reason,&self.user.id,&revision,&identity,&pending],
            ).await?;
            let action = if pending {
                "controlled.policy_reconfirm"
            } else {
                "controlled.policy"
            };
            self.log_clinic(action, None, None).await?;
            next
        };
        Ok(
            json!({"drug_code":code,"version":version,"catalog_revision":revision,
            "group_code":p.group_code,"max_quantity":p.max_quantity,
            "status":if p.max_quantity.is_some() {"configured"} else {"unconfigured"}}),
        )
    }

    pub async fn controlled_stock(&self, query: Query) -> Result<Value> {
        self.require(Permission::StockRead)?;
        match query {
            Query::Catalog { q, offset, limit } => {
                let (offset, limit) = pagination(offset, limit)?;
                let q = clean(q.as_deref().unwrap_or(""));
                if q.chars().count() > 120 || q.chars().any(char::is_control) {
                    return Err(Error::StockInvalid("q"));
                }
                let q = drug_key(&q);
                let rows = self.tx.query(
                    "SELECT to_jsonb(r) FROM (
                        SELECT d.code AS drug_code,d.name,u.unit,p.group_code,p.max_quantity,
                        COALESCE(p.version,0) AS version,d.revision AS catalog_revision,
                        state.image AS current_identity,p.identity_snapshot AS locked_identity,
                        encode(sha256(convert_to(state.image::text,'UTF8')),'hex') AS identity_token,
                        CASE WHEN p.version IS NULL THEN 'ordinary'
                             WHEN state.pending THEN 'reconfirmation_required'
                             WHEN p.max_quantity IS NULL THEN 'unconfigured' ELSE 'configured' END AS status,
                        CASE WHEN e.reason='legacy_binding' THEN
                                'Phân loại cũ chưa có định danh khóa; cần xác nhận lại từ bản chụp lúc nâng cấp.'
                             WHEN state.pending THEN
                                'Định danh chế phẩm đã thay đổi hoặc chưa xác minh; phải xác nhận lại kể cả khi đã sửa về giá trị cũ.' END AS block_reason
                        FROM v2.drugs d LEFT JOIN v2.stock_units u ON u.drug_code=d.code
                        LEFT JOIN LATERAL (SELECT version,group_code,max_quantity,identity_snapshot FROM v2.controlled_policies
                            WHERE drug_code=d.code ORDER BY version DESC LIMIT 1) p ON true
                        LEFT JOIN v2.controlled_identity_events e ON (e.drug_code,e.policy_version)=(d.code,p.version)
                        CROSS JOIN LATERAL (SELECT v2.controlled_reconfirmation_required(d.code) AS pending,
                            v2.controlled_identity(d.code) AS image) state
                        WHERE ($1='' OR strpos(d.name_key,$1)>0 OR strpos(lower(d.code),$1)>0)
                        ORDER BY d.code LIMIT $2 OFFSET $3
                    ) r",
                    &[&q,&(limit+1),&offset],
                ).await?;
                Ok(page(rows, offset, limit))
            }
            Query::Ledger(f) => self.controlled_ledger(f).await,
            Query::Balance(f) => self.controlled_balance(f).await,
        }
    }

    async fn controlled_ledger(&self, f: Filter) -> Result<Value> {
        let (offset, limit) = pagination(f.offset, f.limit)?;
        let code = field(&f.drug_code, "drug_code", 64)?;
        let from = bound(f.from.as_deref(), "from")?;
        let to = bound(f.to.as_deref(), "to")?;
        if from.zip(to).is_some_and(|(a, b)| a > b) || f.lot_id.is_some_and(|id| id <= 0) {
            return Err(Error::StockInvalid("period"));
        }
        let row = self.tx.query_one(
            "WITH bounds AS (
                SELECT ($3::date::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh') AS since,
                    (($4::date+1)::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh') AS until
            ), summary AS (
                SELECT
                    COALESCE(sum(k.delta) FILTER (WHERE k.created_at < b.since),0) AS opening,
                    COALESCE(sum(k.delta) FILTER (WHERE (b.since IS NULL OR k.created_at >= b.since)
                        AND k.kind='opening'),0) AS opening_recorded,
                    COALESCE(sum(k.delta) FILTER (WHERE (b.since IS NULL OR k.created_at >= b.since)
                        AND k.kind<>'opening' AND k.delta>0),0) AS inbound,
                    COALESCE(-sum(k.delta) FILTER (WHERE (b.since IS NULL OR k.created_at >= b.since)
                        AND k.delta<0),0) AS outbound,
                    COALESCE(sum(k.delta),0) AS closing
                FROM v2.controlled_ledger k CROSS JOIN bounds b
                WHERE k.drug_code=$1 AND ($2::bigint IS NULL OR k.lot_id=$2)
                    AND (b.until IS NULL OR k.created_at < b.until)
            ), rows_out AS (
                SELECT k.id,k.drug_code,k.lot_id,l.lot_number,l.expires_on,u.unit,
                    k.policy_version,p.catalog_revision,p.identity_snapshot AS locked_identity,
                    k.kind,k.prior_balance,k.delta,k.balance,k.actor_id,
                    a.display_name AS actor,k.created_at AS occurred_at,
                    e.document_id,d.document,COALESCE(d.source,
                        CASE WHEN k.kind='opening' THEN 'Tồn tại lúc phân loại'
                             WHEN si.sale_id IS NOT NULL THEN 'Cấp phát K15'
                             ELSE 'Chứng từ kho K14' END) AS source,
                    COALESCE(d.reason,CASE WHEN k.kind='opening' THEN p.reason
                        WHEN k.kind='receive' THEN 'Nhập theo chứng từ'
                        WHEN si.sale_id IS NOT NULL THEN 'Cấp phát theo đơn'
                        WHEN k.kind='issue' THEN 'Xuất kho theo chứng từ' END) AS reason,
                    e.original_id,orig.id AS original_ledger_id,
                    si.sale_id,s.visit_id AS prescription_id,s.rx_version AS prescription_version
                FROM v2.controlled_ledger k JOIN v2.stock_lots l ON l.id=k.lot_id
                JOIN v2.stock_units u ON u.drug_code=k.drug_code
                JOIN v2.users a ON a.id=k.actor_id
                JOIN v2.controlled_policies p ON (p.drug_code,p.version)=(k.drug_code,k.policy_version)
                LEFT JOIN v2.stock_entries e ON e.id=k.entry_id
                LEFT JOIN v2.stock_documents d ON d.id=e.document_id
                LEFT JOIN v2.controlled_ledger orig ON orig.entry_id=e.original_id
                LEFT JOIN v2.stock_sale_issues si ON si.document_id=d.id
                LEFT JOIN v2.drug_sales s ON s.id=si.sale_id CROSS JOIN bounds b
                WHERE k.drug_code=$1 AND ($2::bigint IS NULL OR k.lot_id=$2)
                    AND (b.since IS NULL OR k.created_at >= b.since)
                    AND (b.until IS NULL OR k.created_at < b.until)
                ORDER BY k.created_at DESC,k.id DESC LIMIT $5 OFFSET $6
            ) SELECT COALESCE((SELECT jsonb_agg(row_to_json(r) ORDER BY r.occurred_at DESC,r.id DESC)
                      FROM rows_out r),'[]'::jsonb),
                    jsonb_build_object('opening',opening::text,'opening_recorded',opening_recorded::text,
                        'inbound',inbound::text,'outbound',outbound::text,'closing',closing::text)
                 FROM summary",
            &[&code,&f.lot_id,&from,&to,&(limit+1),&offset],
        ).await?;
        let mut items: Vec<Value> = row
            .get::<_, Value>(0)
            .as_array()
            .cloned()
            .ok_or(Error::Unavailable)?;
        let next = (items.len() > limit as usize).then_some(offset + limit);
        items.truncate(limit as usize);
        Ok(json!({"items":items,"next_offset":next,"summary":row.get::<_,Value>(1)}))
    }

    async fn controlled_balance(&self, f: Filter) -> Result<Value> {
        let (offset, limit) = pagination(f.offset, f.limit)?;
        let code = field(&f.drug_code, "drug_code", 64)?;
        if f.lot_id.is_some_and(|id| id <= 0) || f.from.is_some() || f.to.is_some() {
            return Err(Error::StockInvalid("lot_id"));
        }
        // One MVCC snapshot covers both independent calculations. A lot with
        // missing controlled entries is visible as a discrepancy, not as zero.
        let rows = self
            .tx
            .query(
                "SELECT to_jsonb(r) FROM (
                SELECT l.id AS lot_id,l.lot_number,l.expires_on,u.unit,
                  s.balance,k.ledger_balance,(s.balance=k.ledger_balance) IS TRUE AS matches
                FROM v2.stock_lots l JOIN v2.stock_units u ON u.drug_code=l.drug_code
                LEFT JOIN LATERAL (SELECT balance FROM v2.stock_entries
                    WHERE lot_id=l.id ORDER BY id DESC LIMIT 1) s ON true
                LEFT JOIN LATERAL (SELECT sum(delta)::bigint AS ledger_balance
                    FROM v2.controlled_ledger WHERE lot_id=l.id) k ON true
                WHERE l.drug_code=$1 AND ($2::bigint IS NULL OR l.id=$2)
                  AND EXISTS(SELECT 1 FROM v2.controlled_policies WHERE drug_code=l.drug_code)
                ORDER BY l.expires_on,l.id LIMIT $3 OFFSET $4
            ) r",
                &[&code, &f.lot_id, &(limit + 1), &offset],
            )
            .await?;
        Ok(page(rows, offset, limit))
    }
}
