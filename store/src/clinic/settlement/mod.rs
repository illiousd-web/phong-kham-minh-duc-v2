//! K16: handovers are evidence, not mutable balances. Readers use one MVCC
//! snapshot with a shared fence; only settlement mutations take the exclusive
//! posting fence. Never lock individual receipts/visits behind the gate.
use super::*;
use domain::{
    Money,
    billing::receipt_text,
    clinic::{clean, date},
};
use time::Date;

mod history;
pub(crate) mod report;
mod workflow;
pub use history::CorrectionQuery;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Day {
    day: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    from: String,
    to: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Handover {
    day: String,
    version: String,
    counted_cash: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Match {
    day: String,
    version: String,
    code_key: String,
    matched: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    day: String,
    version: String,
    handover_id: i64,
    reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Correction {
    day: String,
    version: String,
    original_day: String,
    source: String,
    record_id: i64,
    amount: i64,
    reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    day: String,
    version: String,
    receptionist_id: i64,
    reason: Option<String>,
}

#[derive(Serialize)]
pub enum Command {
    Assign(Assignment),
    Handover(Handover),
    Match(Match),
    Return(Review),
    Close(Review),
    Correct(Correction),
}

impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        match self {
            Self::Assign(_) => ("settlement.assign", Permission::BillManage),
            Self::Handover(_) => ("settlement.handover", Permission::Reception),
            Self::Match(_) => ("settlement.match", Permission::BillRead),
            Self::Return(_) => ("settlement.return", Permission::BillManage),
            Self::Close(_) => ("settlement.close", Permission::BillManage),
            Self::Correct(_) => ("settlement.correct", Permission::BillManage),
        }
    }

    fn target(&self) -> (&str, &str) {
        match self {
            Self::Assign(c) => (&c.day, &c.version),
            Self::Handover(c) => (&c.day, &c.version),
            Self::Match(c) => (&c.day, &c.version),
            Self::Return(c) | Self::Close(c) => (&c.day, &c.version),
            Self::Correct(c) => (&c.day, &c.version),
        }
    }
}

fn parse_day(raw: &str) -> Result<Date> {
    date(raw).ok_or(Error::SettlementDay)
}

fn number(value: &Value) -> Result<i64> {
    value.as_i64().ok_or(Error::SettlementCheck)
}

fn difference(actual: i64, ledger: &Value) -> Result<i64> {
    if actual < 0 {
        return Err(Error::SettlementAmount("counted_cash"));
    }
    Money::from_dong(actual)
        .checked_sub(Money::from_dong(number(&ledger["cash"])?))
        .map(Money::dong)
        .map_err(|_| Error::SettlementAmount("counted_cash"))
}

// Only reconciliation metadata can change between handing over and closing.
// Compare whole postings, not just balances: even offsetting entries or a
// replacement pending bill with the same price invalidate the submission.
fn unchanged(submitted: &Value, ledger: &Value) -> Result<bool> {
    fn evidence(source: &Value) -> Result<Value> {
        let mut value = source.clone();
        let transfers = value["transfers"]
            .as_array_mut()
            .ok_or(Error::SettlementCheck)?;
        // Timestamp ties can reorder rows when a bank status changes.
        transfers.sort_by(|a, b| a["code_key"].as_str().cmp(&b["code_key"].as_str()));
        for row in transfers {
            let object = row.as_object_mut().ok_or(Error::SettlementCheck)?;
            for field in ["matched", "matched_at", "actor_id"] {
                object.remove(field);
            }
        }
        Ok(value)
    }
    Ok(evidence(submitted)? == evidence(ledger)?)
}

// Use a whitelist for the cashier's daily handover. K14 destruction details,
// correction notes, full revenue reports and drill-down are manager-only.
fn cashier_view(day: &mut Value) -> Result<()> {
    day.as_object_mut()
        .ok_or(Error::SettlementCheck)?
        .retain(|key, _| {
            matches!(
                key.as_str(),
                "day"
                    | "server_today"
                    | "version"
                    | "status"
                    | "stale"
                    | "assigned_to"
                    | "assigned_by"
                    | "assigned_at"
                    | "handover_id"
                    | "handover_by"
                    | "handed_at"
                    | "returned_by"
                    | "returned_at"
                    | "closed_by"
                    | "closed_at"
                    | "reason"
                    | "counted_cash"
                    | "cash_difference"
                    | "submitted_cash"
                    | "unmatched"
                    | "pending"
                    | "pending_count"
                    | "pending_unpriced_count"
                    | "cash"
                    | "transfer"
                    | "rows"
                    | "transfers"
                    | "lots"
            )
        });
    day["lots"] = json!([]);
    day["rows"]
        .as_array_mut()
        .ok_or(Error::SettlementCheck)?
        .retain(|r| r["kind"] == "pending");
    Ok(())
}

struct Snapshot {
    ledger: Value,
    info: Value,
}

impl Snapshot {
    fn response(mut self, manager: bool) -> Result<Value> {
        self.ledger
            .as_object_mut()
            .ok_or(Error::SettlementCheck)?
            .extend(self.info.as_object().ok_or(Error::SettlementCheck)?.clone());
        if !manager {
            cashier_view(&mut self.ledger)?;
        }
        Ok(self.ledger)
    }
}

impl Session<'_> {
    fn is_manager(&self) -> bool {
        Permission::BillManage.allows(&self.user.roles)
    }

    async fn settlement_today(&self) -> Result<Date> {
        Ok(self
            .tx
            .query_one(
                "SELECT (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date",
                &[],
            )
            .await?
            .try_get(0)?)
    }

    async fn settlement_read_fence(&self) -> Result<Date> {
        // Posting transactions also take a shared lock. Only a pinned
        // snapshot can safely let them proceed during a multi-day report.
        let isolation: String = self
            .tx
            .query_one("SHOW transaction_isolation", &[])
            .await?
            .try_get(0)?;
        if isolation != "repeatable read" {
            return Err(Error::SettlementCheck);
        }
        self.enter_ledger().await?;
        self.settlement_today().await
    }

    async fn settlement_write_fence(&self) -> Result<Date> {
        // Wait in a separate statement before reading any evidence, including
        // the server day. READ COMMITTED is set by Session::begin.
        self.tx
            .query_one("SELECT pg_advisory_xact_lock(20261212,16)", &[])
            .await?;
        self.settlement_today().await
    }

    // No roster at K15: explicit assignment or the unique cashier of that
    // day. Never expose even today's codes before authorization.
    // A manager with a second reception role may not bypass this on handover.
    async fn sole_cashier(&self, day: Date) -> Result<Option<i64>> {
        Ok(self
            .tx
            .query_one(
                "WITH bounds AS (
                    SELECT $1::date::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh' AS start_at,
                         ($1::date+1)::timestamp AT TIME ZONE 'Asia/Ho_Chi_Minh' AS end_at
                 ), collectors AS (
                    SELECT collector_id AS actor FROM v2.payments,bounds
                        WHERE paid_at>=start_at AND paid_at<end_at
                    UNION ALL
                    SELECT actor_id FROM v2.cls_payments,bounds
                        WHERE paid_at>=start_at AND paid_at<end_at
                    UNION ALL
                    SELECT actor_id FROM v2.ksk_postings,bounds
                        WHERE kind='pay' AND created_at>=start_at AND created_at<end_at
                    UNION ALL
                    SELECT actor_id FROM v2.drug_sales,bounds
                        WHERE paid_at>=start_at AND paid_at<end_at
                 ) SELECT CASE WHEN min(actor)=max(actor) THEN min(actor) END FROM collectors",
                &[&day],
            )
            .await?
            .try_get(0)?)
    }

    async fn snapshot(&self, day: Date, today: Date, handing_over: bool) -> Result<Snapshot> {
        if day > today {
            return Err(Error::SettlementDay);
        }
        let latest=self.tx.query_one(
            "SELECT h.id,h.actor_id,h.counted_cash,h.snapshot,
                a.id AS assignment_id,a.previous_receptionist_id,a.receptionist_id,a.actor_id AS assigned_by,a.reason AS assignment_reason,
                to_char(a.created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS assigned_at,
                to_char(h.created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS handed_at,
                r.actor_id AS returned_by,
                to_char(r.created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS returned_at,
                c.actor_id AS closed_by,
                to_char(c.created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS closed_at,
                c.snapshot AS frozen,c.cash_difference,c.unmatched,coalesce(c.reason,r.reason) AS reason
             FROM (SELECT $1::date AS day) d
             LEFT JOIN LATERAL (SELECT * FROM v2.settlement_assignments WHERE day=d.day
                 ORDER BY id DESC LIMIT 1) a ON true
             LEFT JOIN LATERAL (SELECT * FROM v2.settlement_handovers WHERE day=d.day
                 ORDER BY id DESC LIMIT 1) h ON true
             LEFT JOIN v2.settlement_returns r ON r.handover_id=h.id
             LEFT JOIN v2.settlement_closures c ON c.day=d.day",
            &[&day]
        ).await?;
        let owner: Option<i64> = latest.try_get("actor_id")?;
        let assigned: Option<i64> = latest.try_get("receptionist_id")?;
        let responsible = match assigned.or(owner) {
            Some(id) => Some(id),
            None => self.sole_cashier(day).await?,
        };
        if (handing_over || !self.is_manager()) && responsible != Some(self.user.id) {
            return Err(Error::Forbidden);
        }
        let closed: Option<i64> = latest.try_get("closed_by")?;
        let returned: Option<i64> = latest.try_get("returned_by")?;
        let status = if closed.is_some() {
            "closed"
        } else if returned.is_some() {
            "returned"
        } else if owner.is_some() {
            "submitted"
        } else {
            "open"
        };
        let ledger: Value = if closed.is_some() {
            latest.try_get("frozen")?
        } else {
            report::report(&self.tx, day).await?
        };
        let counted: Option<i64> = latest.try_get("counted_cash")?;
        let submitted: Option<Value> = latest.try_get("snapshot")?;
        let diff = if closed.is_some() {
            Some(latest.try_get::<_, i64>("cash_difference")?)
        } else {
            // Keep the actual count paired with its own original ledger.
            // A later posting can render that handover stale but must never
            // prevent returning it (e.g. a new negative cash balance).
            counted
                .map(|actual| difference(actual, submitted.as_ref().ok_or(Error::SettlementCheck)?))
                .transpose()?
        };
        let stale = status == "submitted"
            && !unchanged(submitted.as_ref().ok_or(Error::SettlementCheck)?, &ledger)?;
        let unmatched = if closed.is_some() {
            latest.try_get::<_, i64>("unmatched")?
        } else {
            i64::try_from(
                ledger["transfers"]
                    .as_array()
                    .ok_or(Error::SettlementCheck)?
                    .iter()
                    .filter(|r| r["matched"] != true)
                    .count(),
            )
            .map_err(|_| Error::SettlementCheck)?
        };
        let mut info = json!({
            "day":day.to_string(),"status":status,"stale":stale,
            "assignment_id":latest.try_get::<_,Option<i64>>("assignment_id")?,
            "previous_receptionist_id":latest.try_get::<_,Option<i64>>("previous_receptionist_id")?,
            "responsible_id":responsible,
            "assigned_to":assigned,"assigned_by":latest.try_get::<_,Option<i64>>("assigned_by")?,
            "assigned_at":latest.try_get::<_,Option<&str>>("assigned_at")?,
            "assignment_reason":latest.try_get::<_,Option<&str>>("assignment_reason")?,
            "submitted_cash":submitted.as_ref().map(|r|&r["cash"]),
            "handover_id":latest.try_get::<_,Option<i64>>("id")?,
            "handover_by":owner,"handed_at":latest.try_get::<_,Option<&str>>("handed_at")?,
            "returned_by":returned,"returned_at":latest.try_get::<_,Option<&str>>("returned_at")?,
            "closed_by":closed,"closed_at":latest.try_get::<_,Option<&str>>("closed_at")?,
            "counted_cash":counted,"cash_difference":diff,"unmatched":unmatched,
            "reason":latest.try_get::<_,Option<&str>>("reason")?,
        });
        // Content version only; authorization always uses the authenticated
        // actor. Not a bearer token and not a client-provided account of cash.
        info["version"] = json!(hex::encode(Sha256::digest(
            serde_json::to_vec(&(&ledger, &info)).map_err(|_| Error::SettlementCheck)?
        )));
        info["server_today"] = json!(today.to_string());
        Ok(Snapshot { ledger, info })
    }

    pub async fn settlement_day(&self, query: Day) -> Result<Value> {
        self.require(Permission::BillRead)?;
        let today = self.settlement_read_fence().await?;
        let day = query
            .day
            .as_deref()
            .map(parse_day)
            .transpose()?
            .unwrap_or(today);
        let mut result = self
            .snapshot(day, today, false)
            .await?
            .response(self.is_manager())?;
        let mut candidates = Vec::new();
        if self.is_manager() && (result["status"] == "open" || result["status"] == "returned") {
            for row in self.tx.query(
                "SELECT u.id,u.display_name FROM v2.users u JOIN v2.user_roles r ON r.user_id=u.id
                  WHERE r.role_code='reception' AND u.id<>$1 AND u.id IS DISTINCT FROM $2 AND NOT u.locked
                    AND (u.locked_until IS NULL OR u.locked_until<=clock_timestamp())
                  ORDER BY u.id", &[&self.user.id,&result["responsible_id"].as_i64()]
            ).await? {
                candidates.push(json!({"id":row.try_get::<_,i64>(0)?,"display_name":row.try_get::<_,&str>(1)?}));
            }
        }
        if self.is_manager() {
            result["eligible_receptionists"] = Value::Array(candidates);
        }
        Ok(result)
    }

    pub async fn settlement_reports(&self, range: Range) -> Result<Value> {
        self.require(Permission::BillManage)?;
        let mut day = parse_day(&range.from)?;
        let end = parse_day(&range.to)?;
        if !(0..31).contains(&(end - day).whole_days()) {
            return Err(Error::SettlementDay);
        }
        let today = self.settlement_read_fence().await?;
        if end > today {
            return Err(Error::SettlementDay);
        }
        let mut days = Vec::new();
        // Include the actual response wrapper and separators, not only the days.
        let mut remaining = 32 * 1024 * 1024_usize - br#"{"days":[]}"#.len();
        loop {
            let value = self.snapshot(day, today, false).await?.response(true)?;
            remaining = remaining
                .checked_sub(
                    serde_json::to_vec(&value)
                        .map_err(|_| Error::SettlementCheck)?
                        .len()
                        + usize::from(!days.is_empty()),
                )
                .ok_or(Error::SettlementLimit)?;
            days.push(value);
            if day == end {
                break;
            }
            day = day.next_day().ok_or(Error::SettlementDay)?;
        }
        Ok(json!({"days":days}))
    }
}
