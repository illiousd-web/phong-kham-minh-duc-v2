//! K20: the manager, not the HTTP caller or a substring of the service
//! name, classifies imaging services. An entire import is one version.
use super::{
    BTreeMap, Deserialize, HashSet, Result, Serialize, Session, Value, digits, input, invalid, json,
};
use csv::StringRecord;
use sha2::{Digest, Sha256};
use time::Date;

pub const IMAGING_CONVERT_HEADER: &str = "service_code,modality,code,name,sections";
type Checked<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Section {
    key: String,
    label: String,
    required: bool,
}

fn sections(raw: &str) -> Checked<Vec<Section>> {
    let items: Vec<Section> = serde_json::from_str(raw).map_err(|_| "sections")?;
    if !(1..=32).contains(&items.len()) {
        return Err("section_count");
    }
    let mut keys = HashSet::new();
    let mut conclusion = false;
    for item in &items {
        let key = item.key.as_str();
        if !(1..=40).contains(&key.len())
            || !key.as_bytes()[0].is_ascii_lowercase()
            || !key
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        {
            return Err("section_key");
        }
        if !keys.insert(key) {
            return Err("duplicate_section_key");
        }
        if !input::valid_text(&item.label, 160) {
            return Err("section_label");
        }
        if key == "conclusion" {
            conclusion = item.required;
        }
    }
    if !conclusion {
        return Err("conclusion_required");
    }
    Ok(items)
}

#[derive(Serialize)]
struct Template {
    service_code: String,
    code: String,
    name: String,
    sections: Vec<Section>,
}

#[derive(Default)]
struct Batch {
    // An empty set means an explicit designation without any template.
    services: BTreeMap<String, (String, HashSet<String>)>,
    templates: Vec<Template>,
    issues: Vec<Value>,
}

impl Batch {
    fn add(&mut self, row: &StringRecord, active: &HashSet<String>) -> Checked<()> {
        if row.len() != 5 {
            return Err("columns");
        }
        let service = &row[0];
        if !digits(service, 7) || !active.contains(service) {
            return Err("service_code");
        }
        let modality = &row[1];
        if !matches!(modality, "imaging" | "ultrasound" | "ecg") {
            return Err("modality");
        }
        let code = &row[2];
        let empty = row.iter().skip(2).all(str::is_empty);
        if let Some((declared, codes)) = self.services.get(service) {
            if declared != modality {
                return Err("modality");
            }
            if empty || codes.is_empty() {
                return Err("duplicate_service_declaration");
            }
            if codes.contains(code) {
                return Err("duplicate_template");
            }
        }
        if empty {
            self.services
                .insert(service.to_owned(), (modality.to_owned(), HashSet::new()));
            return Ok(());
        }
        if !(1..=40).contains(&code.len())
            || !code.bytes().all(|x| {
                x.is_ascii_uppercase() || x.is_ascii_digit() || matches!(x, b'_' | b'.' | b'-')
            })
        {
            return Err("code");
        }
        if !input::valid_text(&row[3], 300) {
            return Err("name");
        }
        self.templates.push(Template {
            service_code: service.to_owned(),
            code: code.to_owned(),
            name: row[3].to_owned(),
            sections: sections(&row[4])?,
        });
        self.services
            .entry(service.to_owned())
            .or_insert_with(|| (modality.to_owned(), HashSet::new()))
            .1
            .insert(code.to_owned());
        Ok(())
    }
}

fn parse(bytes: &[u8], active: &HashSet<String>) -> Result<Batch> {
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
        // As for import-lab, reject multi-line records and never echo
        // either the CSV input or the deserializer's potentially sensitive error.
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let checked = match std::str::from_utf8(line) {
            Err(_) => Err("utf8"),
            Ok(IMAGING_CONVERT_HEADER) if n == 0 => Ok(()),
            Ok(_) if n == 0 => Err("header"),
            Ok(s) if !input::well_quoted(s) => Err("csv"),
            Ok(_) => {
                let mut reader = csv::ReaderBuilder::new()
                    .has_headers(false)
                    .trim(csv::Trim::All)
                    .from_reader(line);
                match reader.records().next() {
                    Some(Ok(row)) => batch.add(&row, active),
                    _ => Err("csv"),
                }
            }
        };
        if let Err(field) = checked {
            batch.issues.push(json!({"line":n+1,"field":field}));
        }
    }
    if batch.services.is_empty() && batch.issues.is_empty() {
        batch.issues.push(json!({"line":2,"field":"items"}));
    }
    Ok(batch)
}

