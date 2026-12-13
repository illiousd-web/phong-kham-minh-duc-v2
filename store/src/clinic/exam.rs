use super::*;
use domain::clinic::{bmi_tenths, clean, search_key};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    visit_id: i64,
    version: i64,
    content: Value,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Finish {
    visit_id: i64,
    version: i64,
    visit_version: i64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Correction {
    visit_id: i64,
    revision: i64,
    reason: Option<String>,
    content: Value,
}

const VITALS: [(&str, i64, i64); 7] = [
    ("pulse", 20, 250),
    ("systolic", 40, 300),
    ("diastolic", 20, 200),
    ("temperature_c", 300, 450),
    ("weight_kg", 1, 5000),
    ("height_cm", 200, 2600),
    ("spo2", 1, 100),
];

fn measure(
    content: &Value,
    key: &'static str,
    min: i64,
    max: i64,
    scale: i64,
) -> Result<Option<i64>> {
    let Some(value) = content.get(key) else {
        return Ok(None);
    };
    let number = value.as_f64().ok_or(Error::Field(key))? * scale as f64;
    if number.fract() != 0.0 || number < min as f64 || number > max as f64 {
        return Err(Error::Field(key));
    }
    Ok(Some(number as i64))
}

fn validate(content: &Value, complete: bool) -> Result<(Vec<String>, Option<i64>)> {
    let map = content.as_object().ok_or(Error::Field("content"))?;
    let texts = ["reason", "clinical", "conclusion"];
    for field in map.keys() {
        if !texts.contains(&field.as_str())
            && !matches!(field.as_str(), "primary" | "secondary")
            && !VITALS.iter().any(|v| v.0 == field)
        {
            return Err(Error::Invalid);
        }
    }
    for key in texts {
        if let Some(v) = map.get(key) {
            let text = v.as_str().ok_or(Error::Field(key))?;
            if text.contains('\0') || text.chars().count() > 4000 {
                return Err(Error::Field(key));
            }
        }
    }
    let mut values = [None; 7];
    for (i, (key, min, max)) in VITALS.into_iter().enumerate() {
        values[i] = measure(
            content,
            key,
            min,
            max,
            if (3..=5).contains(&i) { 10 } else { 1 },
        )?;
    }
    if let (Some(s), Some(d)) = (values[1], values[2])
        && s <= d
    {
        return Err(Error::Field("diastolic"));
    }
    let bmi = values[4].zip(values[5]).and_then(|(w, h)| bmi_tenths(w, h));
    let mut codes = vec![];
    if complete || map.contains_key("primary") {
        codes.push(
            content["primary"]
                .as_str()
                .ok_or(Error::Field("primary"))?
                .to_string(),
        );
    }
    if let Some(v) = map.get("secondary") {
        for code in v.as_array().ok_or(Error::Field("secondary"))? {
            let code = code.as_str().ok_or(Error::Field("secondary"))?.to_string();
            if codes.contains(&code) {
                return Err(Error::Field("secondary"));
            }
            codes.push(code);
        }
    }
    Ok((codes, bmi))
}

impl Session<'_> {
    pub async fn import_icd(&self, bytes: &[u8]) -> Result<()> {
        self.require(Permission::Admin)?;
        let mut csv = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .from_reader(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes));
        if !csv
            .headers()
            .map_err(|_| Error::Invalid)?
            .iter()
            .eq(["code", "name", "parent"])
        {
            return Err(Error::Invalid);
        }
        self.tx
            .batch_execute("LOCK TABLE v2.icd IN SHARE ROW EXCLUSIVE MODE")
            .await?;
        let mut seen = HashSet::new();
        let stmt=self.tx.prepare("INSERT INTO v2.icd(code,name,search_name,parent) VALUES ($1,$2,$3,$4)
            ON CONFLICT(code) DO UPDATE SET name=excluded.name,search_name=excluded.search_name,parent=excluded.parent").await?;
        for row in csv.deserialize::<(String, String, Option<String>)>() {
            let (code, name, parent) = row.map_err(|_| Error::Invalid)?;
            let name = clean(&name);
            if !seen.insert(code.clone()) || name.is_empty() {
                return Err(Error::Invalid);
            }
            self.tx
                .execute(&stmt, &[&code, &name, &search_key(&name), &parent])
                .await?;
        }
        // Only nodes reachable from a root are valid. Also rejects missing parents.
        if seen.is_empty()
            || !self
                .tx
                .query_one(
                    "WITH RECURSIVE tree AS (
           SELECT code FROM v2.icd WHERE parent IS NULL UNION ALL
           SELECT i.code FROM v2.icd i JOIN tree t ON i.parent=t.code)
           SELECT (SELECT count(*) FROM tree)=(SELECT count(*) FROM v2.icd)",
                    &[],
                )
                .await?
                .get::<_, bool>(0)
        {
            return Err(Error::Invalid);
        }
        self.log_clinic("icd.import", None, None).await
    }

    pub async fn icd(
        &self,
        q: Option<&str>,
        parent: Option<&str>,
        after: Option<&str>,
    ) -> Result<Value> {
        self.require(Permission::Examine)?;
        let q = search_key(q.unwrap_or(""));
        let rows = self
            .tx
            .query(
                "SELECT code,name,parent FROM v2.icd WHERE code>$1
            AND ($2::text IS NULL OR parent=$2) AND (strpos(code,$3)>0 OR strpos(search_name,$4)>0)
            ORDER BY code LIMIT 51",
                &[&after.unwrap_or(""), &parent, &q.to_ascii_uppercase(), &q],
            )
            .await?;
        Ok(page(rows.iter().map(|r|json!({"code":r.get::<_,&str>(0),"name":r.get::<_,&str>(1),"parent":r.get::<_,Option<&str>>(2)})).collect(),50,"code"))
    }

    async fn own_exam(&self, id: i64) -> Result<String> {
        self.require(Permission::Examine)?;
        let row = self
            .tx
            .query_opt(
                "SELECT status FROM v2.visits WHERE id=$1 FOR UPDATE",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        let owner=self.tx.query_opt("SELECT actor_id FROM v2.audit_log WHERE visit_id=$1 AND action='queue.start' ORDER BY id DESC LIMIT 1",&[&id]).await?;
        if owner.and_then(|r| r.get::<_, Option<i64>>(0)) != Some(self.user.id) {
            return Err(Error::Forbidden);
        }
        Ok(row.get(0))
    }

    async fn render_exam(&self, id: i64, content: &Value, complete: bool) -> Result<Value> {
        let (codes, bmi) = validate(content, complete)?;
        let rows = self
            .tx
            .query(
                "SELECT c.code,i.name FROM unnest($1::text[]) WITH ORDINALITY c(code,n)
          LEFT JOIN v2.icd i ON i.code=c.code ORDER BY c.n",
                &[&codes],
            )
            .await?;
        let mut diagnoses = vec![];
        for (i, r) in rows.iter().enumerate() {
            let name = r.get::<_, Option<&str>>(1).ok_or(Error::Field(
                if i == 0 && content.get("primary").is_some() {
                    "primary"
                } else {
                    "secondary"
                },
            ))?;
            diagnoses.push(json!({"code":r.get::<_,&str>(0),"name":name}));
        }
        let patient:Value=self.tx.query_one("SELECT jsonb_build_object('code',p.code,'full_name',p.full_name,'birth_date',p.birth_date,'service_date',v.service_date)
          FROM v2.visits v JOIN v2.patients p ON p.id=v.patient_id WHERE v.id=$1",&[&id]).await?.get(0);
        Ok(
            json!({"patient":patient,"content":content,"diagnoses":diagnoses,"bmi":bmi.map(|n|n as f64/10.0)}),
        )
    }

    pub async fn save_exam(&self, d: Draft) -> Result<Value> {
        let id = d.visit_id;
        if self.own_exam(id).await? != "in_progress" {
            return Err(Error::ExamLocked);
        }
        let rendered = self.render_exam(id, &d.content, false).await?;
        let updated = if d.version == 0 {
            self.tx.execute("INSERT INTO v2.exam_drafts(visit_id,version,content) VALUES ($1,1,$2) ON CONFLICT DO NOTHING",&[&id,&d.content]).await?
        } else {
            self.tx.execute("UPDATE v2.exam_drafts SET content=$2,version=version+1 WHERE visit_id=$1 AND version=$3",&[&id,&d.content,&d.version]).await?
        };
        if updated != 1 {
            return Err(Error::Stale);
        }
        self.log_clinic("exam.draft", None, Some(id)).await?;
        Ok(json!({"version":d.version+1,"bmi":rendered["bmi"]}))
    }

    pub async fn read_exam(&self, id: i64, revision: Option<i64>) -> Result<Value> {
        self.own_exam(id).await?;
        self.log_clinic("exam.view", None, Some(id)).await?;
        if revision.is_none()
            && let Some(row) = self
                .tx
                .query_opt(
                    "SELECT version,content FROM v2.exam_drafts WHERE visit_id=$1",
                    &[&id],
                )
                .await?
        {
            let data = self.render_exam(id, &row.get(1), false).await?;
            return Ok(json!({"state":"draft","version":row.get::<_,i64>(0),"data":data}));
        }
        self.tx.query_opt("SELECT jsonb_build_object('state','completed','revision',revision,'reason',reason,
            'data',content,'doctor_id',doctor_id,'recorded_at',recorded_at) FROM v2.exam_snapshots
            WHERE visit_id=$1 AND ($2::bigint IS NULL OR revision=$2) ORDER BY revision DESC LIMIT 1",
            &[&id,&revision]).await?.map(|r|r.get(0)).ok_or(Error::MissingRecord)
    }

    pub(super) async fn finish(&self, f: Finish) -> Result<Value> {
        let id = f.visit_id;
        if self.own_exam(id).await? != "in_progress" {
            return Err(Error::ExamLocked);
        }
        let row = self
            .tx
            .query_opt(
                "SELECT content FROM v2.exam_drafts WHERE visit_id=$1 AND version=$2",
                &[&id, &f.version],
            )
            .await?
            .ok_or(Error::Stale)?;
        let snapshot = self.render_exam(id, &row.get(0), true).await?;
        let visit = self
            .move_visit(id, f.visit_version, "completed", None)
            .await?;
        self.tx.execute("INSERT INTO v2.exam_snapshots(visit_id,revision,doctor_id,content) VALUES ($1,1,$2,$3)",&[&id,&self.user.id,&snapshot]).await?;
        self.tx
            .execute("DELETE FROM v2.exam_drafts WHERE visit_id=$1", &[&id])
            .await?;
        self.log_clinic("exam.finish", None, Some(id)).await?;
        Ok(json!({"revision":1,"visit":visit}))
    }

    pub(super) async fn correct(&self, c: Correction) -> Result<Value> {
        let id = c.visit_id;
        if self.own_exam(id).await? != "completed" {
            return Err(Error::ExamLocked);
        }
        let reason = clean(c.reason.as_deref().unwrap_or(""));
        if !(1..=500).contains(&reason.chars().count()) {
            return Err(Error::Field("reason"));
        }
        let latest=self.tx.query_opt("SELECT revision FROM v2.exam_snapshots WHERE visit_id=$1 ORDER BY revision DESC LIMIT 1",&[&id]).await?.ok_or(Error::MissingRecord)?;
        if latest.get::<_, i64>(0) != c.revision {
            return Err(Error::Stale);
        }
        let next = c.revision + 1;
        let snapshot = self.render_exam(id, &c.content, true).await?;
        self.tx.execute("INSERT INTO v2.exam_snapshots(visit_id,revision,doctor_id,content,reason) VALUES ($1,$2,$3,$4,$5)",&[&id,&next,&self.user.id,&snapshot,&reason]).await?;
        self.log_clinic("exam.correct", None, Some(id)).await?;
        Ok(json!({"revision":next}))
    }
}
