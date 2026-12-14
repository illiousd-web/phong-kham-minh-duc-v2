//! KE1. The authenticated CLI challenge and response have separate HMAC
//! domains. No DSN, key, raw cluster ID or reusable database fingerprint
//! leaves either process. An ordinary /health request gets no proof.
use super::{Hmac, KeyInit, Mac, Sha256, key};
use crate::StartupError::{self, Integrity};
use std::{sync::Arc, time::Duration};
use tokio_postgres::{Client, GenericClient};

/// The listener's existing KN2 startup lease, not a second pool or a URL
/// reloaded from a potentially edited service.env.
pub type RuntimeLease = Arc<Client>;

fn mac(url: &str, nonce: &[u8], domain: &[u8]) -> Result<Hmac<Sha256>, StartupError> {
    let key = key().map_err(|_| Integrity)?;
    let mut mac = Hmac::new_from_slice(key.0.as_ref()).map_err(|_| Integrity)?;
    mac.update(b"minhduc-v2/ke1/attestation/v1\0");
    mac.update(domain);
    mac.update(nonce);
    mac.update(&(url.len() as u64).to_be_bytes());
    mac.update(url.as_bytes());
    Ok(mac)
}

// The verified binding tag covers system identifier, DB/schema OIDs and
// migration nonce. Include the actual endpoint and session identity too.
// This SELECT runs both on the retained listener lease and inside the same
// repeatable-read, read-only snapshot that passes all KN2 checks.
pub(crate) async fn proof(
    c: &impl GenericClient,
    url: &str,
    nonce: &[u8],
) -> Result<[u8; 32], StartupError> {
    let row = c
        .query_one(
            "SELECT b.tag, pg_catalog.jsonb_build_array(pg_catalog.inet_server_addr(),
             pg_catalog.inet_server_port(),current_user,session_user)::text
         FROM v2.legacy_binding b, pg_catalog.pg_database d
         WHERE b.singleton AND b.database_name=pg_catalog.current_database()
           AND d.datname=b.database_name AND d.oid::bigint=b.database_oid
           AND 'v2'::pg_catalog.regnamespace::oid::bigint=b.schema_oid
           AND (SELECT system_identifier FROM pg_catalog.pg_control_system())=b.system_identifier",
            &[],
        )
        .await
        .map_err(|_| Integrity)?;
    let tag: &[u8] = row.try_get(0).map_err(|_| Integrity)?;
    let endpoint: &str = row.try_get(1).map_err(|_| Integrity)?;
    let mut mac = mac(url, nonce, b"response\0")?;
    mac.update(tag);
    mac.update(endpoint.as_bytes());
    Ok(mac.finalize().into_bytes().into())
}

/// Only the trusted local checker gets the expected response. Each probe
/// chooses a new nonce; a cached health response cannot satisfy the next run.
pub async fn challenge(url: &str) -> Result<(String, String), StartupError> {
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(|_| Integrity)?;
    let expected = crate::schema::runtime_proof(url, &nonce).await?;
    let mut request = hex::encode(nonce);
    request.push_str(&hex::encode(
        mac(url, &nonce, b"request\0")?.finalize().into_bytes(),
    ));
    Ok((request, hex::encode(expected)))
}

pub async fn answer(url: &str, lease: &Client, challenge: &str) -> Result<String, StartupError> {
    let mut request = [0; 64];
    hex::decode_to_slice(challenge, &mut request).map_err(|_| Integrity)?;
    let (nonce, signature) = request.split_at(32);
    // Authenticate with the running service's settings before querying any DB.
    mac(url, nonce, b"request\0")?
        .verify_slice(signature)
        .map_err(|_| Integrity)?;
    let active = tokio::time::timeout(Duration::from_secs(3), proof(lease, url, nonce))
        .await
        .map_err(|_| StartupError::Timeout)??;
    let checked = crate::schema::runtime_proof(url, nonce).await?;
    if active != checked {
        return Err(Integrity);
    }
    Ok(hex::encode(active))
}
