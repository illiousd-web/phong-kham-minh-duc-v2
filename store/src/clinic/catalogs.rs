//! D0/L1: reviewed full snapshots of one standard catalog at a time.
//! The client supplies source codes, not generated administrative identities.
//! Kept separate from billing, ICD and drug master data.
use super::{Error, Permission, Result, Session};
use domain::clinic::{clean, date, search_key};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    kind: String,
    parent_code: Option<String>,
    q: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
    #[serde(default)]
    include_inactive: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Import {
    kind: String,
    document_number: String,
    document_date: Option<String>,
    source: String,
    version: String,
    items: Vec<Item>,
    #[serde(skip_serializing)]
    proof: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Item {
    code: String,
    name: String,
    parent_code: Option<String>,
    #[serde(default)]
    aliases: String,
    official_code: Option<String>,
    #[serde(default)]
    details: BTreeMap<String, String>,
}

fn issue(code: &'static str, field: &'static str, line: Option<usize>) -> Error {
    Error::Catalog { code, field, line }
}

fn invalid(field: &'static str) -> Error {
    issue("CATALOG_INVALID", field, None)
}

fn detail_keys(kind: &str) -> Result<&'static [&'static str]> {
    match kind {
        "province" | "ethnicity" | "occupation" => Ok(&[]),
        "commune" => Ok(&["legacy_district", "code_source"]),
        "official_commune" => Ok(&["province_name", "stt"]),
        "clinical_index" => Ok(&[
            "tech_code",
            "loinc",
            "component",
            "property",
            "timing",
            "specimen",
            "method",
            "unit",
        ]),
        "technical_pl01" => Ok(&["chapter"]),
        "technical_pl02" => Ok(&["chapter", "ma_lien_ket_pl01"]),
        _ => Err(invalid("kind")),
    }
}

fn text(s: &str, max: usize) -> bool {
    !s.chars().any(char::is_control) && s.chars().count() <= max && !clean(s).is_empty()
}

fn digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|c| c.is_ascii_digit())
}

fn valid_code(kind: &str, code: &str) -> bool {
    text(code, 80)
        && clean(code) == code
        && match kind {
            "province" => digits(code, 2),
            "official_commune" => digits(code, 5),
            "commune" => code.bytes().all(|b| b.is_ascii_digit()),
            "ethnicity" => {
                matches!(code, "UNKNOWN" | "FOREIGN") || (digits(code, 2) && code != "00")
            }
            "clinical_index" => digits(code, 7),
            _ => true,
        }
}

impl Import {
    fn validate(&self) -> Result<()> {
        let fields = detail_keys(&self.kind)?;
        for (field, value, limit) in [
            ("source", &self.source, 300),
            ("document_number", &self.document_number, 100),
            ("version", &self.version, 100),
        ] {
            if !text(value, limit) {
                return Err(invalid(field));
            }
        }
        if self
            .document_date
            .as_deref()
            .is_some_and(|s| date(s).is_none())
        {
            return Err(invalid("document_date"));
        }
        if !(1..=20_000).contains(&self.items.len()) {
            return Err(invalid("items"));
        }
        let mut codes = HashSet::new();
        let mut official = HashSet::new();
        let mut names = HashSet::new();
        for (n, x) in self.items.iter().enumerate() {
            let bad = |field| issue("CATALOG_INVALID", field, Some(n + 1));
            let duplicate = |field| issue("CATALOG_DUPLICATE", field, Some(n + 1));
            if !valid_code(&self.kind, &x.code) {
                return Err(bad("code"));
            }
            if !codes.insert(&x.code) {
                return Err(duplicate("code"));
            }
            if !text(&x.name, 300) {
                return Err(bad("name"));
            }
            if !x.aliases.is_empty() && !text(&x.aliases, 500) {
                return Err(bad("aliases"));
            }
            if matches!(self.kind.as_str(), "province" | "commune" | "ethnicity")
                && !names.insert((&x.parent_code, clean(&x.name).to_lowercase()))
            {
                return Err(duplicate("name"));
            }
            if self.kind == "commune" {
                if !x.parent_code.as_deref().is_some_and(|s| digits(s, 2)) {
                    return Err(issue("CATALOG_PARENT", "parent_code", Some(n + 1)));
                }
            } else if x.parent_code.is_some() {
                return Err(bad("parent_code"));
            }
            if let Some(c) = &x.official_code {
                if self.kind != "commune" || !digits(c, 5) {
                    return Err(bad("official_code"));
                }
                if !official.insert(c) {
                    return Err(duplicate("official_code"));
                }
            }
            if self.kind == "official_commune"
                && !x.details.get("province_name").is_some_and(|v| text(v, 300))
            {
                return Err(bad("province_name"));
            }
            if x.details.iter().any(|(key, value)| {
                !fields.contains(&key.as_str()) || (!value.is_empty() && !text(value, 2000))
            }) {
                return Err(bad("details"));
            }
        }
        Ok(())
    }

