//! Startup proof for K24. Check one catalog snapshot, never call a routine
//! under inspection or attempt to repair a database at service startup.
use tokio_postgres::{Error, Transaction};

pub(super) async fn compatible(tx: &Transaction<'_>) -> Result<bool, Error> {
    // The query yields one row per required routine (NULL source if missing
    // or incompatible), or no rows if any other prerequisite is missing.
    let rows = tx.query(include_str!("k24.sql"), &[]).await?;
    if rows.is_empty() {
        return Ok(false);
    }
    for row in rows {
        let signature: &str = row.try_get(0)?;
        let source: Option<&str> = row.try_get(1)?;
        let Some(actual) = source else {
            return Ok(false);
        };
        // prosrc is the stored dollar-quoted body, not pg_get_functiondef's
        // reformatting of the DDL. Pin the actual guard, not just its name:
        // CREATE OR REPLACE can silently keep the same oid and triggers.
        let ddl = if signature == "reject_record_change()" {
            crate::STEPS[2]
        } else {
            crate::STEPS[26]
        };
        let marker = format!("FUNCTION v2.{signature} RETURNS ");
        let Some(expected) = ddl
            .split_once(&marker)
            .and_then(|(_, header)| header.split_once("AS $$"))
            .and_then(|(_, source)| source.split_once("$$;"))
            .map(|(body, _)| body)
        else {
            return Ok(false);
        };
        // A Windows build can validate a migration applied on Linux and
        // vice versa. Don't fold case, whitespace in literals, or operators.
        if !actual.trim().lines().eq(expected.trim().lines()) {
            return Ok(false);
        }
    }
    Ok(true)
}
