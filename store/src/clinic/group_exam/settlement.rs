//! K27: one immutable reconciliation per closed K25 contract. A draft is a
//! projection of current source data, not a financial event or payable.
use super::*;
use sha2::{Digest, Sha256};

// All figures come from one SQL statement snapshot. Aggregate admissions and
// postings separately so neither multiple payments nor multiple visits can
// multiply the other side. Never read a live package price or contract.value.
const LOAD: &str = r#"
WITH contract AS (
    SELECT id, company_id, number, status, amount, version FROM v2.ksk_contracts WHERE id=$1
), sealed AS (
    SELECT s.* FROM v2.ksk_contract_settlements s JOIN contract c ON c.id=s.contract_id
), batches AS (
    SELECT b.id FROM v2.ksk_batches b JOIN contract c ON b.contract_id=c.id
    WHERE NOT EXISTS(SELECT FROM sealed)
), counts AS (
    SELECT count(*) planned, count(m.visit_id) admitted,
        count(*) FILTER (WHERE v.status='completed') examined,
        coalesce(sum(m.amount) FILTER (WHERE m.visit_id IS NOT NULL),0)::text AS due
    FROM v2.ksk_members m JOIN batches b ON b.id=m.batch_id
    LEFT JOIN v2.visits v ON (v.id,v.patient_id)=(m.visit_id,m.patient_id)
), amounts AS (
    SELECT count(*) postings, coalesce(max(p.id),0) last_posting,
        coalesce(sum(p.amount) FILTER (WHERE p.kind='pay'),0)::text collected,
        coalesce(sum(p.amount) FILTER (WHERE p.kind='refund'),0)::text refunded,
        coalesce(sum(p.amount) FILTER (WHERE p.kind='cancel'),0)::text cancelled
    FROM v2.ksk_postings p JOIN batches b ON b.id=p.batch_id
)
SELECT c.*, counts.*, amounts.*, s.snapshot, s.source_version, s.actor_id,
    to_char(s.confirmed_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS') confirmed_at
FROM contract c CROSS JOIN counts CROSS JOIN amounts LEFT JOIN sealed s ON s.contract_id=c.id
"#;

struct View {
    closed: bool,
    snapshot: Value,
    source_version: String,
    confirmed_by: Option<i64>,
    confirmed_at: Option<String>,
}

impl View {
    fn json(self, contract_id: i64, can_confirm: bool) -> Value {
        json!({
            "contract_id": contract_id,
            "status": if self.confirmed_by.is_some() { "confirmed" } else { "draft" },
            "can_confirm": can_confirm && self.closed && self.confirmed_by.is_none(),
            "source_version": self.source_version,
            "snapshot": self.snapshot,
            "confirmed_by": self.confirmed_by,
            "confirmed_at": self.confirmed_at,
        })
    }
}

impl Session<'_> {
    async fn ksk_settlement_view(&self, contract_id: i64) -> Result<View> {
        let r = self
            .tx
            .query_opt(LOAD, &[&contract_id])
            .await?
            .ok_or_else(|| invalid(MISSING))?;
        let contract_status = r.get::<_, &str>("status");
        let closed = contract_status == "closed";
        if let Some(snapshot) = r.get("snapshot") {
            return Ok(View {
                closed,
                snapshot,
                source_version: r.get("source_version"),
                confirmed_by: r.get("actor_id"),
                confirmed_at: r.get("confirmed_at"),
            });
        }

        let money = |key| {
            r.get::<_, &str>(key)
                .parse::<i64>()
                .map(Money::from_dong)
                .map_err(|_| invalid(AMOUNT))
        };
        let due = money("due")?;
        let collected = money("collected")?;
        let refunded = money("refunded")?;
        let cancelled = money("cancelled")?;
        let paid = collected
            .checked_sub(refunded)
            .and_then(|x| x.checked_sub(cancelled))
            .map_err(|_| invalid(AMOUNT))?;
        let remaining = due.checked_sub(paid).map_err(|_| invalid(AMOUNT))?;
        if paid.dong() < 0 || remaining.dong() < 0 {
            return Err(Error::BillCheck);
        }

        let snapshot = json!({
            "contract_number": r.get::<_, &str>("number"),
            "company_id": r.get::<_, i64>("company_id"),
            "planned_count": r.get::<_, i64>("planned"),
            "admitted_count": r.get::<_, i64>("admitted"),
            "examined_count": r.get::<_, i64>("examined"),
            "unit_price": r.get::<_, i64>("amount"),
            "due": due.dong(),
            "collected": collected.dong(),
            "refunded": refunded.dong(),
            "cancelled": cancelled.dong(),
            "paid": paid.dong(),
            "remaining": remaining.dong(),
        });
        let stamp = json!([
            "ksk-settlement-v1",
            contract_id,
            contract_status,
            r.get::<_, i64>("version"),
            r.get::<_, i64>("postings"),
            r.get::<_, i64>("last_posting"),
            snapshot
        ]);
        let source_version = hex::encode(Sha256::digest(
            serde_json::to_vec(&stamp).map_err(|_| Error::Unavailable)?,
        ));
        Ok(View {
            closed,
            snapshot,
            source_version,
            confirmed_by: None,
            confirmed_at: None,
        })
    }

    pub(super) async fn ksk_contract_settlement(&self, contract_id: i64) -> Result<Value> {
        self.require(Permission::GroupFinance)?;
        Ok(self.ksk_settlement_view(contract_id).await?.json(
            contract_id,
            Permission::GroupAdjust.allows(&self.user.roles),
        ))
    }

    pub(super) async fn ksk_confirm_settlement(
        &self,
        contract_id: i64,
        source_version: &str,
    ) -> Result<Value> {
        self.require(Permission::GroupAdjust)?;
        if source_version.len() != 64
            || !source_version
                .bytes()
                .all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
        {
            return Err(invalid("source_version"));
        }
        // Same order as K16 close: actor → exclusive ledger fence → source.
        // K25 intake/finance and exam completion start with the shared fence;
        // wait then re-read so the stored figures correspond to the preview.
        self.tx
            .query_one("SELECT pg_advisory_xact_lock(20261212,16)", &[])
            .await?;
        self.tx
            .query_opt(
                "SELECT id FROM v2.ksk_contracts WHERE id=$1 FOR NO KEY UPDATE",
                &[&contract_id],
            )
            .await?
            .ok_or_else(|| invalid(MISSING))?;
        let mut view = self.ksk_settlement_view(contract_id).await?;
        if !view.closed {
            return Err(invalid(STATE));
        }
        if view.source_version != source_version {
            return Err(invalid(STALE));
        }
        if view.confirmed_by.is_some() {
            return Ok(view.json(contract_id, false));
        }
        let audit_action = "ksk.confirm_settlement";
        let row = self.tx.query_one(
            "INSERT INTO v2.ksk_contract_settlements(contract_id,actor_id,source_version,snapshot)
             VALUES($1,$2,$3,$4)
             RETURNING to_char(confirmed_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY HH24:MI:SS')",
            &[&contract_id,&self.user.id,&source_version,&view.snapshot]
        ).await?;
        view.confirmed_at = Some(row.get(0));
        view.confirmed_by = Some(self.user.id);
        let details = json!({"source_version":source_version,"from":"draft","to":"confirmed"});
        self.tx
            .execute(
                "INSERT INTO v2.ksk_events(actor_id,action,entity_id,details) VALUES($1,$2,$3,$4)",
                &[&self.user.id, &audit_action, &contract_id, &details],
            )
            .await?;
        self.log_clinic(audit_action, None, None).await?;
        Ok(view.json(contract_id, false))
    }
}
