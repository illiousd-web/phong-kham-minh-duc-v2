//! K19 server-only full replacements. The caller holds the K17 import lock
//! for both the clinical service catalogue and this dependent catalogue.
use super::{HashMap, Result, Serialize, Session, Value, digits, input, invalid, json};
use csv::StringRecord;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use time::Date;

pub const LAB_CONVERT_HEADER: &str = "service_code,code,name,unit,value_type,decimals,display_order,active,sex,min_age_days,max_age_days,low,high,critical_low,critical_high";
type Checked<T> = std::result::Result<T, &'static str>;

#[derive(PartialEq, Eq, Serialize)]
struct Indicator {
    service_code: String,
    code: String,
    name: String,
    unit: String,
    value_type: String,
    decimals: Option<i32>,
    display_order: i32,
    active: bool,
    #[serde(skip)]
    has_reference: bool,
}

// Keep decimal strings intact across JSON; PostgreSQL converts them directly
// to NUMERIC, never via a binary float.
#[derive(Serialize)]
struct Reference {
    service_code: String,
    code: String,
    sex: Option<String>,
    min_age_days: Option<i32>,
    max_age_days: Option<i32>,
    low: String,
    high: String,
    critical_low: Option<String>,
    critical_high: Option<String>,
}

fn natural(s: &str, field: &'static str) -> Checked<i32> {
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(field);
    }
    s.parse().map_err(|_| field)
}

fn optional(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_owned())
}

// Fixed point for input comparisons only. At most 18 + 9 digits fit in i128.
fn scaled(s: &str, field: &'static str) -> Checked<i128> {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (whole, frac) = match body.split_once('.') {
        Some((_, "")) => return Err(field),
        Some(parts) => parts,
        None => (body, ""),
    };
    if whole.is_empty()
        || whole.len() > 18
        || frac.len() > 9
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|x| x.is_ascii_digit())
    {
        return Err(field);
    }
    let fixed: i128 = format!("{whole}{frac:0<9}").parse().map_err(|_| field)?;
    Ok(if s.starts_with('-') { -fixed } else { fixed })
}

fn indicator(row: &StringRecord, services: &HashMap<String, bool>) -> Checked<Indicator> {
    let active = row[7].parse::<bool>().map_err(|_| "active")?;
    if !digits(&row[0], 7) || !services.get(&row[0]).is_some_and(|live| *live || !active) {
        return Err("service_code");
    }
    if !(1..=40).contains(&row[1].len())
        || !row[1].bytes().all(|x| {
            x.is_ascii_uppercase() || x.is_ascii_digit() || matches!(x, b'_' | b'.' | b'-')
        })
    {
        return Err("code");
    }
    if !input::valid_text(&row[2], 300) {
        return Err("name");
    }
    if !input::valid_text(&row[3], 80) {
        return Err("unit");
    }
    let decimals = match &row[4] {
        "number" if digits(&row[5], 1) => Some(natural(&row[5], "decimals")?),
        "text" if row[5].is_empty() => None,
        "number" | "text" => return Err("decimals"),
        _ => return Err("value_type"),
    };
    let has_reference = row.iter().skip(8).any(|x| !x.is_empty());
    if decimals.is_none() && has_reference {
        return Err("text_reference");
    }
    Ok(Indicator {
        service_code: row[0].to_owned(),
        code: row[1].to_owned(),
        name: row[2].to_owned(),
        unit: row[3].to_owned(),
        value_type: row[4].to_owned(),
        decimals,
        display_order: natural(&row[6], "display_order")?,
        active,
        has_reference,
    })
}

fn reference(row: &StringRecord) -> Checked<Reference> {
    if !matches!(&row[8], "" | "Nam" | "Nữ" | "Khác") {
        return Err("sex");
    }
    let min = (!row[9].is_empty())
        .then(|| natural(&row[9], "min_age_days"))
        .transpose()?;
    let max = (!row[10].is_empty())
        .then(|| natural(&row[10], "max_age_days"))
        .transpose()?;
    if min.unwrap_or(0) > max.unwrap_or(i32::MAX) {
        return Err("max_age_days");
    }
    let low = scaled(&row[11], "low")?;
    let high = scaled(&row[12], "high")?;
    if high < low {
        return Err("high");
    }
    if !row[13].is_empty() && scaled(&row[13], "critical_low")? >= low {
        return Err("critical_low");
    }
    if !row[14].is_empty() && scaled(&row[14], "critical_high")? <= high {
        return Err("critical_high");
    }
    Ok(Reference {
        service_code: row[0].to_owned(),
        code: row[1].to_owned(),
        sex: optional(&row[8]),
        min_age_days: min,
        max_age_days: max,
        low: row[11].to_owned(),
        high: row[12].to_owned(),
        critical_low: optional(&row[13]),
        critical_high: optional(&row[14]),
    })
}

#[derive(Default)]
struct Batch {
    indicators: BTreeMap<(String, String), Indicator>,
    ranges: Vec<Reference>,
    // Inclusive intervals per sex. A sex-independent range is a separate
    // fallback, never a competing range at the same specificity.
    intervals: HashMap<(String, String, String), BTreeMap<i32, i32>>,
    issues: Vec<Value>,
}

