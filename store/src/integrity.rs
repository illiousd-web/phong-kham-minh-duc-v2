//! KN2. The secret never goes to PostgreSQL. Only migration 030 can create
//! an anchor; only an authenticated K10 replay can rebind it to a new schema.
pub mod deployment;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::sync::OnceLock;
use tokio_postgres::Transaction;
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "Kiểm tra toàn vẹn KN2 thất bại. Kiểm tra khóa và bản sao K10.";
const KEY_ERROR: &str = "Cần V2_INTEGRITY_KEY gồm 64 ký tự hex.";

#[derive(Clone)]
pub struct Key(Zeroizing<[u8; 32]>);
static RUNTIME: OnceLock<Key> = OnceLock::new();

impl Key {
    pub fn parse(encoded: &str) -> Result<Self> {
        let mut bytes = Zeroizing::new([0; 32]);
        hex::decode_to_slice(encoded, bytes.as_mut()).map_err(|_| KEY_ERROR)?;
        Ok(Self(bytes))
    }
}

/// SCM reads a dedicated protected file, not the CLI's environment.
pub fn configure_runtime(key: Key) -> Result<()> {
    RUNTIME.set(key).map_err(|_| KEY_ERROR)
}

fn key() -> Result<Key> {
    if let Some(key) = RUNTIME.get() {
        return Ok(key.clone());
    }
    let value = Zeroizing::new(std::env::var("V2_INTEGRITY_KEY").map_err(|_| KEY_ERROR)?);
    Key::parse(&value)
}

#[derive(PartialEq)]
struct Database {
    name: String,
    oid: i64,
    schema: i64,
    system_identifier: i64,
}

impl Database {
    async fn current(tx: &Transaction<'_>) -> Result<Self> {
        // OIDs are only unique within one cluster. Fetch its identity from
        // PostgreSQL itself, never from the archive, a GUC or a fallback.
        // Missing EXECUTE permission must also fail verification.
        let row = tx
            .query_one(
                "SELECT datname::text, oid::bigint, 'v2'::regnamespace::oid::bigint,
                        (SELECT system_identifier FROM pg_catalog.pg_control_system())
                 FROM pg_catalog.pg_database WHERE datname=current_database()",
                &[],
            )
            .await
            .map_err(|_| INVALID)?;
        Ok(Self {
            name: row.try_get(0).map_err(|_| INVALID)?,
            oid: row.try_get(1).map_err(|_| INVALID)?,
            schema: row.try_get(2).map_err(|_| INVALID)?,
            system_identifier: row.try_get(3).map_err(|_| INVALID)?,
        })
    }

    // Include the ordered set of *original* K24 binding events, even when
    // empty. Later reconfirmations do not remove those events. Encode times
    // as wire bytes, independent of TimeZone and DateStyle on the connection.
    async fn proof(&self, tx: &Transaction<'_>, key: &Key, nonce: &[u8]) -> Result<Hmac<Sha256>> {
        let mut mac = Hmac::new_from_slice(key.0.as_ref()).map_err(|_| INVALID)?;
        mac.update(b"minhduc-v2/kn2/legacy-binding/v2\0");
        mac.update(nonce);
        mac.update(&self.system_identifier.to_be_bytes());
        mac.update(&self.oid.to_be_bytes());
        mac.update(&self.schema.to_be_bytes());
        mac.update(&(self.name.len() as u64).to_be_bytes());
        mac.update(self.name.as_bytes());
        let portal = tx
            .bind(
                "SELECT jsonb_build_array(e.drug_code,e.policy_version,e.observed_revision,
                    e.observed_identity,encode(timestamptz_send(e.occurred_at),'hex'),
                    p.group_code,p.max_quantity,p.actor_id,p.reason,p.catalog_revision,
                    p.identity_snapshot,p.reconfirmed,encode(timestamptz_send(p.created_at),'hex'))::text
                 FROM v2.controlled_identity_events e
                 LEFT JOIN v2.controlled_policies p
                     ON (e.drug_code,e.policy_version)=(p.drug_code,p.version)
                 WHERE e.reason='legacy_binding'
                 ORDER BY e.drug_code COLLATE \"C\",e.policy_version",
                &[],
            )
            .await
            .map_err(|_| INVALID)?;
        loop {
            let rows = tx.query_portal(&portal, 128).await.map_err(|_| INVALID)?;
            for row in &rows {
                let record: &str = row.try_get(0).map_err(|_| INVALID)?;
                mac.update(&(record.len() as u64).to_be_bytes());
                mac.update(record.as_bytes());
            }
            if rows.len() < 128 {
                return Ok(mac);
            }
        }
    }
}

