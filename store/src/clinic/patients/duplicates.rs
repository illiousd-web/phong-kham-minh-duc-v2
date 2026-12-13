use super::*;
use std::sync::OnceLock;

// An unforgeable acknowledgement of the exact warning, with no persistent
// storage for rejected requests. Restarting the service invalidates pending reviews.
fn signer() -> Result<Hmac<Sha256>> {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if KEY.get().is_none() {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
        let _ = KEY.set(bytes);
    }
    Hmac::new_from_slice(KEY.get().ok_or(Error::Unavailable)?).map_err(|_| Error::Unavailable)
}

pub(super) enum Target<'a> {
    Create(&'a [u8]),
    Edit {
        id: i64,
        version: i64,
        old_name: &'a str,
    },
}

impl Session<'_> {
    pub(super) async fn review(
        &self,
        f: &Fields,
        target: Target<'_>,
        confirmation: Option<&str>,
    ) -> Result<Vec<i64>> {
        let (id, previous, scope) = match target {
            Target::Create(hash) => (None, f.search.as_str(), json!(["create", hash])),
            Target::Edit {
                id,
                version,
                old_name,
            } => (Some(id), old_name, json!(["edit", id, version])),
        };
        // A name lock covers BOTH alternative identifiers, even if one is absent.
        // Lock old and new names in hash order before changing membership of either set.
        let locks = self.tx.query(
            "SELECT DISTINCT hashtext(n) AS k FROM unnest(ARRAY[$1::text,$2::text]) n ORDER BY k",
            &[&previous,&f.search]).await?;
        for lock in locks {
            self.tx
                .query_one(
                    "SELECT pg_advisory_xact_lock(20261213,$1)",
                    &[&lock.get::<_, i32>(0)],
                )
                .await?;
        }
        if let Target::Edit { id, version, .. } = target {
            let current = self
                .tx
                .query_one(
                    "SELECT version FROM v2.patients WHERE id=$1 FOR UPDATE",
                    &[&id],
                )
                .await?;
            if current.get::<_, i64>(0) != version {
                return Err(Error::Stale);
            }
        }
        let rows = self
            .tx
            .query(
                "SELECT id,code,full_name,birth_date,phone,version,
                 (birth_date=$2) IS TRUE AS same_birth,
                 (phone_key=v2.phone_key($3)) IS TRUE AS same_phone
             FROM v2.patients
             WHERE search_name=$1 AND id IS DISTINCT FROM $4
               AND (birth_date=$2 OR phone_key=v2.phone_key($3)) ORDER BY id",
                &[&f.search, &f.birth, &f.phone, &id],
            )
            .await?;
        if rows.is_empty() {
            return if confirmation.is_none() {
                Ok(vec![])
            } else {
                Err(Error::DuplicatePatients {
                    candidates: vec![],
                    confirmation: None,
                })
            };
        }

        let mut mac = signer()?;
        let mut ids = Vec::new();
        let mut candidates = Vec::new();
        let proposed = json!([
            self.user.id,
            scope,
            f.name,
            f.birth.map(|d| d.to_string()),
            f.phone
        ]);
        mac.update(proposed.to_string().as_bytes());
        for row in rows {
            // Include the complete identity in the MAC, even fields masked in HTTP.
            mac.update(summary(&row).to_string().as_bytes());
            ids.push(row.get::<_, i64>("id"));
            let mut reasons = vec![];
            if row.get("same_birth") {
                reasons.push("name_birth_date")
            }
            if row.get("same_phone") {
                reasons.push("name_phone")
            }
            let masked = row
                .get::<_, Option<&str>>("phone")
                .map(|s| format!("***{}", &s[s.len() - 3..]));
            candidates.push(json!({
                "code":row.get::<_,&str>("code"),"full_name":row.get::<_,&str>("full_name"),
                "birth_date":row.get::<_,Option<Date>>("birth_date").map(|d|d.to_string()),
                "phone_masked":masked, "reasons":reasons
            }));
        }
        if let Some(signature) = confirmation.and_then(|s| hex::decode(s).ok())
            && mac.clone().verify_slice(&signature).is_ok()
        {
            return Ok(ids);
        }
        Err(Error::DuplicatePatients {
            candidates,
            confirmation: Some(hex::encode(mac.finalize().into_bytes())),
        })
    }

    pub(super) async fn log_patient(
        &self,
        action: &str,
        id: i64,
        reviewed: Vec<i64>,
    ) -> Result<()> {
        let ids = (!reviewed.is_empty()).then_some(reviewed);
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,patient_id,reviewed_patient_ids)
             VALUES ($1,$2,$3,$4)",
                &[&self.user.id, &action, &id, &ids],
            )
            .await?;
        Ok(())
    }
}
