//! K17: local manager-only CSV imports and read-only reference API.
//! Patient snapshots, prices, drugs and ICD are not rewritten by an import.
use super::{Error, Permission, Result, Session};
use domain::clinic::{clean, date, search_key};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

mod imaging;
mod input;
mod lab;
pub use imaging::{IMAGING_CONVERT_HEADER, compact_imaging_sections, validate_imaging_conversion};
pub use lab::{LAB_CONVERT_HEADER, validate_lab_conversion};

// Only provisional seven-digit service keys for offline validation. Never
// used for an import or a PostgreSQL dry run; those use the actual catalogue.
fn candidate_codes(bytes: &[u8]) -> HashSet<String> {
    csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(bytes)
        .records()
        .filter_map(std::result::Result::ok)
        .filter_map(|row| row.get(0).filter(|s| digits(s, 7)).map(str::to_owned))
        .collect()
}
pub(crate) use input::well_quoted;
pub use input::{BARE_CR_MESSAGE, MAX_BYTES, bare_cr_line};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    kind: String,
    parent_code: Option<String>,
    q: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
    version_id: Option<i64>,
    #[serde(default)]
    include_inactive: bool,
}

#[derive(Default, Serialize)]
struct Item {
    code: String,
    name: String,
    parent_code: Option<String>,
    aliases: String,
    official_code: Option<String>,
    details: BTreeMap<String, String>,
}

fn invalid(field: &'static str) -> Error {
    Error::Catalog {
        code: "CATALOG_INVALID",
        field,
        line: None,
    }
}

fn digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|c| c.is_ascii_digit())
}

fn batch_json(items: Vec<Item>) -> Value {
    let rows = items
        .into_iter()
        .map(|item| {
            let extra = item
                .details
                .values()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" ");
            let mut row = json!(item);
            row["search_key"] = json!(search_key(&format!(
                "{} {} {} {}",
                item.code, item.name, item.aliases, extra
            )));
            row
        })
        .collect();
    Value::Array(rows)
}

// Readers that pin an active catalogue version use the same lock key as imports.
const CATALOG_WRITE_LOCK: &str = "SELECT pg_advisory_xact_lock(20261212,17)";
pub(super) const CATALOG_READ_LOCK: &str = "SELECT pg_advisory_xact_lock_shared(20261212,17)";