impl Batch {
    fn add(&mut self, row: &StringRecord, services: &HashMap<String, bool>) -> Checked<()> {
        if row.len() != 15 {
            return Err("columns");
        }
        let item = indicator(row, services)?;
        let key = (item.service_code.clone(), item.code.clone());
        if let Some(first) = self.indicators.get(&key) {
            if first != &item {
                return Err("inconsistent_indicator");
            }
            if !item.has_reference {
                return Err("duplicate_indicator");
            }
        }
        if item.has_reference {
            let r = reference(row)?;
            let intervals = self
                .intervals
                .entry((
                    item.service_code.clone(),
                    item.code.clone(),
                    row[8].to_owned(),
                ))
                .or_default();
            let start = r.min_age_days.unwrap_or(0);
            let end = r.max_age_days.unwrap_or(i32::MAX);
            if intervals
                .range(..=end)
                .next_back()
                .is_some_and(|(_, last)| *last >= start)
            {
                return Err("overlapping_age");
            }
            intervals.insert(start, end);
            self.ranges.push(r);
        }
        self.indicators.entry(key).or_insert(item);
        Ok(())
    }
}

fn parse(bytes: &[u8], services: &HashMap<String, bool>) -> Result<Batch> {
    let mut batch = Batch::default();
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let rows = bytes
        .strip_suffix(b"\n")
        .unwrap_or(bytes)
        .split(|&x| x == b'\n');
    for (n, line) in rows.enumerate() {
        if n > 20_000 {
            return Err(invalid("count"));
        }
        // Read one physical line at a time. An unterminated quote or invalid
        // UTF-8 on one line must not shift or hide later line diagnostics.
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let checked = match std::str::from_utf8(line) {
            Err(_) => Err("utf8"),
            Ok(LAB_CONVERT_HEADER) if n == 0 => Ok(()),
            Ok(_) if n == 0 => Err("header"),
            Ok(s) if !input::well_quoted(s) => Err("csv"),
            Ok(_) => {
                let mut reader = csv::ReaderBuilder::new()
                    .has_headers(false)
                    .trim(csv::Trim::All)
                    .from_reader(line);
                match reader.records().next() {
                    Some(Ok(row)) => batch.add(&row, services),
                    _ => Err("csv"),
                }
            }
        };
        if let Err(field) = checked {
            batch.issues.push(json!({"line":n+1,"field":field}));
        }
    }
    if batch.indicators.is_empty() && batch.issues.is_empty() {
        batch.issues.push(json!({"line":2,"field":"items"}));
    }
    Ok(batch)
}

/// Offline KD1 syntax, row and cross-row checks. Actual service presence/
/// activity must still be checked with import-lab --dry-run on the target.
pub fn validate_lab_conversion(bytes: &[u8]) -> Result<Vec<Value>> {
    if let Some(issue) = input::bare_cr_issue(bytes) {
        return Ok(vec![issue]);
    }
    let codes = super::candidate_codes(bytes)
        .into_iter()
        .map(|code| (code, true))
        .collect();
    Ok(parse(bytes, &codes)?.issues)
}

impl Session<'_> {
    pub(super) async fn import_lab(
        &self,
        source: &str,
        effective: Date,
        bytes: &[u8],
        dry_run: bool,
    ) -> Result<Value> {
        let sha = hex::encode(Sha256::digest(bytes));
        if self
            .tx
            .query_opt("SELECT 1 FROM v2.lab_imports WHERE sha256=$1", &[&sha])
            .await?
            .is_some()
        {
            return Ok(json!({"added":0,"ranges":0,"errors":0,"versions":[],"dry_run":dry_run}));
        }
        let services = self
            .tx
            .query(
                "SELECT code,active FROM v2.standard_catalog WHERE kind='clinical_index'",
                &[],
            )
            .await?
            .into_iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        let batch = parse(bytes, &services)?;
        if !batch.issues.is_empty() {
            return Ok(
                json!({"added":0,"ranges":0,"errors":batch.issues.len(),"issues":batch.issues,"versions":[],"dry_run":dry_run}),
            );
        }
        let items = batch.indicators.len();
        let ranges = batch.ranges.len();
        let mut versions: Vec<i64> = Vec::new();
        if !dry_run {
            let count = i32::try_from(
                ranges
                    + batch
                        .indicators
                        .values()
                        .filter(|i| !i.has_reference)
                        .count(),
            )
            .map_err(|_| invalid("count"))?;
            let id:i64 = self.tx.query_one(
                "INSERT INTO v2.lab_imports(source_doc,effective_from,imported_by,row_count,sha256)
                 VALUES($1,$2,$3,$4,$5) RETURNING id",
                &[&source,&effective,&self.user.id,&count,&sha]).await?.get(0);
            let rows: Vec<_> = batch.indicators.into_values().collect();
            self.tx.execute(
                "INSERT INTO v2.lab_indicators(import_id,service_code,code,name,unit,value_type,decimals,display_order,active)
                 SELECT $1,x.* FROM jsonb_to_recordset($2::jsonb)
                    AS x(service_code text,code text,name text,unit text,value_type text,decimals int,display_order int,active bool)",
                &[&id,&json!(rows)]).await?;
            self.tx.execute(
                "INSERT INTO v2.lab_ranges(import_id,service_code,code,sex,min_age_days,max_age_days,low,high,critical_low,critical_high)
                 SELECT $1,x.* FROM jsonb_to_recordset($2::jsonb)
                    AS x(service_code text,code text,sex text,min_age_days int,max_age_days int,low numeric,high numeric,critical_low numeric,critical_high numeric)",
                &[&id,&json!(batch.ranges)]).await?;
            self.tx.execute(
                "INSERT INTO v2.audit_log(actor_id,action,lab_import_id) VALUES($1,'lab.import',$2)",
                &[&self.user.id,&id]).await?;
            versions.push(id);
        }
        Ok(json!({"added":items,"ranges":ranges,"errors":0,"versions":versions,"dry_run":dry_run}))
    }
}
