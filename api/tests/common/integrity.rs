//! Independent check of the synthetic test database's empty-legacy seal.
//! Keep the exact database identity and nonce, change only the signing key.
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use tokio_postgres::Client;

pub async fn wrong_tag(db: &Client) -> Vec<u8> {
    let row = db.query_one(
        "SELECT database_name,database_oid,schema_oid,nonce,tag,system_identifier
         FROM v2.legacy_binding
         WHERE database_name='v2_api_test' AND current_database()=database_name
           AND NOT EXISTS (SELECT FROM v2.controlled_identity_events WHERE reason='legacy_binding')",
        &[],
    ).await.unwrap();
    let name: &str = row.get(0);
    let oid: i64 = row.get(1);
    let schema: i64 = row.get(2);
    let nonce: &[u8] = row.get(3);
    let system_identifier: i64 = row.get(5);
    let proof = |bytes: &[u8]| {
        let mut mac = Hmac::<Sha256>::new_from_slice(bytes).unwrap();
        mac.update(b"minhduc-v2/kn2/legacy-binding/v2\0");
        mac.update(nonce);
        mac.update(&system_identifier.to_be_bytes());
        mac.update(&oid.to_be_bytes());
        mac.update(&schema.to_be_bytes());
        mac.update(&(name.len() as u64).to_be_bytes());
        mac.update(name.as_bytes());
        mac
    };
    let mut key = hex::decode(std::env::var("V2_INTEGRITY_KEY").unwrap()).unwrap();
    proof(&key).verify_slice(row.get(4)).unwrap();
    key[0] ^= 1;
    proof(&key).finalize().into_bytes().to_vec()
}