impl Session<'_> {
    /// Only called by the local CLI. The caller rolls back the enclosing
    /// session (including idle refresh) for validation, no-op and dry runs.
    pub async fn load_catalog(
        &self,
        command: &str,
        source_doc: &str,
        effective_from: &str,
        bytes: &[u8],
        dry_run: bool,
    ) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        if clean(source_doc).is_empty()
            || source_doc.chars().count() > 300
            || source_doc.chars().any(char::is_control)
        {
            return Err(invalid("source_doc"));
        }
        let effective = date(effective_from).ok_or(invalid("effective_from"))?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
            return Err(invalid("csv"));
        }
        // Reject before the replay-by-hash check, even for an earlier import.
        if matches!(command, "import-lab" | "import-imaging")
            && let Some(issue) = input::bare_cr_issue(bytes)
        {
            return Ok(json!({"added":0,"updated":0,"inactive":0,"errors":1,
                "issues":[issue],"dry_run":dry_run,"versions":[]}));
        }
        // One local writer at a time, with fresh snapshots after waiting.
        // There is no HTTP write operation for standard catalogs.
        self.tx.query_one(CATALOG_WRITE_LOCK, &[]).await?;
        if command == "import-lab" {
            return self.import_lab(source_doc, effective, bytes, dry_run).await;
        }
        if command == "import-imaging" {
            return self
                .import_imaging(source_doc, effective, bytes, dry_run)
                .await;
        }
        let mut parents: HashMap<String, Vec<(String, String)>> = HashMap::new();
        if command == "import-dvhc" {
            for row in self
                .tx
                .query(
                    "SELECT code,name FROM v2.standard_catalog WHERE kind='province' AND active",
                    &[],
                )
                .await?
            {
                let name: String = row.get(1);
                parents
                    .entry(search_key(&name))
                    .or_default()
                    .push((row.get(0), name));
            }
        }
        let parsed = input::parse(command, bytes, &parents)?;
        if parsed.errors > 0 {
            return Ok(
                json!({"added":0,"updated":0,"inactive":0,"errors":parsed.errors,
                "issues":parsed.issues,"dry_run":dry_run,"versions":[]}),
            );
        }
        if parsed.rows.contains_key("technical_pl02") && effective_from < "2026-07-01" {
            return Err(invalid("effective_from"));
        }
        let sha = hex::encode(Sha256::digest(bytes));
        let (mut added, mut updated, mut inactive) = (0i64, 0i64, 0i64);
        let mut versions = Vec::new();
        // A DVHC batch replaces both levels atomically. Replaying even an old
        // file must not reactivate obsolete codes or roll back a later import.
        for (kind, items) in parsed.rows {
            if self
                .tx
                .query_opt(
                    "SELECT 1 FROM v2.catalog_versions WHERE kind=$1 AND sha256=$2",
                    &[&kind, &sha],
                )
                .await?
                .is_some()
            {
                continue;
            }
            let count = i32::try_from(items.len()).map_err(|_| invalid("count"))?;
            let batch = batch_json(items);
            let impact=self.tx.query_one(
                "WITH incoming AS (
                   SELECT * FROM jsonb_to_recordset($2::jsonb) AS x(code text,name text,parent_code text,
                       aliases text,official_code text,details jsonb))
                 SELECT count(*) FILTER (WHERE old.code IS NULL),
                        count(*) FILTER (WHERE i.code IS NOT NULL AND old.code IS NOT NULL AND (
                          NOT old.active OR (i.name,i.parent_code,i.aliases,i.official_code,i.details)
                            IS DISTINCT FROM (old.name,old.parent_code,old.aliases,old.official_code,old.details))),
                        count(*) FILTER (WHERE i.code IS NULL AND old.active)
                 FROM incoming i FULL JOIN (SELECT * FROM v2.standard_catalog WHERE kind=$1) old ON old.code=i.code",
                &[&kind,&batch]).await?;
            added += impact.get::<_, i64>(0);
            updated += impact.get::<_, i64>(1);
            inactive += impact.get::<_, i64>(2);
            if dry_run {
                continue;
            }
            let id:i64=self.tx.query_one(
                "INSERT INTO v2.catalog_versions(kind,source_doc,effective_from,imported_by,row_count,sha256)
                   VALUES($1,$2,$3,$4,$5,$6) RETURNING id",
                &[&kind,&source_doc,&effective,&self.user.id,&count,&sha]).await?.get(0);
            self.tx
                .execute(
                    "UPDATE v2.standard_catalog SET active=false WHERE kind=$1 AND active",
                    &[&kind],
                )
                .await?;
            self.tx.execute(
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
                &[&kind,&id,&batch]).await?;
            self.tx.execute(
                "INSERT INTO v2.catalog_version_items(import_id,kind,code,name,parent_code,aliases,official_code,details)
                 SELECT import_id,kind,code,name,parent_code,aliases,official_code,details || jsonb_build_object('_search_key',search_key) FROM v2.standard_catalog
                 WHERE kind=$1 AND import_id=$2",&[&kind,&id]).await?;
            self.tx.execute(
                "INSERT INTO v2.audit_log(actor_id,action,catalog_import_id) VALUES($1,'catalog.import',$2)",
                &[&self.user.id,&id]).await?;
            versions.push(id);
        }
        Ok(
            json!({"added":added,"updated":updated,"inactive":inactive,"errors":0,"versions":versions,"dry_run":dry_run}),
        )
    }

    fn catalog_page(&self, f: &Filter) -> Result<(i64, i64)> {
        self.require(Permission::CatalogRead)?;
        let technical = matches!(
            f.kind.as_str(),
            "clinical_index" | "technical_pl01" | "technical_pl02"
        );
        if !technical
            && !matches!(
                f.kind.as_str(),
                "province" | "commune" | "ethnicity" | "occupation"
            )
        {
            return Err(invalid("kind"));
        }
        if !technical
            && !self.user.roles.iter().any(|r| {
                matches!(
                    r.as_str(),
                    "admin" | "doctor" | "reception" | "stockkeeper" | "manager"
                )
            })
        {
            return Err(Error::Forbidden);
        }
        let limit = super::page_size(f.limit.or(Some(30)))?;
        let offset = f.offset.unwrap_or(0);
        if offset < 0 {
            return Err(invalid("offset"));
        }
        Ok((limit, offset))
    }

    pub async fn catalog_versions(&self, f: Filter) -> Result<Value> {
        let (limit, offset) = self.catalog_page(&f)?;
        if f.q.is_some() || f.parent_code.is_some() || f.version_id.is_some() || f.include_inactive
        {
            return Err(invalid("kind"));
        }
        let page=self.tx.query_one(
             "WITH versions AS (SELECT * FROM v2.catalog_versions WHERE kind=$1),
                page AS (SELECT * FROM versions ORDER BY id DESC LIMIT $2 OFFSET $3)
              SELECT (SELECT count(*) FROM versions),coalesce(jsonb_agg(to_jsonb(p) ORDER BY p.id DESC),'[]'::jsonb)
              FROM page p",&[&f.kind,&limit,&offset]).await?;
        Ok(json!({"total":page.get::<_,i64>(0),"items":page.get::<_,Value>(1)}))
    }

    pub async fn catalogs(&self, f: Filter) -> Result<Value> {
        let (limit, offset) = self.catalog_page(&f)?;
        if (f.kind == "commune" && !f.parent_code.as_deref().is_some_and(|s| digits(s, 2)))
            || (f.kind != "commune" && f.parent_code.is_some())
        {
            return Err(invalid("parent_code"));
        }
        if f.version_id.is_some_and(|id| id <= 0) {
            return Err(invalid("version_id"));
        }
        let q = f.q.unwrap_or_default();
        if q.chars().count() > 100 || q.contains('\0') {
            return Err(invalid("q"));
        }
        let limit = if f.kind == "commune" {
            limit.min(30)
        } else {
            limit
        };
        // The search key must use the historical label, not today's name.
        // Reuse the current key for the common path; historical keys
        // live inside the immutable row's details, not in a second index.
        let row=self.tx.query_one(
            r#"WITH candidates AS (
              SELECT kind,code,name,parent_code,aliases,official_code,active,details,
                     import_id AS version_id,search_key
              FROM v2.standard_catalog WHERE kind=$1 AND $7::bigint IS NULL AND (active OR $2)
              UNION ALL
              SELECT h.kind,h.code,h.name,h.parent_code,h.aliases,h.official_code,c.active,
                     h.details - '_search_key',h.import_id,h.details->>'_search_key'
              FROM v2.catalog_version_items h JOIN v2.standard_catalog c USING(kind,code)
              WHERE h.kind=$1 AND h.import_id=$7
            ), matches AS (
              SELECT kind,code,name,parent_code,aliases,official_code,active,details,version_id
              FROM candidates WHERE ($3::text IS NULL OR parent_code=$3) AND strpos(search_key,$4)>0
            ), page AS (SELECT * FROM matches ORDER BY code LIMIT $5 OFFSET $6)
            SELECT (SELECT count(*) FROM matches),
              coalesce(jsonb_agg(to_jsonb(p) || CASE WHEN p.kind='technical_pl02' AND $7 IS NULL THEN
                jsonb_build_object('links',(SELECT coalesce(jsonb_agg(
                     jsonb_build_object('fragment',t.part,'needs_review',s.code IS NULL)
                     ORDER BY t.pos),'[]'::jsonb)
                     FROM regexp_split_to_table(p.details->>'ma_lien_ket_pl01','[;,\s]+')
                         WITH ORDINALITY AS t(part,pos)
                     LEFT JOIN v2.standard_catalog s ON s.kind='technical_pl01'
                        AND s.code=t.part AND s.active WHERE t.part<>''))
                ELSE '{}'::jsonb END ORDER BY p.code),'[]'::jsonb) FROM page p"#,
            &[&f.kind,&f.include_inactive,&f.parent_code,&search_key(&q),&limit,&offset,&f.version_id]).await?;
        Ok(json!({"total":row.get::<_,i64>(0),"items":row.get::<_,Value>(1)}))
    }
}
