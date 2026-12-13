//! Clinical results: one pending revision and one current official revision per analyte.
use super::{Error, Permission, Result, Session, page, page_size};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const CURRENT_CATALOG: &str = "(SELECT id FROM v2.lab_imports
    WHERE effective_from <= (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date
    ORDER BY effective_from DESC,id DESC LIMIT 1)";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Queue {
    queue: Option<String>,
    after: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    order_id: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    order_id: i64,
    code: String,
    value: String,
    unit: String,
    expected_version_id: Option<i64>,
    expected_official_id: Option<i64>,
    reason: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    order_id: i64,
    code: String,
    version_id: i64,
}

#[derive(Serialize)]
pub enum Command {
    Enter(Entry),
    Approve(Approval),
}
impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        match self {
            Self::Enter(_) => ("lab.enter", Permission::LabEntry),
            Self::Approve(_) => ("lab.approve", Permission::LabApprove),
        }
    }
}

// PostgreSQL numeric handles exact reference comparisons. Accept only an
// unambiguous decimal representation the column can express; no exponent,
// NaN, infinities, whitespace inside the value, or implicit rounding.
fn check_number(value: &str, places: i32) -> Result<()> {
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let valid = |s: &str, max: usize| {
        !s.is_empty() && s.len() <= max && s.bytes().all(|c| c.is_ascii_digit())
    };
    let ok = if let Some((left, right)) = unsigned.split_once('.') {
        valid(left, 18) && valid(right, places as usize)
    } else {
        valid(unsigned, 18)
    };
    ok.then_some(()).ok_or(Error::Field("value"))
}

const VERSIONS: &str = "SELECT r.code,r.id,r.reason,a.version_id IS NOT NULL,
    jsonb_build_object('id',r.id,'value',r.value,'unit',r.unit,'flag',r.flag,
       'name',r.name,'reason',r.reason,'entered_by',r.entered_by,
       'entered_at',extract(epoch from r.entered_at)::bigint,
       'approved_by',a.approved_by,'approved_at',extract(epoch from a.approved_at)::bigint,
       'reference',r.reference)
    FROM v2.lab_result_versions r LEFT JOIN v2.lab_result_approvals a ON a.version_id=r.id
    WHERE r.order_id=$1";

