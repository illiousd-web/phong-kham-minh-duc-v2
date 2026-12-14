//! K20. Per-order transactions; originals (including metadata) never enter the store.
pub mod ecg;
mod ultrasound;
use super::{Error, Permission, Result, Session, page, page_size};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, collections::HashSet};

const CURRENT: &str = "(SELECT id FROM v2.imaging_imports
    WHERE effective_from <= (v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date
    ORDER BY effective_from DESC,id DESC LIMIT 1)";
const ORDER_JSON: &str = "jsonb_build_object('id',o.id,'visit_id',v.id,
    'patient_name',p.full_name,'service_code',o.code,'service_name',o.name,'modality',service.modality)";
const IMAGE_JSON: &str = "jsonb_build_object('id',i.id,'mime',i.mime,
    'width',i.width,'height',i.height,'sha256',i.sha256)";
const LIMIT: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    queue: Option<String>,
    limit: Option<i64>,
    after: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    order_id: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    image_id: String,
    purpose: String,
}
pub struct Inspection {
    pub image: Value,
    pub bytes: Option<Vec<u8>>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    order_id: i64,
    template_code: Option<String>,
    expected_template_id: Option<i64>,
    fields: BTreeMap<String, String>,
    image_ids: Vec<String>,
    expected_version_id: Option<i64>,
    expected_official_id: Option<i64>,
    reason: Option<String>,
    submit: bool,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    order_id: i64,
    version_id: i64,
}

#[derive(Serialize)]
pub struct Upload {
    pub order_id: i64,
    pub mime: &'static str,
    pub width: i32,
    pub height: i32,
    pub sha256: String,
    pub input_sha256: String,
    #[serde(skip_serializing)]
    pub bytes: Vec<u8>,
}
#[derive(Serialize)]
pub enum Command {
    Upload(Upload),
    Ecg(ecg::Pdf),
    Report(Report),
    Approve(Approval),
    Settings(ultrasound::Change),
}
impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        match self {
            Self::Ecg(_) => ("imaging.ecg", Permission::ImagingEntry),
            Self::Upload(_) => ("imaging.upload", Permission::ImagingEntry),
            Self::Report(_) => ("imaging.save", Permission::ImagingEntry),
            Self::Approve(_) => ("imaging.approve", Permission::ImagingApprove),
            Self::Settings(_) => ("imaging.settings", Permission::ProfileManage),
        }
    }
}
fn error(code: &'static str) -> Error {
    Error::Imaging(code)
}
fn valid_image_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Deserialize)]
struct Section {
    key: String,
    required: bool,
}
fn check_fields(
    template: &Value,
    fields: &BTreeMap<String, String>,
    completing: bool,
) -> Result<()> {
    let sections: Vec<Section> = serde_json::from_value(template["sections"].clone())
        .map_err(|_| error("IMAGING_TEMPLATE_MISSING"))?;
    if fields.iter().any(|(k, v)| {
        !sections.iter().any(|s| &s.key == k) || v.chars().count() > 2_000 || v.contains('\0')
    }) {
        return Err(Error::Field("fields"));
    }
    let missing = |key: &str| {
        fields
            .get(key)
            .is_none_or(|s| domain::clinic::clean(s).is_empty())
    };
    if completing
        && (missing("conclusion") || sections.iter().any(|s| s.required && missing(&s.key)))
    {
        return Err(error("IMAGING_INCOMPLETE"));
    }
    Ok(())
}

