//! KN1: ECG files belong to the performed, modality-pinned order, never a client-supplied service.
use super::{Error, Permission, Result, Session, error, valid_image_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_postgres::Transaction;

const META: &str = "jsonb_build_object('id',e.id,'order_id',e.order_id,'file_name',e.file_name,
    'byte_size',e.byte_size,'pages',e.pages,'sha256',e.sha256,'uploaded_by',e.uploaded_by,
    'uploaded_at',extract(epoch from e.uploaded_at)::bigint)";
const VERIFIED: &str = "encode(sha256(decode(e.data_base64,'base64')),'hex')=e.sha256";

#[derive(Serialize)]
pub struct Pdf {
    pub order_id: i64,
    pub file_name: String,
    pub byte_size: i32,
    pub pages: i32,
    pub sha256: String,
    #[serde(skip_serializing)]
    pub data_base64: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    file_id: String,
    purpose: String,
}

pub(super) async fn ecg_files(tx: &Transaction<'_>, order_id: i64) -> Result<Value> {
    let row = tx
        .query_one(
            &format!(
                "SELECT coalesce(jsonb_agg({META} ORDER BY e.position),'[]'::jsonb)
         FROM v2.ecg_files e WHERE e.order_id=$1"
            ),
            &[&order_id],
        )
        .await?;
    Ok(row.get(0))
}

impl Session<'_> {
    async fn ecg_audit(&self, action: &str, visit: i64, id: &str) -> Result<()> {
        self.tx.execute(
            "INSERT INTO v2.audit_log(actor_id,action,visit_id,ecg_file_id) VALUES($1,$2,$3,$4)",
            &[&self.user.id,&action,&visit,&id]).await?;
        Ok(())
    }

    pub(super) async fn ecg_upload(&self, pdf: Pdf) -> Result<Value> {
        self.require(Permission::ImagingEntry)?;
        // Same order lock as save/approve and all competing file uploads; keep
        // the catalogue stable until the case is pinned for the first time.
        let order = self.lock_performed_order(pdf.order_id).await?;
        self.tx
            .query_one(super::super::catalogs::CATALOG_READ_LOCK, &[])
            .await?;
        self.ensure_imaging_case(pdf.order_id, order.get(0), true, None)
            .await?;
        let modality: String = self.tx.query_one(
            "SELECT s.modality FROM v2.imaging_cases c JOIN v2.imaging_services s USING(import_id,service_code)
             WHERE c.order_id=$1", &[&pdf.order_id]).await?.get(0);
        if modality != "ecg" {
            return Err(error("ECG_ONLY"));
        }
        if let Some(row) = self
            .tx
            .query_opt(
                &format!(
                    "SELECT id,{VERIFIED} FROM v2.ecg_files e WHERE order_id=$1 AND sha256=$2"
                ),
                &[&pdf.order_id, &pdf.sha256],
            )
            .await?
        {
            if !row.get::<_, bool>(1) {
                return Err(error("IMAGING_INTEGRITY"));
            }
            return Ok(json!({"id":row.get::<_,&str>(0)}));
        }
        // The reviewer sees the same immutable list that was submitted.
        let check = self.tx.query_one(
            "SELECT EXISTS(SELECT FROM v2.imaging_reports WHERE order_id=$1 AND stage='submitted'),
               coalesce(max(position),0)+1 FROM v2.ecg_files WHERE order_id=$1", &[&pdf.order_id]).await?;
        if check.get::<_, bool>(0) {
            return Err(error("ECG_LOCKED"));
        }
        let next: i32 = check.get(1);
        if next > 3 {
            return Err(error("ECG_FILE_LIMIT"));
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Unavailable)?;
        let id = hex::encode(random);
        if self.tx.execute(
            "INSERT INTO v2.ecg_files(id,order_id,position,file_name,byte_size,pages,sha256,uploaded_by,data_base64)
             SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9 WHERE encode(sha256(decode($9,'base64')),'hex')=$7",
            &[&id,&pdf.order_id,&next,&pdf.file_name,&pdf.byte_size,&pdf.pages,&pdf.sha256,
              &self.user.id,&pdf.data_base64]).await? != 1 {
            return Err(error("IMAGING_INTEGRITY"));
        }
        self.ecg_audit("ecg.upload", order.get(1), &id).await?;
        Ok(json!({"id":id}))
    }

    pub async fn ecg_file(&self, req: View) -> Result<Value> {
        self.require(Permission::ImagingEntry)?;
        if !valid_image_id(&req.file_id) || !matches!(req.purpose.as_str(), "view" | "download") {
            return Err(Error::Invalid);
        }
        let row = self
            .tx
            .query_opt(
                &format!(
                    "SELECT {META},CASE WHEN {VERIFIED} THEN e.data_base64 END,o.visit_id
             FROM v2.ecg_files e JOIN v2.cls_orders o ON o.id=e.order_id
             JOIN v2.imaging_cases c ON c.order_id=o.id JOIN v2.imaging_services s
               ON (s.import_id,s.service_code)=(c.import_id,c.service_code)
             WHERE e.id=$1 AND s.modality='ecg'"
                ),
                &[&req.file_id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        let data: Option<&str> = row.get(1);
        let action = match data {
            None => "ecg.integrity_failed",
            Some(_) if req.purpose == "view" => "ecg.view",
            Some(_) => "ecg.download",
        };
        self.ecg_audit(action, row.get(2), &req.file_id).await?;
        let file: Value = row.get(0);
        Ok(match data {
            Some(data) => json!({"integrity":"verified","file":file,"data_base64":data}),
            None => json!({"integrity":"corrupt","file":file}),
        })
    }

    pub(super) async fn verified_ecg_count(&self, order: i64) -> Result<i64> {
        let row=self.tx.query_one(&format!(
            "SELECT count(*),coalesce(bool_and({VERIFIED}),true) FROM v2.ecg_files e WHERE e.order_id=$1"),
            &[&order]).await?;
        if !row.get::<_, bool>(1) {
            return Err(error("IMAGING_INTEGRITY"));
        }
        Ok(row.get(0))
    }
}