    fn batch(&self) -> Value {
        let mut batch = Vec::with_capacity(self.items.len());
        for x in &self.items {
            let mut row = json!(x);
            let extra = x
                .details
                .values()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            row["search_key"] = json!(search_key(&format!(
                "{} {} {} {} {}",
                x.code,
                x.name,
                x.aliases,
                x.official_code.as_deref().unwrap_or_default(),
                extra
            )));
            batch.push(row);
        }
        Value::Array(batch)
    }
}

impl Session<'_> {
    async fn check_parents(&self, input: &mut Import) -> Result<()> {
        match input.kind.as_str() {
            "commune" => {
                let parents: HashSet<String> = self
                    .tx
                    .query(
                        "SELECT code FROM v2.standard_catalog WHERE kind='province' AND active",
                        &[],
                    )
                    .await?
                    .into_iter()
                    .map(|r| r.get(0))
                    .collect();
                // v1 apply_catalog: an omitted official code never erases a
                // verified mapping for this exact TMS code. Check collisions
                // on the effective snapshot before either preview or apply.
                let codes: Vec<&str> = input.items.iter().map(|x| x.code.as_str()).collect();
                let mut existing: BTreeMap<String, String> = self
                    .tx
                    .query(
                        "SELECT code,official_code FROM v2.standard_catalog
                     WHERE kind='commune' AND official_code IS NOT NULL AND code=ANY($1::text[])",
                        &[&codes],
                    )
                    .await?
                    .into_iter()
                    .map(|r| (r.get(0), r.get(1)))
                    .collect();
                let mut used = HashSet::new();
                for (n, item) in input.items.iter_mut().enumerate() {
                    let source = item
                        .details
                        .entry("code_source".to_owned())
                        .or_insert_with(|| "mã thuế TMS".to_owned());
                    if !matches!(source.as_str(), "mã thuế TMS" | "TMS") {
                        return Err(issue("CATALOG_INVALID", "code_source", Some(n + 1)));
                    }
                    if item.official_code.is_none() {
                        item.official_code = existing.remove(&item.code);
                    }
                    if item
                        .official_code
                        .as_ref()
                        .is_some_and(|c| !used.insert(c.clone()))
                    {
                        return Err(issue("CATALOG_DUPLICATE", "official_code", Some(n + 1)));
                    }
                }
                if let Some(n) = input
                    .items
                    .iter()
                    .position(|x| !x.parent_code.as_ref().is_some_and(|c| parents.contains(c)))
                {
                    return Err(issue("CATALOG_PARENT", "parent_code", Some(n + 1)));
                }
            }
            "province" => {
                // Replace in stages if a province is retired: add parents,
                // move/retire children, then remove obsolete parents.
                let kept: Vec<&str> = input.items.iter().map(|i| i.code.as_str()).collect();
                if self
                    .tx
                    .query_opt(
                        "SELECT 1 FROM v2.standard_catalog WHERE kind='commune' AND active
                        AND NOT (parent_code=ANY($1::text[])) LIMIT 1",
                        &[&kept],
                    )
                    .await?
                    .is_some()
                {
                    return Err(issue("CATALOG_PARENT", "code", None));
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub async fn import_catalog(&self, mut input: Import, apply: bool) -> Result<Value> {
        self.require(Permission::Admin)?;
        input.validate()?;
        // The admin route takes the K1 admin advisory lock before actor locks.
        // Serialize other store callers too and refresh the source revision after waiting.
        self.tx
            .batch_execute("LOCK TABLE v2.standard_catalog IN SHARE ROW EXCLUSIVE MODE")
            .await?;
        let revision: i64 = self
            .tx
            .query_one(
                "SELECT coalesce(max(id),0) FROM v2.catalog_imports WHERE applied AND
              (kind=$1 OR (kind='province' AND $1='commune') OR (kind='commune' AND $1='province')
              OR (kind='technical_pl01' AND $1='technical_pl02'))",
                &[&input.kind],
            )
            .await?
            .get(0);
        let bytes =
            serde_json::to_vec(&(self.user.id, revision, &input)).map_err(|_| invalid("items"))?;
        let mark = hex::encode(Sha256::digest(bytes));
        if apply
            && (input.proof.as_deref() != Some(&mark)
                || self
                    .tx
                    .query_opt(
                        "SELECT 1 FROM v2.catalog_imports WHERE imported_by=$1 AND fingerprint=$2
                AND NOT applied LIMIT 1",
                        &[&self.user.id, &mark],
                    )
                    .await?
                    .is_none())
        {
            return Err(issue("CATALOG_STALE", "proof", None));
        }
        self.check_parents(&mut input).await?;
        // v1 counts an upsert of any existing code (including a reactivation)
        // as updated. Only newly retired rows count towards inactive.
        let codes: Vec<&str> = input.items.iter().map(|x| x.code.as_str()).collect();
        let impact = self
            .tx
            .query_one(
                "SELECT count(*) FILTER (WHERE old.code IS NULL),
                    count(*) FILTER (WHERE incoming.code IS NOT NULL AND old.code IS NOT NULL),
                    count(*) FILTER (WHERE incoming.code IS NULL AND old.active)
             FROM unnest($2::text[]) AS incoming(code)
             FULL JOIN (SELECT code,active FROM v2.standard_catalog WHERE kind=$1) old
             ON old.code=incoming.code",
                &[&input.kind, &codes],
            )
            .await?;
        let (added, updated, inactive): (i64, i64, i64) =
            (impact.get(0), impact.get(1), impact.get(2));
        let day = input.document_date.as_deref().and_then(date);
        let count = input.items.len() as i32;
        let id: i64 = self
            .tx
            .query_one(
                "INSERT INTO v2.catalog_imports(kind,document_number,document_date,source,version,
                 fingerprint,imported_by,row_count,applied)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id",
                &[
                    &input.kind,
                    &input.document_number,
                    &day,
                    &input.source,
                    &input.version,
                    &mark,
                    &self.user.id,
                    &count,
                    &apply,
                ],
            )
            .await?
            .get(0);
        let event = if apply {
            "catalog.import"
        } else {
            "catalog.preview"
        };
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,catalog_import_id) VALUES($1,$2,$3)",
                &[&self.user.id, &event, &id],
            )
            .await?;
        if !apply {
            let rows: Vec<Value> = input
                .items
                .iter()
                .take(30)
                .map(|x| {
                    let mut row = json!(x);
                    row["active"] = json!(true);
                    row["kind"] = json!(input.kind);
                    row
                })
                .collect();
            return Ok(json!({"fingerprint":mark,"total":count,"items":rows,
                "added":added,"updated":updated,"inactive":inactive}));
        }
        // Never delete old codes, rewrite a patient snapshot or auto-register a service.
        self.tx
            .execute(
                "UPDATE v2.standard_catalog SET active=false WHERE kind=$1 AND active",
                &[&input.kind],
            )
            .await?;
        self.tx
            .execute(
                "INSERT INTO v2.standard_catalog(kind,code,name,parent_code,aliases,official_code,
                  active,details,search_key,import_id,parent_kind)
             SELECT $1,x.code,x.name,x.parent_code,x.aliases,x.official_code,true,x.details,
                    x.search_key,$2,CASE WHEN $1='commune' THEN 'province' END
             FROM jsonb_to_recordset($3::jsonb) AS x(code text,name text,parent_code text,
                 aliases text,official_code text,details jsonb,search_key text)
             ON CONFLICT(kind,code) DO UPDATE SET
                 name=excluded.name,parent_code=excluded.parent_code,aliases=excluded.aliases,
                 official_code=excluded.official_code,active=true,details=excluded.details,
                 search_key=excluded.search_key,import_id=excluded.import_id",
                &[&input.kind, &id, &input.batch()],
            )
            .await?;
        Ok(json!({"imported":count,"import_id":id,
            "added":added,"updated":updated,"inactive":inactive}))
    }

    pub async fn catalogs(&self, f: Filter) -> Result<Value> {
        self.require(Permission::CatalogRead)?;
        detail_keys(&f.kind)?;
        let admin = Permission::Admin.allows(&self.user.roles);
        let can_read = self.user.roles.iter().any(|r| {
            r == "doctor"
                || r == "reception"
                || (r == "lab"
                    && matches!(
                        f.kind.as_str(),
                        "clinical_index" | "technical_pl01" | "technical_pl02"
                    ))
        });
        if !admin && (!can_read || f.include_inactive) {
            return Err(Error::Forbidden);
        }
        if (f.kind == "commune" && !f.parent_code.as_deref().is_some_and(|s| digits(s, 2)))
            || (f.kind != "commune" && f.parent_code.is_some())
        {
            return Err(invalid("parent_code"));
        }
        let q = f.q.unwrap_or_default();
        if q.chars().count() > 100 || q.contains('\0') {
            return Err(invalid("q"));
        }
        let limit = super::page_size(f.limit.or(Some(30)))?;
        let limit = if f.kind == "commune" {
            limit.min(30)
        } else {
            limit
        };
        let offset = f.offset.unwrap_or(0);
        if offset < 0 {
            return Err(invalid("offset"));
        }
        // One database snapshot for total, rows and *exact* PL02→PL01 links.
        // A broken source token is returned for review; never guess a correction.
        let row = self
            .tx
            .query_one(
                r#"WITH matches AS (
              SELECT kind,code,name,parent_code,aliases,official_code,active,details
              FROM v2.standard_catalog WHERE kind=$1 AND (active OR $2)
              AND ($3::text IS NULL OR parent_code=$3) AND strpos(search_key,$4)>0
            ), page AS (SELECT * FROM matches ORDER BY code LIMIT $5 OFFSET $6)
            SELECT (SELECT count(*) FROM matches),
              coalesce(jsonb_agg(to_jsonb(p) || CASE WHEN p.kind='technical_pl02' THEN
                jsonb_build_object('links',(SELECT coalesce(jsonb_agg(
                     jsonb_build_object('fragment',t.part,'needs_review',s.code IS NULL)
                     ORDER BY t.pos),'[]'::jsonb)
                     FROM regexp_split_to_table(p.details->>'ma_lien_ket_pl01','[;,\s]+')
                         WITH ORDINALITY AS t(part,pos)
                     LEFT JOIN v2.standard_catalog s ON s.kind='technical_pl01'
                        AND s.code=t.part AND s.active WHERE t.part<>''))
                ELSE '{}'::jsonb END ORDER BY p.code),'[]'::jsonb) FROM page p"#,
                &[
                    &f.kind,
                    &f.include_inactive,
                    &f.parent_code,
                    &search_key(&q),
                    &limit,
                    &offset,
                ],
            )
            .await?;
        Ok(json!({"total":row.get::<_,i64>(0),"items":row.get::<_,Value>(1)}))
    }
}