impl Session<'_> {
    pub async fn lab_orders(&self, filter: Queue) -> Result<Value> {
        self.require(Permission::LabEntry)?;
        let review = match filter.queue.as_deref() {
            None | Some("entry") => false,
            Some("review") => {
                self.require(Permission::LabApprove)?;
                true
            }
            _ => return Err(Error::Invalid),
        };
        let limit = page_size(filter.limit)?;
        let after = filter.after.unwrap_or(0);
        if after < 0 {
            return Err(Error::Field("after"));
        }
        let result = self.tx.query(&format!(
            "SELECT jsonb_build_object('id',o.id,'visit_id',o.visit_id,'patient_name',p.full_name,
                    'service_code',o.code,'service_name',o.name,'pending_count',pending.n,'pending_flags',pending.flags)
             FROM v2.cls_performed f JOIN v2.cls_orders o ON o.id=f.order_id
               JOIN v2.visits v ON v.id=o.visit_id JOIN v2.patients p ON p.id=v.patient_id
               CROSS JOIN LATERAL (SELECT count(*) AS n,coalesce(array_agg(DISTINCT latest.flag),ARRAY[]::text[]) AS flags FROM (
                 SELECT DISTINCT ON (r.code) r.id,r.flag FROM v2.lab_result_versions r
                 WHERE r.order_id=o.id ORDER BY r.code,r.id DESC
               ) latest WHERE NOT EXISTS (SELECT FROM v2.lab_result_approvals a
                    WHERE a.version_id=latest.id)) pending
             WHERE o.id>$1 AND (NOT $2 OR pending.n>0)
                AND (EXISTS (SELECT FROM v2.lab_indicators i WHERE i.import_id={CURRENT_CATALOG}
                       AND i.service_code=o.code AND i.active)
                  OR EXISTS (SELECT FROM v2.lab_result_versions r WHERE r.order_id=o.id))
             ORDER BY o.id LIMIT $3"),
            &[&after,&review,&(limit+1)],
        ).await?;
        Ok(page(
            result.into_iter().map(|r| r.get(0)).collect(),
            limit,
            "id",
        ))
    }

    pub async fn lab_order(&self, request: Order) -> Result<Value> {
        self.require(Permission::LabEntry)?;
        let order = self.tx.query_opt(&format!(
            "SELECT o.code,jsonb_build_object('id',o.id,'visit_id',o.visit_id,'patient_name',p.full_name,
                       'service_code',o.code,'service_name',o.name)
             FROM v2.cls_performed f JOIN v2.cls_orders o ON o.id=f.order_id
             JOIN v2.visits v ON v.id=o.visit_id JOIN v2.patients p ON p.id=v.patient_id
             WHERE o.id=$1 AND (EXISTS (SELECT FROM v2.lab_indicators i
                WHERE i.import_id={CURRENT_CATALOG} AND i.service_code=o.code AND i.active)
              OR EXISTS (SELECT FROM v2.lab_result_versions r WHERE r.order_id=o.id))
             FOR SHARE OF o"),
            &[&request.order_id],
        ).await?.ok_or(Error::MissingRecord)?;
        let service: &str = order.get(0);
        let mut out: Value = order.get(1);
        let indicators = self.tx.query(&format!(
            "WITH candidates AS (
               SELECT i.*, true AS current, 0::bigint AS version_id
               FROM v2.lab_indicators i WHERE i.service_code=$1 AND i.import_id={CURRENT_CATALOG}
               UNION ALL
               SELECT i.*, false AS current, r.id AS version_id
               FROM v2.lab_indicators i JOIN v2.lab_result_versions r
                 ON (r.import_id,r.service_code,r.code)=(i.import_id,i.service_code,i.code)
               WHERE r.order_id=$2
             ), chosen AS (
               SELECT DISTINCT ON (code) * FROM candidates ORDER BY code,(active AND current) DESC,version_id DESC,current DESC,import_id DESC
             )
             SELECT code,jsonb_build_object('code',code,'name',name,'unit',unit,
                 'value_type',value_type,'decimals',decimals,'active',active AND current)
             FROM chosen ORDER BY display_order,code"
        ), &[&service,&request.order_id]).await?;
        let rows = self
            .tx
            .query(
                &format!("{VERSIONS} ORDER BY r.id DESC"),
                &[&request.order_id],
            )
            .await?;
        let mut history = std::collections::HashMap::<String, Vec<(bool, Value)>>::new();
        for row in rows {
            history
                .entry(row.get(0))
                .or_default()
                .push((row.get(3), row.get(4)));
        }
        let mut items = Vec::new();
        for row in indicators {
            let code: &str = row.get(0);
            let mut item: Value = row.get(1);
            let entries = history.remove(code).unwrap_or_default();
            item["official"] = entries
                .iter()
                .find(|(approved, _)| *approved)
                .map_or(Value::Null, |(_, v)| v.clone());
            item["pending"] = entries
                .first()
                .filter(|(approved, _)| !approved)
                .map_or(Value::Null, |(_, v)| v.clone());
            if item["active"] == false && entries.is_empty() {
                continue;
            }
            // A retired indicator's most recent historical definition remains
            // available for adjustment, but is not offered for new entry.
            item["history"] = Value::Array(entries.into_iter().map(|(_, v)| v).collect());
            items.push(item);
        }
        out["indicators"] = Value::Array(items);
        Ok(out)
    }

    async fn lock_lab_order(&self, id: i64) -> Result<tokio_postgres::Row> {
        // All writes lock the same order; after waiting, read current revisions
        // in a NEW READ COMMITTED statement. No financial-state dependency.
        self.tx.query_opt(
            "SELECT o.code,v.patient_id,o.visit_id FROM v2.cls_orders o JOIN v2.visits v ON v.id=o.visit_id
              JOIN v2.cls_performed f ON f.order_id=o.id WHERE o.id=$1 FOR UPDATE OF o",
            &[&id],
        ).await?.ok_or(Error::LabNotPerformed)
    }

    pub(super) async fn change_lab(&self, command: Command) -> Result<Value> {
        self.require(command.policy().1)?;
        match command {
            Command::Enter(input) => self.lab_enter(input).await,
            Command::Approve(input) => self.lab_approve(input).await,
        }
    }

    async fn lab_enter(&self, input: Entry) -> Result<Value> {
        let order = self.lock_lab_order(input.order_id).await?;
        let service: &str = order.get(0);
        let patient: i64 = order.get(1);
        let visit: i64 = order.get(2);
        let latest = self
            .tx
            .query_opt(
                "SELECT r.id,r.import_id,r.reason,a.version_id IS NOT NULL,
                 (SELECT max(old.id) FROM v2.lab_result_versions old
                   JOIN v2.lab_result_approvals approved ON approved.version_id=old.id
                   WHERE old.order_id=r.order_id AND old.code=r.code)
             FROM v2.lab_result_versions r LEFT JOIN v2.lab_result_approvals a ON a.version_id=r.id
             WHERE r.order_id=$1 AND r.code=$2 ORDER BY r.id DESC LIMIT 1",
                &[&input.order_id, &input.code],
            )
            .await?;
        if latest.as_ref().map(|r| r.get::<_, i64>(0)) != input.expected_version_id
            || latest.as_ref().and_then(|r| r.get::<_, Option<i64>>(4))
                != input.expected_official_id
        {
            return Err(Error::Stale);
        }
        let previous_import = latest.as_ref().map(|r| r.get::<_, i64>(1));
        let adjusting = latest.as_ref().is_some_and(|r| r.get::<_, bool>(3));
        let previous_reason: Option<&str> = latest.as_ref().and_then(|r| r.get(2));
        let reason = input
            .reason
            .as_deref()
            .map(str::trim)
            .or(previous_reason.filter(|_| !adjusting));
        if (adjusting && reason.is_none())
            || reason.is_some_and(|r| r.is_empty() || r.chars().count() > 500 || r.contains('\0'))
        {
            return Err(Error::Field("reason"));
        }
        let indicator = self
            .tx
            .query_opt(
                &format!(
                    "SELECT import_id,name,unit,value_type,decimals FROM v2.lab_indicators
               WHERE service_code=$1 AND code=$2 AND
                    ((import_id={CURRENT_CATALOG} AND active) OR import_id=$3)
               ORDER BY (import_id={CURRENT_CATALOG}) DESC NULLS LAST LIMIT 1"
                ),
                &[&service, &input.code, &previous_import],
            )
            .await?
            .ok_or(Error::Field("code"))?;
        let import: i64 = indicator.get(0);
        let name: &str = indicator.get(1);
        let unit: &str = indicator.get(2);
        if input.unit != unit {
            return Err(Error::Field("unit"));
        }
        let value = input.value.trim();
        if value.is_empty() || value.chars().count() > 2000 || value.contains('\0') {
            return Err(Error::Field("value"));
        }
        let mut flag = "reference_missing".to_owned();
        let mut reference: Option<Value> = None;
        if indicator.get::<_, &str>(3) == "number" {
            check_number(value, indicator.get(4))?;
            let range = self.tx.query_opt(
                "WITH demo AS (SELECT sex,
                    (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date-birth_date AS age
                    FROM v2.patients WHERE id=$4)
                 SELECT CASE WHEN ($5::text::numeric <= r.critical_low OR $5::text::numeric >= r.critical_high)
                         THEN 'critical' WHEN $5::text::numeric < r.low THEN 'low'
                         WHEN $5::text::numeric > r.high THEN 'high' ELSE 'normal' END,
                    jsonb_build_object('low',r.low::text,'high',r.high::text,
                       'critical_low',r.critical_low::text,'critical_high',r.critical_high::text,
                       'sex',r.sex,'min_age_days',r.min_age_days,'max_age_days',r.max_age_days)
                 FROM v2.lab_ranges r CROSS JOIN demo d
                 WHERE r.import_id=$1 AND r.service_code=$2 AND r.code=$3
                   AND (r.sex IS NULL OR r.sex=d.sex)
                   AND (r.min_age_days IS NULL OR d.age>=r.min_age_days)
                   AND (r.max_age_days IS NULL OR d.age<=r.max_age_days)
                 ORDER BY (r.sex IS NOT NULL) DESC, r.id LIMIT 1",
                &[&import,&service,&input.code,&patient,&value],
            ).await?;
            if let Some(row) = range {
                flag = row.get(0);
                reference = Some(row.get(1));
            }
        }
        let id: i64 = self.tx.query_one(
            "INSERT INTO v2.lab_result_versions(order_id,import_id,service_code,code,name,unit,value,flag,reference,reason,entered_by)
               VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) RETURNING id",
            &[&input.order_id,&import,&service,&input.code,&name,&unit,&value,&flag,&reference,&reason,&self.user.id],
        ).await?.get(0);
        self.log_clinic(
            if adjusting { "lab.adjust" } else { "lab.enter" },
            Some(patient),
            Some(visit),
        )
        .await?;
        Ok(json!({"id":id}))
    }

    async fn lab_approve(&self, input: Approval) -> Result<Value> {
        self.require(Permission::LabApprove)?;
        let order = self.lock_lab_order(input.order_id).await?;
        let version = self
            .tx
            .query_opt(
                "SELECT r.id,r.entered_by,a.version_id IS NOT NULL
             FROM v2.lab_result_versions r LEFT JOIN v2.lab_result_approvals a ON a.version_id=r.id
             WHERE r.order_id=$1 AND r.code=$2 ORDER BY r.id DESC LIMIT 1",
                &[&input.order_id, &input.code],
            )
            .await?
            .ok_or(Error::Stale)?;
        if version.get::<_, i64>(0) != input.version_id || version.get::<_, bool>(2) {
            return Err(Error::Stale);
        }
        // No self approval even if someone else edited the same pending lineage
        // since the last official version.
        let own: bool = self
            .tx
            .query_one(
                "SELECT EXISTS(SELECT FROM v2.lab_result_versions mine
             WHERE mine.order_id=$1 AND mine.code=$2 AND mine.entered_by=$3 AND mine.id>
                coalesce((SELECT max(r.id) FROM v2.lab_result_versions r
                   JOIN v2.lab_result_approvals a ON a.version_id=r.id
                   WHERE r.order_id=$1 AND r.code=$2),0))",
                &[&input.order_id, &input.code, &self.user.id],
            )
            .await?
            .get(0);
        if own {
            return Err(Error::LabSelfApprove);
        }
        let entered: i64 = version.get(1);
        self.tx
            .execute(
                "INSERT INTO v2.lab_result_approvals(version_id,entered_by,approved_by)
             VALUES ($1,$2,$3)",
                &[&input.version_id, &entered, &self.user.id],
            )
            .await?;
        self.log_clinic("lab.approve", Some(order.get(1)), Some(order.get(2)))
            .await?;
        // This immutable event makes the displayed version and its recorded
        // name/unit/reference/flag official without reinterpreting at approval.
        Ok(json!({"id":input.version_id}))
    }
}

#[test]
fn numbers_are_exact_and_bounded() {
    for text in ["0", "-2", "12.34", "999999999999999999.00"] {
        assert!(check_number(text, 2).is_ok(), "{text}");
    }
    for text in [
        "NaN",
        "1e3",
        "1,2",
        ".5",
        "5.",
        "--1",
        "1.234",
        "1234567890123456789",
        "1 2",
    ] {
        assert!(check_number(text, 2).is_err(), "{text}");
    }
}
