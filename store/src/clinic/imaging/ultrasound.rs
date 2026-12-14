//! A singleton, revision-checked switch for explicitly classified ultrasound only.
use super::{Error, Permission, Result, Session, Value, error, json};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    expected_version: i64,
    enabled: bool,
}

impl Session<'_> {
    pub async fn ultrasound_settings(&self) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        Ok(self
            .tx
            .query_one(
                "SELECT jsonb_build_object('enabled',enabled,'version',version)
             FROM v2.ultrasound_settings WHERE id=1",
                &[],
            )
            .await?
            .get(0))
    }

    pub(super) async fn set_ultrasound_settings(&self, input: Change) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        let row = self
            .tx
            .query_one(
                "SELECT enabled,version FROM v2.ultrasound_settings WHERE id=1 FOR UPDATE",
                &[],
            )
            .await?;
        let old: bool = row.get(0);
        if input.expected_version != row.get::<_, i64>(1) {
            return Err(Error::Stale);
        }
        if old != input.enabled {
            let version: i64 = self.tx.query_one(
                "UPDATE v2.ultrasound_settings SET enabled=$1, version=version+1 WHERE id=1 RETURNING version",
                &[&input.enabled],
            ).await?.get(0);
            self.tx.execute(
                "INSERT INTO v2.audit_log(actor_id,action,ultrasound_event) VALUES($1,'imaging.settings',$2)",
                &[&self.user.id, &json!({"before":old,"enabled":input.enabled,"version":version})],
            ).await?;
        }
        self.ultrasound_settings().await
    }

    // The order lock is already held. The immutable case pins the classification,
    // even if the same service was subsequently re-imported under a different type.
    pub(super) async fn authorize_self_approval(&self, order_id: i64) -> Result<i64> {
        self.require(Permission::ImagingApprove)?;
        // Serialize with a manager turning the switch off. A waiting approver
        // observes the updated row under READ COMMITTED, not a stale UI value.
        let row = self
            .tx
            .query_opt(
                "SELECT cfg.enabled,cfg.version FROM v2.ultrasound_settings cfg
             JOIN v2.imaging_cases c ON c.order_id=$1
             JOIN v2.imaging_services s USING(import_id,service_code)
             WHERE cfg.id=1 AND s.modality='ultrasound' FOR SHARE OF cfg",
                &[&order_id],
            )
            .await?;
        row.filter(|r| r.get::<_, bool>(0))
            .map(|r| r.get(1))
            .ok_or(error("IMAGING_SELF_APPROVAL"))
    }
}