async fn authenticate(tx: &Transaction<'_>, key: &Key) -> Result<Database> {
    let row = tx
        .query_one(
            "SELECT database_name,database_oid,schema_oid,nonce,tag,singleton,system_identifier
             FROM v2.legacy_binding",
            &[],
        )
        .await
        .map_err(|_| INVALID)?;
    let db = Database {
        name: row.try_get(0).map_err(|_| INVALID)?,
        oid: row.try_get(1).map_err(|_| INVALID)?,
        schema: row.try_get(2).map_err(|_| INVALID)?,
        system_identifier: row.try_get(6).map_err(|_| INVALID)?,
    };
    let nonce: &[u8] = row.try_get(3).map_err(|_| INVALID)?;
    let tag: &[u8] = row.try_get(4).map_err(|_| INVALID)?;
    if nonce.len() != 32 || !row.try_get::<_, bool>(5).map_err(|_| INVALID)? {
        return Err(INVALID);
    }
    db.proof(tx, key, nonce)
        .await?
        .verify_slice(tag)
        .map_err(|_| INVALID)?;
    Ok(db)
}

async fn bind(tx: &Transaction<'_>, key: &Key, statement: &str) -> Result<()> {
    let db = Database::current(tx).await?;
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(|_| INVALID)?;
    let tag = db.proof(tx, key, &nonce).await?.finalize().into_bytes();
    let changed = tx
        .execute(
            statement,
            &[
                &db.name,
                &db.oid,
                &db.schema,
                &&nonce[..],
                &&tag[..],
                &db.system_identifier,
            ],
        )
        .await
        .map_err(|_| INVALID)?;
    if changed != 1 {
        return Err(INVALID);
    }
    Ok(())
}

pub(crate) async fn initialize_integrity(tx: &Transaction<'_>) -> Result<()> {
    bind(
        tx,
        &key()?,
        "INSERT INTO v2.legacy_binding(singleton,database_name,database_oid,schema_oid,nonce,tag,system_identifier)
         VALUES(true,$1,$2,$3,$4,$5,$6)",
    )
    .await
}

pub(crate) async fn rebind_restored(tx: &Transaction<'_>) -> Result<()> {
    let key = key()?;
    // K10 has authenticated the archive and reloaded its original anchor.
    // Verify the source proof against the replayed events BEFORE rebinding.
    authenticate(tx, &key).await?;
    bind(tx, &key,
        "UPDATE v2.legacy_binding SET database_name=$1,database_oid=$2,schema_oid=$3,nonce=$4,tag=$5,
                                      system_identifier=$6 WHERE singleton").await
}

pub async fn verify_integrity(tx: &Transaction<'_>) -> Result<()> {
    verify_with_key(tx, &key()?).await
}

pub async fn verify_with_key(tx: &Transaction<'_>, key: &Key) -> Result<()> {
    tx.batch_execute("SET LOCAL search_path = pg_catalog; SET LOCAL quote_all_identifiers = off")
        .await
        .map_err(|_| INVALID)?;
    // This entry point is also called inside a business transaction, not
    // only from startup: a still-valid MAC cannot excuse missing DDL guards.
    let binding_layout: bool = tx
        .query_one(include_str!("schema/kn2.sql"), &[])
        .await
        .map_err(|_| INVALID)?
        .try_get(0)
        .map_err(|_| INVALID)?;
    if !binding_layout
        || authenticate(tx, key).await? != Database::current(tx).await?
        || !crate::schema::checked_k24(tx).await.map_err(|_| INVALID)?
    {
        return Err(INVALID);
    }
    // Check every link, not just the final per-lot balance. Validate the
    // SQL guards first; check_controlled_stock invokes K24 identity routines.
    let corrupt: bool = tx
        .query_one(include_str!("integrity.sql"), &[])
        .await
        .map_err(|_| INVALID)?
        .try_get(0)
        .map_err(|_| INVALID)?;
    if corrupt {
        return Err(INVALID);
    }
    crate::backup::check_controlled_stock(tx)
        .await
        .map_err(|_| INVALID)
}
