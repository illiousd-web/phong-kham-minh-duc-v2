use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Debug, serde::Serialize)]
pub struct IcdIssue {
    pub line: u64,
    pub column: &'static str,
    pub code: &'static str,
}

#[derive(Default, Debug, serde::Serialize)]
pub struct IcdValidation {
    pub input_rows: usize,
    pub dup_rows: usize,
    pub issues: Vec<IcdIssue>,
}

impl IcdValidation {
    fn issue(&mut self, line: u64, column: &'static str, code: &'static str) {
        self.issues.push(IcdIssue { line, column, code });
    }
}

struct Row {
    line: u64,
    code: String,
    name: String,
    parent: Option<String>,
}

fn valid_code(s: &str) -> bool {
    let allowed = |c: u8| c.is_ascii_uppercase() || c.is_ascii_digit();
    s.len() <= 20
        && s.bytes().next().is_some_and(allowed)
        && s.bytes().all(|c| allowed(c) || matches!(c, b'.' | b'-'))
}

fn parse(bytes: &[u8]) -> (IcdValidation, Vec<Row>) {
    let mut report = IcdValidation::default();
    let mut rows = Vec::new();
    if let Some(line) = crate::clinic::catalogs::bare_cr_line(bytes) {
        report.issue(line as u64, "line_ending", "bare_cr");
        return (report, rows);
    }
    let mut seen = HashSet::new();
    const COLUMNS: [&str; 3] = ["code", "name", "parent"];
    let mut csv = csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes));
    if !csv.headers().is_ok_and(|h| h.iter().eq(COLUMNS)) {
        report.issue(1, "header", "invalid_header");
        return (report, rows);
    }
    for rec in csv.records() {
        report.input_rows += 1;
        let record = match rec {
            Ok(record) => record,
            Err(err) => {
                let line = err.position().map_or(1, |pos| pos.line());
                let (column, code) = match err.kind() {
                    csv::ErrorKind::Utf8 { err, .. } => (
                        COLUMNS.get(err.field()).copied().unwrap_or("row"),
                        "invalid_utf8",
                    ),
                    csv::ErrorKind::UnequalLengths { len, .. } => (
                        COLUMNS.get(*len as usize).copied().unwrap_or("row"),
                        "invalid_column_count",
                    ),
                    _ => ("row", "invalid_record"),
                };
                report.issue(line, column, code);
                continue;
            }
        };
        let line = record.position().map_or(1, |p| p.line());
        let code = &record[0];
        let name = clean(&record[1]);
        let parent = &record[2];
        let before = report.issues.len();
        if !valid_code(code) {
            report.issue(line, "code", "invalid_code");
        }
        if !code.is_empty() && !seen.insert(code.to_owned()) {
            report.dup_rows += 1;
            report.issue(line, "code", "duplicate_code");
        }
        if name.is_empty() || name.chars().count() > 300 || name.contains('\0') {
            report.issue(line, "name", "invalid_name");
        }
        if !parent.is_empty() && !valid_code(parent) {
            report.issue(line, "parent", "invalid_code");
        }
        if report.issues.len() == before {
            rows.push(Row {
                line,
                code: code.to_owned(),
                name,
                parent: (!parent.is_empty()).then(|| parent.to_owned()),
            });
        }
    }
    if report.input_rows == 0 {
        report.issue(1, "row", "empty_batch");
    }
    (report, rows)
}

/// Follow parent chains with memoization; the overlay represents the exact post-import graph.
fn validate_parents(
    report: &mut IcdValidation,
    rows: &[Row],
    graph: &HashMap<String, Option<String>>,
) {
    let mut done = HashMap::new();
    for row in rows {
        let mut path = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = row.code.as_str();
        let outcome = loop {
            if let Some(outcome) = done.get(cursor) {
                break *outcome;
            }
            if !seen.insert(cursor) {
                break Some("cyclic_parent");
            }
            path.push(cursor);
            match graph.get(cursor) {
                None => break Some("missing_parent"),
                Some(None) => break None,
                Some(Some(parent)) => cursor = parent,
            }
        };
        for code in path {
            done.insert(code, outcome);
        }
        if let Some(issue) = outcome {
            report.issue(row.line, "parent", issue);
        }
    }
}