/// Offline KD1 syntax and cross-row checks, not a target DB check.
pub fn validate_imaging_conversion(bytes: &[u8]) -> Result<Vec<Value>> {
    if let Some(issue) = input::bare_cr_issue(bytes) {
        return Ok(vec![issue]);
    }
    Ok(parse(bytes, &super::candidate_codes(bytes))?.issues)
}

/// Use the same typed decoder as import-imaging (including duplicate field
/// and section checks), then strip JSON formatting outside strings.
pub fn compact_imaging_sections(value: &str) -> std::result::Result<String, &'static str> {
    serde_json::to_string(&sections(value)?).map_err(|_| "sections")
}

impl Session<'_> {
    // load_catalog has already authenticated the manager and acquired the
    // same xact lock as the K17 and K19 catalogues, even for a dry run.
    pub(super) async fn import_imaging(
        &self,
        source: &str,
        effective: Date,
        bytes: &[u8],
        dry_run: bool,
    ) -> Result<Value> {
        let sha = hex::encode(Sha256::digest(bytes));
        if self
            .tx
            .query_opt("SELECT 1 FROM v2.imaging_imports WHERE sha256=$1", &[&sha])
            .await?
            .is_some()
        {
            return Ok(json!({"added":0,"services":0,"errors":0,"versions":[],"dry_run":dry_run}));
        }
        let active = self
            .tx
            .query(
                "SELECT code FROM v2.standard_catalog WHERE kind='clinical_index' AND active",
                &[],
            )
            .await?
            .into_iter()
            .map(|r| r.get(0))
            .collect();
        let batch = parse(bytes, &active)?;
        if !batch.issues.is_empty() {
            return Ok(
                json!({"added":0,"services":0,"errors":batch.issues.len(),"issues":batch.issues,"versions":[],"dry_run":dry_run}),
            );
        }
        let mut versions: Vec<i64> = Vec::new();
        if !dry_run {
            let count = i32::try_from(
                batch.templates.len()
                    + batch
                        .services
                        .values()
                        .filter(|(_, codes)| codes.is_empty())
                        .count(),
            )
            .map_err(|_| invalid("count"))?;
            let id: i64 = self.tx.query_one(
                "INSERT INTO v2.imaging_imports(source_doc,effective_from,imported_by,row_count,sha256)
                 VALUES($1,$2,$3,$4,$5) RETURNING id",
                &[&source,&effective,&self.user.id,&count,&sha]).await?.get(0);
            let (codes, modalities): (Vec<_>, Vec<_>) = batch
                .services
                .iter()
                .map(|(code, (modality, _))| (code, modality))
                .unzip();
            self.tx
                .execute(
                    "INSERT INTO v2.imaging_services(import_id,service_code,modality)
                 SELECT $1,* FROM unnest($2::text[],$3::text[])",
                    &[&id, &codes, &modalities],
                )
                .await?;
            self.tx
                .execute(
                    "INSERT INTO v2.imaging_templates(import_id,service_code,code,name,sections)
                 SELECT $1,x.* FROM jsonb_to_recordset($2::jsonb)
                    AS x(service_code text,code text,name text,sections jsonb)",
                    &[&id, &json!(batch.templates)],
                )
                .await?;
            self.tx.execute(
                "INSERT INTO v2.audit_log(actor_id,action,imaging_import_id) VALUES($1,'imaging.import',$2)",
                &[&self.user.id,&id]).await?;
            versions.push(id);
        }
        Ok(
            json!({"added":batch.templates.len(),"services":batch.services.len(),"errors":0,"versions":versions,"dry_run":dry_run}),
        )
    }
}
