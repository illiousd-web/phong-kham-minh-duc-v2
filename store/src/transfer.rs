//! K15: one permanent namespace for service and prescription drug transfers.
//! The key is only for comparison. Never print it in API errors or replace the
//! original receipt text with the key.
use crate::{MigrationError, auth};
use domain::{billing::receipt_text, drugs::drug_key};
use tokio_postgres::Transaction;

/// K8 Unicode folding (including compatibility forms, diacritics and invisible
/// marks), then keep only letters/numbers. This rule is part of the schema:
/// changing it requires an explicit migration of the entire namespace.
pub(crate) fn key(original: &str) -> String {
    drug_key(original)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn checked_key(original: &str) -> auth::Result<String> {
    // Preserve e.g. a pasted zero-width space, but reject bidi/line controls
    // that could make an otherwise valid code misleading on a printed receipt.
    if original.chars().count() > 100 || original.contains(['\u{2028}', '\u{2029}']) {
        return Err(auth::Error::BillTransaction);
    }
    let visible = original.replace(
        [
            '\u{ad}', '\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{feff}',
        ],
        "",
    );
    let normalized = key(original);
    if !receipt_text(&visible, 100) || normalized.is_empty() {
        return Err(auth::Error::BillTransaction);
    }
    Ok(normalized)
}

pub fn validate(original: &str) -> auth::Result<()> {
    checked_key(original).map(drop)
}

/// Must run inside the originating transaction, after authorization and
/// replay checks. The unique index, not a check-then-insert, arbitrates races.
pub async fn claim(
    tx: &Transaction<'_>,
    original: &str,
    source: &str,
    record_id: i64,
) -> auth::Result<()> {
    let normalized = checked_key(original)?;
    let count = tx
        .execute(
            "INSERT INTO v2.transfer_references(code_key,original,source,record_id)
         VALUES ($1,$2,$3,$4) ON CONFLICT (code_key) DO NOTHING",
            &[&normalized, &original, &source, &record_id],
        )
        .await?;
    if count == 0 {
        return Err(auth::Error::TransferDuplicate);
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
pub struct Report(String);
impl std::fmt::Debug for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[mã giao dịch ẩn]")
    }
}
impl Report {
    /// Explicit local migrate command only. No names, connection strings or
    /// untrusted control sequences; only canonical codes and receipt IDs.
    pub fn for_operator(&self) -> &str {
        &self.0
    }
}

/// Hold both tables through commit, including rows on cancelled/refunded
/// receipts. No unique constraint or persistent changes until every collision
/// has been identified. Keep batches bounded for a long-running clinic.
pub(crate) async fn upgrade(tx: &Transaction<'_>, ddl: &str) -> Result<(), MigrationError> {
    tx.batch_execute(
        "LOCK TABLE v2.payments, v2.bill_adjustments IN SHARE ROW EXCLUSIVE MODE;
         CREATE TEMP TABLE k15_references (
           code_key text COLLATE \"C\", original text, source text, record_id bigint
         ) ON COMMIT DROP;",
    )
    .await?;
    let cursor = tx
        .bind(
            "SELECT transaction_code, 'service_payment' AS source, bill_id FROM v2.payments
           WHERE transaction_code IS NOT NULL
         UNION ALL
         SELECT transaction_code, 'service_refund', bill_id FROM v2.bill_adjustments
           WHERE transaction_code IS NOT NULL",
            &[],
        )
        .await?;
    let stage = tx
        .prepare(
            "INSERT INTO pg_temp.k15_references
         SELECT * FROM unnest($1::text[], $2::text[], $3::text[], $4::bigint[])",
        )
        .await?;
    loop {
        let rows = tx.query_portal(&cursor, 512).await?;
        if rows.is_empty() {
            break;
        }
        let mut keys = Vec::new();
        let mut originals = Vec::new();
        let mut sources = Vec::new();
        let mut ids = Vec::new();
        for row in &rows {
            let original: &str = row.try_get(0)?;
            keys.push(key(original));
            originals.push(original);
            sources.push(row.try_get::<_, &str>(1)?);
            ids.push(row.try_get::<_, i64>(2)?);
        }
        tx.execute(&stage, &[&keys, &originals, &sources, &ids])
            .await?;
    }
    let conflicts = tx.query(
        "SELECT code_key, string_agg(source || '#' || record_id::text, ', ' ORDER BY source,record_id)
         FROM pg_temp.k15_references GROUP BY code_key
         HAVING code_key='' OR count(*)>1 ORDER BY code_key", &[]
    ).await?;
    if !conflicts.is_empty() {
        let mut lines = Vec::new();
        for row in &conflicts {
            let code: &str = row.try_get(0)?;
            let ids: &str = row.try_get(1)?;
            lines.push(if code.is_empty() {
                format!("Mã rỗng sau chuẩn hóa: {ids}")
            } else {
                format!("Trùng mã {code}: {ids}")
            });
        }
        return Err(MigrationError::TransferCodes(Report(lines.join("\n"))));
    }
    tx.batch_execute(ddl).await?;
    tx.execute(
        "INSERT INTO v2.transfer_references(code_key,original,source,record_id)
         SELECT code_key,original,source,record_id FROM pg_temp.k15_references",
        &[],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_ignores_compatibility_separators_marks_and_invisibles() {
        for s in [
            " GĐ-12/3 ",
            "ＧD.１２３",
            "g\u{301}đ\u{a0}1_2:3",
            "g\u{feff}D1\u{ad}2\u{200b}3",
            "G\u{200c}D\u{2060}12\u{200d}3",
        ] {
            assert_eq!(checked_key(s).unwrap(), "gd123");
        }
        for bad in [
            "  ",
            "--_/",
            "\u{200b}",
            "a\r\nB",
            "a\u{202e}B",
            "a\u{2029}B",
        ] {
            assert!(validate(bad).is_err());
        }
        assert!(validate(&"A".repeat(100)).is_ok());
        assert!(validate(&"A".repeat(101)).is_err());
    }
}
