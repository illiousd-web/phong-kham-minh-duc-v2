use super::{Error, Kind, Paper, Permission, Result, Session};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const TYPES: [Kind; 10] = [
    Kind::Exam,
    Kind::Prescription,
    Kind::Lab,
    Kind::Imaging,
    Kind::ServiceReceipt,
    Kind::DrugReceipt,
    Kind::ClsOrder,
    Kind::ClsReceipt,
    Kind::Refund,
    Kind::Settlement,
];

impl Kind {
    fn paper_kind(self) -> &'static str {
        match self {
            Self::ServiceRefund | Self::DrugRefund => Self::Refund.code(),
            _ => self.code(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaperDefaultsPatch {
    items: Vec<Change>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    kind: String,
    paper: String,
}

impl Session<'_> {
    pub(super) async fn resolve_print_paper(
        &self,
        kind: Kind,
        explicit: Option<&str>,
    ) -> Result<Paper> {
        // Appointment notices, group receipts and provisional forms have fixed
        // A4 portrait and do not alter the ten configurable K21 defaults.
        if matches!(kind, Kind::Appointment | Kind::KskReceipt | Kind::KskForm03) {
            return match explicit {
                None | Some("A4") => Ok(Paper::A4),
                Some(_) => Err(Error::Field(if matches!(kind, Kind::Appointment) {
                    "appointment_paper"
                } else if matches!(kind, Kind::KskForm03) {
                    "ksk_form03_paper"
                } else {
                    "ksk_receipt_paper"
                })),
            };
        }
        if let Some(paper) = explicit {
            return Paper::checked(paper);
        }
        let row = self
            .tx
            .query_opt(
                "SELECT paper FROM v2.print_paper_defaults WHERE kind=$1",
                &[&kind.paper_kind()],
            )
            .await?;
        match row {
            Some(row) => Paper::checked(row.get(0)).map_err(|_| Error::Unavailable),
            None => Ok(Paper::A4),
        }
    }

    pub async fn print_paper_defaults(&self) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        let rows = self
            .tx
            .query("SELECT kind, paper FROM v2.print_paper_defaults", &[])
            .await?;
        let mut stored = BTreeMap::new();
        for row in &rows {
            let kind: &str = row.get(0);
            let paper = Paper::checked(row.get(1)).map_err(|_| Error::Unavailable)?;
            stored.insert(kind, paper);
        }
        Ok(json!({"items":TYPES.iter().map(|kind| json!({
            "kind":kind.code(),"paper":stored.get(kind.code()).copied().unwrap_or(Paper::A4)
        })).collect::<Vec<_>>()}))
    }

    pub async fn change_print_paper_defaults(&self, patch: PaperDefaultsPatch) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        if patch.items.is_empty() || patch.items.len() > TYPES.len() {
            return Err(Error::Field("items"));
        }
        let mut changes = BTreeMap::new();
        for row in &patch.items {
            let kind = TYPES
                .iter()
                .copied()
                .find(|kind| kind.code() == row.kind)
                .ok_or(Error::Field("kind"))?;
            let paper = Paper::checked(&row.paper)?;
            if changes.insert(kind.code(), (kind, paper)).is_some() {
                return Err(Error::Field("kind"));
            }
        }

        // Every writer takes the same transaction-scoped lock before reading
        // old values. Concurrent saves audit the actual committed old->new
        // chain. Printing never takes this settings lock.
        self.tx
            .query_one("SELECT pg_advisory_xact_lock(20261212,22)", &[])
            .await?;
        for (key, (kind, paper)) in changes {
            let old = self.resolve_print_paper(kind, None).await?;
            if old.code() == paper.code() {
                continue;
            }
            self.tx
                .execute(
                    "INSERT INTO v2.print_paper_defaults(kind,paper) VALUES($1,$2)
                 ON CONFLICT(kind) DO UPDATE SET paper=EXCLUDED.paper",
                    &[&key, &paper.code()],
                )
                .await?;
            let id: i64 = self
                .tx
                .query_one(
                    "INSERT INTO v2.print_paper_changes(actor_id,kind,old_paper,new_paper)
                 VALUES($1,$2,$3,$4) RETURNING id",
                    &[&self.user.id, &key, &old.code(), &paper.code()],
                )
                .await?
                .get(0);
            self.tx
                .execute(
                    "INSERT INTO v2.audit_log(actor_id,action,print_paper_change_id)
                 VALUES($1,'print.paper_change',$2)",
                    &[&self.user.id, &id],
                )
                .await?;
        }
        self.print_paper_defaults().await
    }
}