/// Validate a complete, standalone export. A parent must be present in the file;
/// the actual importer also accepts parents already installed in the database.
pub fn validate_icd_standalone_csv(bytes: &[u8]) -> IcdValidation {
    let (mut report, rows) = parse(bytes);
    if report.issues.is_empty() {
        let graph = rows
            .iter()
            .map(|r| (r.code.clone(), r.parent.clone()))
            .collect();
        validate_parents(&mut report, &rows, &graph);
    }
    report
}

impl Session<'_> {
    pub async fn import_icd(&self, bytes: &[u8]) -> Result<()> {
        if self.stage_icd_csv(bytes).await?.issues.is_empty() {
            self.log_clinic("icd.import", None, None).await
        } else {
            Err(Error::Invalid)
        }
    }

    /// Stage and validate the real data writes. The caller must roll back for a
    /// dry-run; a report with any issues stages no changes and no audit is recorded.
    pub async fn stage_icd_csv(&self, bytes: &[u8]) -> Result<IcdValidation> {
        self.require(Permission::Admin)?;
        let (mut report, rows) = parse(bytes);
        if !report.issues.is_empty() {
            return Ok(report);
        }
        self.tx
            .batch_execute("LOCK TABLE v2.icd IN SHARE ROW EXCLUSIVE MODE")
            .await?;
        let mut graph: HashMap<_, _> = self
            .tx
            .query("SELECT code,parent FROM v2.icd", &[])
            .await?
            .into_iter()
            .map(|record| (record.get(0), record.get(1)))
            .collect();
        graph.extend(rows.iter().map(|r| (r.code.clone(), r.parent.clone())));
        validate_parents(&mut report, &rows, &graph);
        if !report.issues.is_empty() {
            return Ok(report);
        }
        let stmt=self.tx.prepare("INSERT INTO v2.icd(code,name,search_name,parent) VALUES ($1,$2,$3,$4)
            ON CONFLICT(code) DO UPDATE SET name=excluded.name,search_name=excluded.search_name,parent=excluded.parent").await?;
        for row in rows {
            self.tx
                .execute(
                    &stmt,
                    &[&row.code, &row.name, &search_key(&row.name), &row.parent],
                )
                .await?;
        }
        // Keep the original whole-table check, including previously installed
        // entries untouched by the incoming batch.
        let rooted: bool = self
            .tx
            .query_one(
                "WITH RECURSIVE tree AS (
                SELECT code FROM v2.icd WHERE parent IS NULL UNION ALL
                SELECT i.code FROM v2.icd i JOIN tree t ON i.parent=t.code)
             SELECT (SELECT count(*) FROM tree)=(SELECT count(*) FROM v2.icd)",
                &[],
            )
            .await?
            .get(0);
        if !rooted {
            return Err(Error::Invalid);
        }
        // Validate deferred constraints while the transaction can still roll back.
        self.tx
            .batch_execute("SET CONSTRAINTS v2.icd_parent_fkey IMMEDIATE")
            .await?;
        self.tx
            .batch_execute("SET CONSTRAINTS v2.icd_parent_fkey DEFERRED")
            .await?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::validate_icd_standalone_csv;

    #[test]
    fn standalone_icd_reports_row_and_never_echoes_values() {
        let report = validate_icd_standalone_csv(
            "\u{feff}code,name,parent\nFAKE1,\"Chẩn đoán GIẢ, có dấu\nxuống dòng\",FAKE0\nFAKE0,Nhóm GIẢ,\n"
                .as_bytes(),
        );
        assert_eq!(report.input_rows, 2);
        assert!(report.issues.is_empty());

        let report = validate_icd_standalone_csv(
            b"code,name,parent\nFAKE1,fake,FAKE2\nFAKE2,fake,FAKE1\nFAKE3,fake,MISSING\n",
        );
        assert_eq!(
            report
                .issues
                .iter()
                .map(|i| (i.line, i.column, i.code))
                .collect::<Vec<_>>(),
            vec![
                (2, "parent", "cyclic_parent"),
                (3, "parent", "cyclic_parent"),
                (4, "parent", "missing_parent")
            ],
        );
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(!serialized.contains("FAKE"));
        assert!(!serialized.contains("MISSING"));
    }
}
