//! Versioned administrative profiles; never changes authorization or rendering.
use crate::auth::{Error, Permission, Result, Session};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub user_id: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    user_id: i64,
    expected_version: i64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    print_name: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    professional_title: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    license_number: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    scope: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    issued_on: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    issued_at: Option<Option<String>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClinicPatch {
    expected_version: i64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    name: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    address: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    phone: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    license_number: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    medical_lead: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    logo_path: Option<Option<String>>,
    reason: String,
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn next_field(
    value: &Option<Option<String>>,
    old: &Value,
    name: &'static str,
    limit: usize,
) -> Result<Option<String>> {
    match value {
        Some(value) => field(value.as_deref(), name, limit),
        None => Ok(old[name].as_str().map(str::to_owned)),
    }
}

pub(crate) fn field(
    value: Option<&str>,
    name: &'static str,
    limit: usize,
) -> Result<Option<String>> {
    let Some(value) = value else { return Ok(None) };
    if value.chars().any(char::is_control) {
        return Err(Error::AdministrativeField(name));
    }
    let value = domain::clinic::clean(value);
    if value.is_empty() {
        return Ok(None);
    }
    if !domain::billing::receipt_text(&value, limit) {
        return Err(Error::AdministrativeField(name));
    }
    Ok(Some(value))
}

impl Session<'_> {
    pub(crate) async fn versioned_profile_receipt<P: Serialize>(
        &self,
        op: &str,
        key: &str,
        payload: &P,
        apply: impl Future<Output = Result<Value>>,
    ) -> Result<Value> {
        if !(32..=64).contains(&key.len()) || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::KeyRequired);
        }
        let key_hash = Sha256::digest(key.as_bytes());
        let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).map_err(|_| Error::Invalid)?;
        mac.update(&serde_json::to_vec(payload).map_err(|_| Error::Invalid)?);
        // Session::begin holds the actor row until commit. Store only the
        // non-sensitive version acknowledgement, not either profile snapshot.
        if let Some(row) = self
            .tx
            .query_opt(
                "SELECT payload_mac,receipt FROM v2.request_receipts
             WHERE actor_id=$1 AND operation=$2 AND key_hash=$3",
                &[&self.user.id, &op, &&key_hash[..]],
            )
            .await?
        {
            mac.verify_slice(row.get(0))
                .map_err(|_| Error::KeyConflict)?;
            return Ok(row.get(1));
        }
        let receipt = apply.await?;
        let mac = mac.finalize().into_bytes();
        self.tx
            .execute(
                "INSERT INTO v2.request_receipts(actor_id,operation,key_hash,payload_mac,receipt)
             VALUES($1,$2,$3,$4,$5)",
                &[&self.user.id, &op, &&key_hash[..], &&mac[..], &receipt],
            )
            .await?;
        Ok(receipt)
    }

    pub async fn practitioners(&self) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        Ok(self
            .tx
            .query_one(
                "SELECT jsonb_build_object('items',coalesce(jsonb_agg(jsonb_build_object(
                'user_id',u.id,'display_name',u.display_name,'active',NOT u.locked)
                ORDER BY u.display_name,u.id),'[]'))
             FROM v2.users u JOIN v2.user_roles ur ON ur.user_id=u.id WHERE ur.role_code='doctor'",
                &[],
            )
            .await?
            .get(0))
    }

    pub async fn practitioner(&self, f: Filter) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        let id = f.user_id;
        let row = self.tx.query_opt(
            "SELECT jsonb_build_object('user_id',u.id,'version',coalesce(p.version,0),'print_name',p.print_name,
               'professional_title',p.professional_title,'license_number',p.license_number,
               'scope',p.scope,'issued_on',p.issued_on,'issued_at',p.issued_at)
             FROM v2.users u JOIN v2.user_roles ur ON ur.user_id=u.id AND ur.role_code='doctor'
             LEFT JOIN LATERAL (SELECT * FROM v2.practitioner_profiles p WHERE p.user_id=u.id
                 ORDER BY version DESC LIMIT 1) p ON true WHERE u.id=$1",
            &[&id],
        ).await?.ok_or(Error::NotFound)?;
        Ok(row.get(0))
    }

    pub async fn save_practitioner(&self, key: &str, p: Patch) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        self.versioned_profile_receipt("practitioner.update", key, &p, self.apply_practitioner(&p))
            .await
    }

    async fn apply_practitioner(&self, p: &Patch) -> Result<Value> {
        // Serialize per target profile, without taking a second user row lock
        // (the active manager actor row is already locked by Session::begin).
        self.tx
            .query_one(
                "SELECT pg_advisory_xact_lock(20261219,hashtext($1::bigint::text))",
                &[&p.user_id],
            )
            .await?;
        // Authoritative role row must remain valid until commit.
        if self
            .tx
            .query_opt(
                "SELECT 1 FROM v2.user_roles WHERE user_id=$1 AND role_code='doctor' FOR KEY SHARE",
                &[&p.user_id],
            )
            .await?
            .is_none()
        {
            return Err(Error::NotFound);
        }
        let old = self.practitioner(Filter { user_id: p.user_id }).await?;
        let version = next_version(&old, p.expected_version)?;
        let print_name = next_field(&p.print_name, &old, "print_name", 180)?;
        let title = next_field(&p.professional_title, &old, "professional_title", 100)?;
        let license = next_field(&p.license_number, &old, "license_number", 100)?;
        let scope = next_field(&p.scope, &old, "scope", 500)?;
        let issued_at = next_field(&p.issued_at, &old, "issued_at", 180)?;
        let issued_on = next_field(&p.issued_on, &old, "issued_on", 10)?;
        if issued_on
            .as_deref()
            .is_some_and(|d| domain::clinic::date(d).is_none())
        {
            return Err(Error::AdministrativeField("issued_on"));
        }
        self.tx.execute(
            "INSERT INTO v2.practitioner_profiles
             (user_id,version,print_name,professional_title,license_number,scope,issued_on,issued_at,actor_id)
             VALUES($1,$2,$3,$4,$5,$6,$7::text::date,$8,$9)",
            &[&p.user_id,&version,&print_name,&title,&license,&scope,&issued_on,&issued_at,&self.user.id],
        ).await?;
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,target_id)
             VALUES($1,'practitioner.update',$2)",
                &[&self.user.id, &p.user_id],
            )
            .await?;
        Ok(json!({"version":version}))
    }

    pub async fn clinic_profile(&self) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        Ok(self.tx.query_opt(
            "SELECT to_jsonb(p)-ARRAY['actor_id','recorded_at','reason'] FROM v2.clinic_profile p
             ORDER BY version DESC LIMIT 1", &[],
        ).await?.map(|r|r.get(0)).unwrap_or_else(||json!({
            "version":0,"name":null,"address":null,"phone":null,"license_number":null,
            "medical_lead":null,"logo_path":null
        })))
    }

    pub async fn save_clinic_profile(&self, key: &str, p: ClinicPatch) -> Result<Value> {
        self.require(Permission::ProfileManage)?;
        self.versioned_profile_receipt("clinic_profile.update", key, &p, self.apply_clinic(&p))
            .await
    }

    async fn apply_clinic(&self, p: &ClinicPatch) -> Result<Value> {
        self.tx
            .query_one("SELECT pg_advisory_xact_lock(20261219,0)", &[])
            .await?;
        let old = self.clinic_profile().await?;
        let version = next_version(&old, p.expected_version)?;
        let name =
            next_field(&p.name, &old, "name", 300)?.ok_or(Error::AdministrativeField("name"))?;
        let address = next_field(&p.address, &old, "address", 300)?;
        let phone = next_field(&p.phone, &old, "phone", 40)?;
        let license = next_field(&p.license_number, &old, "license_number", 100)?;
        let medical_lead = next_field(&p.medical_lead, &old, "medical_lead", 180)?;
        let logo_path = next_field(&p.logo_path, &old, "logo_path", 300)?;
        if logo_path.as_ref().is_some_and(|s| {
            // Relative path in the server's logos directory. Store metadata
            // only; never open a supplied path or access a network resource.
            s.starts_with('/')
                || s.contains(['\\', ':'])
                || s.split('/').any(|p| p.is_empty() || p == "." || p == "..")
        }) {
            return Err(Error::AdministrativeField("logo_path"));
        }
        let reason =
            field(Some(&p.reason), "reason", 500)?.ok_or(Error::AdministrativeField("reason"))?;
        self.tx
            .execute(
                "INSERT INTO v2.clinic_profile
             (version,name,address,phone,license_number,medical_lead,logo_path,reason,actor_id)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)",
                &[
                    &version,
                    &name,
                    &address,
                    &phone,
                    &license,
                    &medical_lead,
                    &logo_path,
                    &reason,
                    &self.user.id,
                ],
            )
            .await?;
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action) VALUES($1,'clinic_profile.update')",
                &[&self.user.id],
            )
            .await?;
        Ok(json!({"version":version}))
    }
}

fn next_version(old: &Value, expected: i64) -> Result<i64> {
    let version = old["version"].as_i64().ok_or(Error::Invalid)?;
    if version != expected {
        return Err(Error::Stale);
    }
    version.checked_add(1).ok_or(Error::Stale)
}