impl Session<'_> {
    pub async fn imaging_orders(&self, req: List) -> Result<Value> {
        self.require(Permission::ImagingEntry)?;
        let review = match req.queue.as_deref() {
            None | Some("entry") => false,
            Some("review") => {
                self.require(Permission::ImagingApprove)?;
                true
            }
            _ => return Err(Error::Field("queue")),
        };
        let limit = page_size(req.limit)?;
        let after = req.after.unwrap_or(0);
        if after < 0 {
            return Err(Error::Field("after"));
        }
        let rows = self.tx.query(&format!(
            "SELECT {ORDER_JSON} || jsonb_build_object('pending',coalesce(last.stage='submitted' AND last.approved IS NULL,false))
             FROM v2.cls_performed f JOIN v2.cls_orders o ON o.id=f.order_id
             JOIN v2.visits v ON v.id=o.visit_id JOIN v2.patients p ON p.id=v.patient_id
             LEFT JOIN v2.imaging_cases c ON c.order_id=o.id
             JOIN v2.imaging_services service ON service.service_code=o.code
                 AND service.import_id=coalesce(c.import_id,{CURRENT})
             LEFT JOIN LATERAL (SELECT r.stage,a.version_id AS approved FROM v2.imaging_reports r
                  LEFT JOIN v2.imaging_approvals a ON a.version_id=r.id WHERE r.order_id=o.id
                  ORDER BY r.id DESC LIMIT 1) last ON true
             WHERE o.id>$1 AND (NOT $2 OR (last.stage='submitted' AND last.approved IS NULL))
             ORDER BY o.id LIMIT $3"),
            &[&after,&review,&(limit+1)]).await?;
        Ok(page(
            rows.into_iter().map(|r| r.get(0)).collect(),
            limit,
            "id",
        ))
    }

    pub async fn imaging_order(&self, req: Order) -> Result<Value> {
        self.require(Permission::ImagingEntry)?;
        let row = self.tx.query_opt(&format!(
            "SELECT {ORDER_JSON},o.code FROM v2.cls_performed f JOIN v2.cls_orders o ON o.id=f.order_id
             JOIN v2.visits v ON v.id=o.visit_id JOIN v2.patients p ON p.id=v.patient_id
             LEFT JOIN v2.imaging_cases c ON c.order_id=o.id
             JOIN v2.imaging_services service ON service.service_code=o.code
                 AND service.import_id=coalesce(c.import_id,{CURRENT})
             WHERE o.id=$1 FOR SHARE OF o"),
            &[&req.order_id]).await?.ok_or(error("IMAGING_NOT_ELIGIBLE"))?;
        let mut detail: Value = row.get(0);
        let service: &str = row.get(1);
        let modality = detail["modality"]
            .as_str()
            .ok_or(Error::Unavailable)?
            .to_owned();
        let templates = self
            .tx
            .query(
                &format!(
                    "SELECT jsonb_build_object('code',code,'name',name,'sections',sections,'import_id',import_id)
             FROM v2.imaging_templates JOIN v2.imaging_services USING(import_id,service_code)
             WHERE service_code=$1 AND import_id={CURRENT} AND modality=$2 ORDER BY code"
                ),
                &[&service,&modality],
            )
            .await?;
        let images = self.tx.query(&format!(
            "SELECT {IMAGE_JSON} FROM v2.imaging_images i WHERE i.order_id=$1 ORDER BY i.position"),&[&req.order_id]).await?;
        let history = self
            .tx
            .query(
                "SELECT jsonb_build_object('id',r.id,'template',r.template,'fields',r.fields,
               'image_ids',coalesce(x.ids,'[]'::jsonb),'reason',r.reason,'entered_by',r.entered_by,
               'entered_at',extract(epoch from r.entered_at)::bigint,'snapshot',a.snapshot,
               'status',CASE WHEN a.version_id IS NOT NULL THEN 'approved' ELSE r.stage END,
               'approved_by',a.approved_by,'approved_at',extract(epoch from a.approved_at)::bigint)
             FROM v2.imaging_reports r LEFT JOIN v2.imaging_approvals a ON a.version_id=r.id
             LEFT JOIN LATERAL (SELECT jsonb_agg(image_id ORDER BY position) ids
                    FROM v2.imaging_report_images WHERE version_id=r.id) x ON true
             WHERE r.order_id=$1 ORDER BY r.id DESC",
                &[&req.order_id],
            )
            .await?;
        let history: Vec<Value> = history.into_iter().map(|r| r.get(0)).collect();
        detail["official"] = history
            .iter()
            .find(|r| r["status"] == "approved")
            .cloned()
            .unwrap_or(Value::Null);
        detail["pending"] = history
            .first()
            .filter(|r| r["status"] != "approved")
            .cloned()
            .unwrap_or(Value::Null);
        if modality == "ultrasound" {
            detail["ultrasound_self_approval_enabled"] = Value::Bool(
                self.tx
                    .query_one("SELECT enabled FROM v2.ultrasound_settings WHERE id=1", &[])
                    .await?
                    .get(0),
            );
        }
        detail["history"] = Value::Array(history);
        detail["templates"] = Value::Array(templates.into_iter().map(|r| r.get(0)).collect());
        detail["ecg_files"] = ecg::ecg_files(&self.tx, req.order_id).await?;
        detail["images"] = Value::Array(images.into_iter().map(|r| r.get(0)).collect());
        Ok(detail)
    }

    pub async fn imaging_image(&self, req: View) -> Result<Inspection> {
        self.require(Permission::ImagingEntry)?;
        if !valid_image_id(&req.image_id) || !matches!(req.purpose.as_str(), "view" | "download") {
            return Err(Error::Invalid);
        }
        let row = self.tx.query_opt(&format!(
            "SELECT {IMAGE_JSON},CASE WHEN encode(sha256(b.bytes),'hex')=i.sha256 THEN b.bytes END,o.visit_id
             FROM v2.imaging_images i LEFT JOIN v2.imaging_blobs b ON b.image_id=i.id
             JOIN v2.cls_orders o ON o.id=i.order_id WHERE i.id=$1"),
            &[&req.image_id]).await?.ok_or(Error::MissingRecord)?;
        let bytes: Option<Vec<u8>> = row.get(1);
        let action = if bytes.is_none() {
            "imaging.integrity_failed"
        } else if req.purpose == "view" {
            "imaging.view"
        } else {
            "imaging.download"
        };
        self.image_audit(action, row.get(2), &req.image_id).await?;
        // Returning a non-image result here commits the failure audit. Do not
        // leak any part of the suspect bytes, even to an authorized role.
        Ok(Inspection {
            image: row.get(0),
            bytes,
        })
    }

    async fn image_audit(&self, action: &str, visit: i64, id: &str) -> Result<()> {
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,visit_id,imaging_image_id) VALUES($1,$2,$3,$4)",
            &[&self.user.id,&action,&visit,&id]).await?;
        Ok(())
    }

    async fn lock_performed_order(&self, id: i64) -> Result<tokio_postgres::Row> {
        self.tx.query_opt(
            "SELECT o.code,o.visit_id FROM v2.cls_orders o JOIN v2.cls_performed f ON f.order_id=o.id
             WHERE o.id=$1 FOR UPDATE OF o",&[&id]).await?
             .ok_or(error("IMAGING_NOT_ELIGIBLE"))
    }

    async fn ensure_imaging_case(
        &self,
        id: i64,
        service: &str,
        create: bool,
        import_id: Option<i64>,
    ) -> Result<()> {
        if self
            .tx
            .query_opt("SELECT 1 FROM v2.imaging_cases WHERE order_id=$1", &[&id])
            .await?
            .is_some()
        {
            return Ok(());
        }
        if !create
            || self
                .tx
                .execute(
                    &format!(
                        "INSERT INTO v2.imaging_cases(order_id,import_id,service_code)
                         SELECT $1,s.import_id,s.service_code FROM v2.imaging_services s
                         WHERE s.service_code=$2 AND s.import_id=COALESCE($3,{CURRENT})"
                    ),
                    &[&id, &service, &import_id],
                )
                .await?
                != 1
        {
            return Err(error("IMAGING_NOT_ELIGIBLE"));
        }
        Ok(())
    }

    async fn lock_imaging(&self, id: i64, create: bool) -> Result<tokio_postgres::Row> {
        let row = self.lock_performed_order(id).await?;
        self.ensure_imaging_case(id, row.get(0), create, None)
            .await?;
        Ok(row)
    }

    pub(super) async fn change_imaging(&self, cmd: Command) -> Result<Value> {
        self.require(cmd.policy().1)?;
        match cmd {
            Command::Ecg(input) => self.ecg_upload(input).await,
            Command::Upload(input) => self.imaging_upload(input).await,
            Command::Report(input) => self.imaging_save(input).await,
            Command::Approve(input) => self.imaging_approve(input).await,
            Command::Settings(input) => self.set_ultrasound_settings(input).await,
        }
    }

    async fn imaging_upload(&self, input: Upload) -> Result<Value> {
        let row = self.lock_imaging(input.order_id, true).await?;
        if input.bytes.is_empty()
            || input.bytes.len() > 3_145_728
            || input.mime != "image/png"
            || hex::encode(Sha256::digest(&input.bytes)) != input.sha256
        {
            return Err(error("IMAGING_INTEGRITY"));
        }
        if let Some(row) = self
            .tx
            .query_opt(
                "SELECT i.id,coalesce(encode(sha256(b.bytes),'hex')=i.sha256,false)
             FROM v2.imaging_images i LEFT JOIN v2.imaging_blobs b ON b.image_id=i.id
             WHERE i.order_id=$1 AND i.sha256=$2",
                &[&input.order_id, &input.sha256],
            )
            .await?
        {
            if !row.get::<_, bool>(1) {
                return Err(error("IMAGING_INTEGRITY"));
            }
            return Ok(json!({"id":row.get::<_,&str>(0)}));
        }
        let next: i32 = self
            .tx
            .query_one(
                "SELECT coalesce(max(position),0)+1 FROM v2.imaging_images WHERE order_id=$1",
                &[&input.order_id],
            )
            .await?
            .get(0);
        if next > LIMIT as i32 {
            return Err(error("IMAGING_IMAGE_LIMIT"));
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Unavailable)?;
        let id = hex::encode(random);
        self.tx.execute(
            "INSERT INTO v2.imaging_images(id,order_id,position,mime,width,height,sha256,uploaded_by)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
            &[&id,&input.order_id,&next,&input.mime,&input.width,&input.height,&input.sha256,&self.user.id]).await?;
        self.tx
            .execute(
                "INSERT INTO v2.imaging_blobs VALUES($1,$2)",
                &[&id, &input.bytes],
            )
            .await?;
        self.image_audit("imaging.upload", row.get(1), &id).await?;
        Ok(json!({"id":id}))
    }

    async fn image_ids(&self, version: i64) -> Result<Vec<String>> {
        Ok(self.tx.query("SELECT image_id FROM v2.imaging_report_images WHERE version_id=$1 ORDER BY position",
            &[&version]).await?.into_iter().map(|r| r.get(0)).collect())
    }

    async fn selected(&self, order: i64, ids: &[String], completing: bool) -> Result<Vec<Value>> {
        if ids.len() > LIMIT
            || ids.iter().any(|id| !valid_image_id(id))
            || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err(Error::Field("image_ids"));
        }
        if completing && self.verified_ecg_count(order).await? == 0 && ids.is_empty() {
            return Err(error("IMAGING_INCOMPLETE"));
        }
        let rows=self.tx.query(&format!(
            "SELECT {IMAGE_JSON},coalesce(encode(sha256(b.bytes),'hex')=i.sha256,false)
             FROM unnest($2::text[]) WITH ORDINALITY s(id,n) JOIN v2.imaging_images i ON i.id=s.id AND i.order_id=$1
             LEFT JOIN v2.imaging_blobs b ON b.image_id=i.id ORDER BY s.n"), &[&order,&ids]).await?;
        if rows.len() != ids.len() {
            return Err(Error::Field("image_ids"));
        }
        if completing && rows.iter().any(|r| !r.get::<_, bool>(1)) {
            return Err(error("IMAGING_INTEGRITY"));
        }
        Ok(rows.into_iter().map(|r| r.get(0)).collect())
    }

    async fn imaging_save(&self, input: Report) -> Result<Value> {
        let order = self.lock_performed_order(input.order_id).await?;
        let visit: i64 = order.get(1);
        let latest = self.tx.query_opt(
            "SELECT r.id,r.template,r.reason,a.version_id IS NOT NULL,
                (SELECT max(prior.id) FROM v2.imaging_reports prior JOIN v2.imaging_approvals ok ON ok.version_id=prior.id
                  WHERE prior.order_id=r.order_id)
             FROM v2.imaging_reports r LEFT JOIN v2.imaging_approvals a ON a.version_id=r.id
             WHERE r.order_id=$1 ORDER BY r.id DESC LIMIT 1",&[&input.order_id]).await?;
        if latest.as_ref().map(|r| r.get::<_, i64>(0)) != input.expected_version_id
            || latest.as_ref().and_then(|r| r.get::<_, Option<i64>>(4))
                != input.expected_official_id
        {
            return Err(Error::Stale);
        }
        let adjusting = latest.as_ref().is_some_and(|r| r.get::<_, bool>(3));
        let inherited: Option<&str> = latest.as_ref().and_then(|r| r.get(2));
        let reason = input
            .reason
            .as_deref()
            .map(str::trim)
            .or(inherited.filter(|_| !adjusting));
        if (adjusting && reason.is_none())
            || reason.is_some_and(|s| {
                domain::clinic::clean(s).is_empty() || s.chars().count() > 500 || s.contains('\0')
            })
        {
            return Err(Error::Field("reason"));
        }
        let template: Value = match &latest {
            Some(r) => {
                let t: Value = r.get(1);
                if input
                    .template_code
                    .as_deref()
                    .is_some_and(|s| t["code"].as_str() != Some(s))
                {
                    return Err(Error::Field("template_code"));
                }
                t
            }
            None => {
                let expected = input
                    .expected_template_id
                    .ok_or(Error::Field("expected_template_id"))?;
                // The importer takes the exclusive side of this transaction lock.
                // Read CURRENT in a fresh statement after waiting, then hold the
                // shared lock until the snapshot and report commit together.
                self.tx
                    .query_one(super::catalogs::CATALOG_READ_LOCK, &[])
                    .await?;
                let active: Option<i64> = self
                    .tx
                    .query_one(&format!("SELECT {CURRENT}"), &[])
                    .await?
                    .get(0);
                if active != Some(expected) {
                    return Err(error("IMAGING_TEMPLATE_CHANGED"));
                }
                let service: &str = order.get(0);
                self.ensure_imaging_case(input.order_id, service, true, Some(expected))
                    .await?;
                self.tx.query_opt(
                    "SELECT jsonb_build_object('code',code,'name',name,'sections',sections,'import_id',import_id)
                     FROM v2.imaging_templates JOIN v2.imaging_services USING(import_id,service_code)
                     WHERE import_id=$1 AND service_code=$2 AND code=$3 AND modality=(
                        SELECT s.modality FROM v2.imaging_cases c JOIN v2.imaging_services s
                         USING(import_id,service_code) WHERE c.order_id=$4)",
                    &[&expected, &service, &input.template_code, &input.order_id],
                ).await?.ok_or(error("IMAGING_TEMPLATE_MISSING"))?.get(0)
            }
        };
        check_fields(&template, &input.fields, input.submit)?;
        self.selected(input.order_id, &input.image_ids, input.submit)
            .await?;
        let stage = if input.submit { "submitted" } else { "draft" };
        let id: i64 = self
            .tx
            .query_one(
                "INSERT INTO v2.imaging_reports(order_id,template,fields,stage,reason,entered_by)
             VALUES($1,$2,$3,$4,$5,$6) RETURNING id",
                &[
                    &input.order_id,
                    &template,
                    &json!(input.fields),
                    &stage,
                    &reason,
                    &self.user.id,
                ],
            )
            .await?
            .get(0);
        self.tx
            .execute(
                "INSERT INTO v2.imaging_report_images(version_id,order_id,image_id,position)
             SELECT $1,$2,id,n::int FROM unnest($3::text[]) WITH ORDINALITY s(id,n)",
                &[&id, &input.order_id, &input.image_ids],
            )
            .await?;
        if let Some(r) = latest {
            for removed in self
                .image_ids(r.get(0))
                .await?
                .iter()
                .filter(|i| !input.image_ids.contains(i))
            {
                self.image_audit("imaging.detach", visit, removed).await?;
            }
        }
        self.log_clinic(
            if adjusting {
                "imaging.adjust"
            } else if input.submit {
                "imaging.submit"
            } else {
                "imaging.save"
            },
            None,
            Some(visit),
        )
        .await?;
        Ok(json!({"id":id}))
    }

    async fn imaging_approve(&self, input: Approval) -> Result<Value> {
        self.require(Permission::ImagingApprove)?;
        let order = self.lock_imaging(input.order_id, false).await?;
        let visit: i64 = order.get(1);
        let last = self
            .tx
            .query_opt(
                "SELECT r.id,r.stage,r.template,r.fields,r.entered_by,a.version_id IS NOT NULL
             FROM v2.imaging_reports r LEFT JOIN v2.imaging_approvals a ON a.version_id=r.id
             WHERE r.order_id=$1 ORDER BY r.id DESC LIMIT 1",
                &[&input.order_id],
            )
            .await?
            .ok_or(Error::Stale)?;
        if last.get::<_, i64>(0) != input.version_id || last.get::<_, bool>(5) {
            return Err(Error::Stale);
        }
        if last.get::<_, &str>(1) != "submitted" {
            return Err(error("IMAGING_INCOMPLETE"));
        }
        let own:bool=self.tx.query_one(
            "SELECT EXISTS(SELECT FROM v2.imaging_reports mine WHERE mine.order_id=$1 AND mine.entered_by=$2
             AND mine.id>coalesce((SELECT max(r.id) FROM v2.imaging_reports r JOIN v2.imaging_approvals a
                   ON a.version_id=r.id WHERE r.order_id=$1),0))",
            &[&input.order_id,&self.user.id]).await?.get(0);
        // K20 still excludes a co-author from independently approving
        // someone else's submission, including on an ultrasound order.
        let self_approval = if last.get::<_, i64>(4) == self.user.id {
            Some(self.authorize_self_approval(input.order_id).await?)
        } else if own {
            return Err(error("IMAGING_SELF_APPROVAL"));
        } else {
            None
        };
        let template: Value = last.get(2);
        let fields: Value = last.get(3);
        check_fields(
            &template,
            &serde_json::from_value(fields.clone()).map_err(|_| Error::Unavailable)?,
            true,
        )?;
        let images = self
            .selected(
                input.order_id,
                &self.image_ids(input.version_id).await?,
                true,
            )
            .await?;
        let mut snapshot:Value=self.tx.query_one(
            "SELECT jsonb_build_object('patient',jsonb_build_object('id',p.id,'code',p.code,
                   'full_name',p.full_name,'birth_date',p.birth_date),
                'order',jsonb_build_object('id',o.id,'visit_id',o.visit_id,'service_code',o.code,
                   'service_name',o.name,'performed_at',extract(epoch from f.created_at)::bigint))
             FROM v2.cls_orders o JOIN v2.cls_performed f ON f.order_id=o.id JOIN v2.visits v ON v.id=o.visit_id
             JOIN v2.patients p ON p.id=v.patient_id WHERE o.id=$1",&[&input.order_id]).await?.get(0);
        snapshot["template"] = template;
        snapshot["fields"] = fields;
        if let Some(version) = self_approval {
            snapshot["modality"] = json!("ultrasound");
            snapshot["self_approved"] = json!(true);
            snapshot["ultrasound_self_approval_enabled"] = json!(true);
            snapshot["ultrasound_settings_version"] = json!(version);
        }
        snapshot["images"] = Value::Array(images);
        snapshot["ecg_files"] = ecg::ecg_files(&self.tx, input.order_id).await?;
        self.tx.execute(
            "INSERT INTO v2.imaging_approvals(version_id,entered_by,approved_by,snapshot) VALUES($1,$2,$3,$4)",
            &[&input.version_id,&last.get::<_,i64>(4),&self.user.id,&snapshot]).await?;
        if let Some(version) = self_approval {
            self.tx
                .execute(
                    "INSERT INTO v2.audit_log(actor_id,action,visit_id,ultrasound_event)
                 VALUES($1,'imaging.self_approve',$2,$3)",
                    &[
                        &self.user.id,
                        &visit,
                        &json!({"enabled":true,"version":version,
                    "order_id":input.order_id,"version_id":input.version_id}),
                    ],
                )
                .await?;
        } else {
            self.log_clinic("imaging.approve", None, Some(visit))
                .await?;
        }
        Ok(json!({"id":input.version_id}))
    }
}
