//! K25: a company pays for admissions, not the live package or a second
//! individual service bill. All writes use the normal actor/key transaction.
use super::{Error, Permission, Result, Session, page, page_size};
use domain::{Money, billing::receipt_text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const AMOUNT: Error = Error::GroupExam("GROUP_AMOUNT");
const STATE: Error = Error::GroupExam("GROUP_STATE");

#[derive(Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Balance {
    company_id: Option<i64>,
    contract_id: Option<i64>,
    batch_id: Option<i64>,
    after: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pay {
    batch_id: i64,
    version: i64,
    amount: i64,
    method: String,
    transaction_code: Option<String>,
    note: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Adjust {
    batch_id: i64,
    version: i64,
    original_id: i64,
    kind: String,
    amount: i64,
    method: Option<String>,
    transaction_code: Option<String>,
    reason: String,
}

struct Posting {
    batch: i64,
    version: i64,
    original: Option<i64>,
    kind: &'static str,
    amount: i64,
    method: Option<String>,
    code: Option<String>,
    note: Option<String>,
}

struct Ledger {
    due: i64,
    paid: i64,
    remaining: i64,
    collected: i64,
    refunded: i64,
    cancelled: i64,
    version: i64,
    admitted_count: i64,
    items: Vec<Value>,
}

// One statement snapshot for roll-up, page, and version, even under concurrent
// admissions or postings. Aggregate independent relations BEFORE combining them.
// PostgreSQL sum(bigint) is exact: parse text as i64 so overflow is a validation
// error, not a truncated value or a driver exception. No machine-local date.
const BALANCE: &str = r#"
WITH batches AS (
    SELECT b.id FROM v2.ksk_batches b JOIN v2.ksk_contracts c ON c.id=b.contract_id
    WHERE ($1::bigint IS NULL OR c.company_id=$1)
      AND ($2::bigint IS NULL OR c.id=$2) AND ($3::bigint IS NULL OR b.id=$3)
), admissions AS (
    SELECT count(*) admitted,coalesce(sum(amount),0)::text due
    FROM v2.ksk_members m JOIN batches b ON b.id=m.batch_id WHERE m.visit_id IS NOT NULL
), movements AS (
    SELECT count(*) posted,
      coalesce(sum(amount) FILTER(WHERE kind='pay'),0)::text collected,
      coalesce(sum(amount) FILTER(WHERE kind='refund'),0)::text refunded,
      coalesce(sum(amount) FILTER(WHERE kind='cancel'),0)::text cancelled
    FROM v2.ksk_postings p JOIN batches b ON b.id=p.batch_id
), receipts AS (
    SELECT p.*,
      CASE WHEN p.kind='pay' THEN p.amount-(SELECT coalesce(sum(r.amount),0)
        FROM v2.ksk_postings r WHERE r.original_id=p.id) ELSE 0 END refundable
    FROM v2.ksk_postings p JOIN batches b ON b.id=p.batch_id
    WHERE ($4::bigint IS NULL OR p.id<$4) ORDER BY p.id DESC LIMIT $5
)
SELECT a.*,m.*,EXISTS(SELECT FROM batches) has_batch,
       coalesce((SELECT jsonb_agg(r ORDER BY r.id DESC) FROM receipts r),'[]') items
FROM admissions a CROSS JOIN movements m
"#;

impl Session<'_> {
    async fn ksk_ledger(&self, x: &Balance, take: i64) -> Result<Ledger> {
        let row = self
            .tx
            .query_one(
                BALANCE,
                &[&x.company_id, &x.contract_id, &x.batch_id, &x.after, &take],
            )
            .await?;
        if x.batch_id.is_some() && !row.get::<_, bool>("has_batch") {
            return Err(Error::GroupExam("GROUP_NOT_FOUND"));
        }
        let money = |name: &str| -> Result<Money> {
            row.get::<_, &str>(name)
                .parse::<i64>()
                .map(Money::from_dong)
                .map_err(|_| AMOUNT)
        };
        let due = money("due")?;
        let collected = money("collected")?;
        let refunded = money("refunded")?;
        let cancelled = money("cancelled")?;
        let paid = collected
            .checked_sub(refunded)
            .and_then(|p| p.checked_sub(cancelled))
            .map_err(|_| AMOUNT)?;
        let remaining = due.checked_sub(paid).map_err(|_| AMOUNT)?;
        if paid.dong() < 0 || remaining.dong() < 0 {
            return Err(Error::BillCheck);
        }
        let admitted_count: i64 = row.get("admitted");
        // Admissions and postings are append-only; unlike 'remaining', this
        // token changes even when a refund brings the balance back to itself.
        let version = admitted_count
            .checked_add(row.get("posted"))
            .ok_or(AMOUNT)?;
        let Value::Array(items) = row.get("items") else {
            return Err(Error::Unavailable);
        };
        Ok(Ledger {
            due: due.dong(),
            paid: paid.dong(),
            remaining: remaining.dong(),
            collected: collected.dong(),
            refunded: refunded.dong(),
            cancelled: cancelled.dong(),
            version,
            admitted_count,
            items,
        })
    }

    pub(super) async fn ksk_balance(&self, x: Balance) -> Result<Value> {
        self.require(Permission::GroupFinance)?;
        let limit = page_size(x.limit)?;
        if [x.company_id, x.contract_id, x.batch_id, x.after]
            .into_iter()
            .flatten()
            .any(|id| id <= 0)
        {
            return Err(Error::GroupExam("GROUP_NOT_FOUND"));
        }
        let s = self.ksk_ledger(&x, limit + 1).await?;
        let mut result = json!({"due":s.due,"paid":s.paid,"remaining":s.remaining,
            "collected":s.collected,"refunded":s.refunded,"cancelled":s.cancelled,
            "version":s.version,"admitted_count":s.admitted_count});
        let entries = page(s.items, limit, "id");
        result["items"] = entries["items"].clone();
        result["next"] = entries["next"].clone();
        Ok(result)
    }

    pub(super) async fn ksk_pay(&self, x: Pay) -> Result<Value> {
        self.require(Permission::GroupCollect)?;
        let note = x.note.filter(|v| !v.trim().is_empty());
        if note.as_ref().is_some_and(|v| !receipt_text(v, 500)) {
            return Err(Error::GroupExam("note"));
        }
        self.ksk_post(Posting {
            batch: x.batch_id,
            version: x.version,
            original: None,
            kind: "pay",
            amount: x.amount,
            method: Some(x.method),
            code: x.transaction_code,
            note,
        })
        .await
    }

    pub(super) async fn ksk_adjust(&self, x: Adjust) -> Result<Value> {
        self.require(Permission::GroupAdjust)?;
        if !receipt_text(&x.reason, 500) {
            return Err(Error::BillReason);
        }
        let kind = match x.kind.as_str() {
            "refund" => "refund",
            "cancel" => "cancel",
            _ => return Err(Error::GroupExam("kind")),
        };
        self.ksk_post(Posting {
            batch: x.batch_id,
            version: x.version,
            original: Some(x.original_id),
            kind,
            amount: x.amount,
            method: x.method,
            code: x.transaction_code,
            note: Some(x.reason),
        })
        .await
    }

    async fn ksk_post(&self, x: Posting) -> Result<Value> {
        if x.amount <= 0 {
            return Err(AMOUNT);
        }
        match (x.kind, x.method.as_deref(), x.code.as_deref()) {
            ("cancel", None, None) | ("pay" | "refund", Some("cash"), None) => (),
            ("pay" | "refund", Some("transfer"), Some(code)) => crate::transfer::validate(code)?,
            _ => return Err(Error::BillTransaction),
        }
        // The shared K16 ledger gate must precede the same batch lock that
        // intake and print use; re-read under READ COMMITTED *after* waiting.
        self.enter_ledger().await?;
        self.tx
            .query_opt(
                "SELECT id FROM v2.ksk_batches WHERE id=$1 FOR UPDATE",
                &[&x.batch],
            )
            .await?
            .ok_or(Error::GroupExam("GROUP_NOT_FOUND"))?;
        let scope = Balance {
            batch_id: Some(x.batch),
            ..Balance::default()
        };
        let s = self.ksk_ledger(&scope, 0).await?;
        if x.version != s.version {
            return Err(Error::Stale);
        }
        let (action, after) = if let Some(original) = x.original {
            let receipt = self
                .tx
                .query_opt(
                    "SELECT p.amount,p.amount-(SELECT coalesce(sum(r.amount),0)::bigint
                     FROM v2.ksk_postings r WHERE r.original_id=p.id) refundable
                 FROM v2.ksk_postings p WHERE p.batch_id=$1 AND p.id=$2 AND p.kind='pay'",
                    &[&x.batch, &original],
                )
                .await?
                .ok_or(STATE)?;
            let refundable: i64 = receipt.get("refundable");
            if x.amount > refundable
                || (x.kind == "cancel" && x.amount != receipt.get::<_, i64>("amount"))
            {
                return Err(AMOUNT);
            }
            let action = if x.kind == "cancel" {
                "ksk.cancel"
            } else {
                "ksk.refund"
            };
            (
                action,
                s.paid
                    .checked_sub(x.amount)
                    .filter(|n| *n >= 0)
                    .ok_or(AMOUNT)?,
            )
        } else {
            if x.amount > s.remaining || s.collected.checked_add(x.amount).is_none() {
                return Err(AMOUNT);
            }
            ("ksk.pay", s.paid.checked_add(x.amount).ok_or(AMOUNT)?)
        };
        let id:i64=self.tx.query_opt(
            "INSERT INTO v2.ksk_postings(batch_id,kind,original_id,amount,method,transaction_code,
               note,actor_id,actor_name,due,paid_before,paid_after,company_name,contract_number,batch_name)
             SELECT b.id,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,o.name,c.number,b.name
             FROM v2.ksk_batches b JOIN v2.ksk_contracts c ON c.id=b.contract_id
             JOIN v2.ksk_companies o ON o.id=c.company_id
             WHERE b.id=$1 AND c.status IN ('active','closed') RETURNING id",
            &[&x.batch,&x.kind,&x.original,&x.amount,&x.method,&x.code,&x.note,&self.user.id,
              &self.user.display_name,&s.due,&s.paid,&after]).await?.ok_or(STATE)?.get(0);
        if let Some(code) = x.code {
            let source = if x.original.is_some() {
                "ksk_refund"
            } else {
                "ksk_payment"
            };
            crate::transfer::claim(&self.tx, &code, source, id).await?;
        }
        // The FK links to the immutable receipt, including the reason, without
        // logging a transaction code or unconstrained free text.
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,ksk_posting_id,amount_before,amount_after)
             VALUES($1,$2,$3,$4,$5)",&[&self.user.id,&action,&id,&s.paid,&after]).await?;
        let version = s.version.checked_add(1).ok_or(AMOUNT)?;
        Ok(
            json!({"id":id,"batch_id":x.batch,"kind":x.kind,"amount":x.amount,
            "due":s.due,"paid":after,"remaining":s.due-after,"version":version}),
        )
    }
}
