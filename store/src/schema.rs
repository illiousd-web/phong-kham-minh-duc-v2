//! Server startup and readiness. The version log is necessary but not
//! sufficient. The checked session owns a shared migration lease, which
//! stays alive for as long as the caller retains the Client.
use super::{LATEST, MIGRATION_LOCK, MigrationError, connect, version};
use std::{fmt, time::Duration};
use tokio_postgres::{Client, IsolationLevel, Transaction, error::SqlState};

mod k24;

pub(crate) async fn checked_k24(tx: &Transaction<'_>) -> Result<bool, tokio_postgres::Error> {
    k24::compatible(tx).await
}

#[derive(Debug)]
pub enum StartupError {
    Connection(&'static str),
    Timeout,
    Inspection,
    Busy,
    Older(i32),
    Newer(i32),
    InvalidHistory,
    K24Layout,
    K26Layout,
    K27Layout,
    Kn2Layout,
    Integrity,
    RuntimeRole,
}

impl fmt::Display for StartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connection(s) => f.write_str(s),
            Self::Timeout => write!(f, "Hết thời gian kiểm tra CSDL trước khi chạy (yêu cầu migration {LATEST:03}). Kiểm tra PostgreSQL và bảo trì schema."),
            Self::Inspection => write!(f, "Không đọc hoặc khóa được cấu trúc CSDL (yêu cầu migration {LATEST:03}). Kiểm tra PostgreSQL và quyền trên schema v2."),
            Self::Busy => write!(f, "CSDL đang chạy migrate hoặc bảo trì schema (yêu cầu migration {LATEST:03}). Chờ hoàn tất rồi khởi động lại."),
            Self::Older(n) => write!(f, "CSDL đang ở phiên bản {n}, yêu cầu phiên bản {LATEST} (migration {LATEST:03}). Sao lưu và dừng dịch vụ rồi chạy api migrate hoặc cargo run --locked -p api -- migrate từ gốc repo."),
            Self::Newer(n) => write!(f, "CSDL mới hơn phiên bản ứng dụng (đã có {n}, bản này yêu cầu migration {LATEST:03}). Hãy dùng bản ứng dụng tương thích."),
            Self::InvalidHistory => write!(f, "Lịch sử migration không hợp lệ (yêu cầu migration {LATEST:03}). Sao lưu, kiểm tra và sửa theo quy trình; không tự thay sổ phiên bản."),
            Self::Kn2Layout => f.write_str("CSDL ghi migration 030 nhưng cấu trúc KN2 thiếu hoặc không khớp. Dừng dịch vụ và kiểm tra bản sao K10; không sửa sổ migration."),
            Self::Integrity => f.write_str("Không xác minh được toàn vẹn KN2 hoặc legacy_binding. Khóa ghi; kiểm tra cấu hình khóa và dùng K10 để khôi phục."),
            Self::RuntimeRole => f.write_str("Vai PostgreSQL chạy ứng dụng không đạt phân quyền KN2. Dùng vai app riêng; không dùng vai owner hoặc quản trị."),
            Self::K27Layout => f.write_str("CSDL ghi migration 029 nhưng cấu trúc K27 thiếu hoặc không khớp. Dừng dịch vụ, sao lưu và đối chiếu cấu trúc với migration 029; không sửa sổ phiên bản để bỏ qua migrate."),
            Self::K26Layout => f.write_str("CSDL ghi migration 028 nhưng cấu trúc K26 thiếu hoặc không khớp. Dừng dịch vụ, sao lưu và đối chiếu cấu trúc với migration 028; không sửa sổ phiên bản để bỏ qua migrate."),
            Self::K24Layout => f.write_str("CSDL ghi migration 027 nhưng cấu trúc K24 thiếu hoặc không khớp. Dừng dịch vụ và sao lưu; chạy migrate thủ công nếu là bản nháp 027, nếu không hãy đối chiếu cấu trúc hoặc khôi phục bản sao hợp lệ trước khi chạy lại."),
        }
    }
}

impl std::error::Error for StartupError {}

fn history(e: MigrationError) -> StartupError {
    match e {
        MigrationError::Newer(n) => StartupError::Newer(n),
        MigrationError::InvalidHistory => StartupError::InvalidHistory,
        MigrationError::Privileges => StartupError::RuntimeRole,
        MigrationError::Integrity => StartupError::Integrity,
        MigrationError::Database | MigrationError::TransferCodes(_) => StartupError::Inspection,
    }
}

fn lock_error(e: tokio_postgres::Error) -> StartupError {
    match e.code() {
        Some(&SqlState::LOCK_NOT_AVAILABLE) => StartupError::Busy,
        Some(&SqlState::UNDEFINED_TABLE | &SqlState::INVALID_SCHEMA_NAME) => {
            StartupError::K24Layout
        }
        _ => StartupError::Inspection,
    }
}

fn expected(n: i32) -> Result<(), StartupError> {
    if n == LATEST {
        Ok(())
    } else {
        Err(StartupError::Older(n))
    }
}

pub(crate) async fn inspect_catalog(tx: &Transaction<'_>) -> Result<(), StartupError> {
    // Stable rendering of defaults and constraints across service search paths.
    tx.batch_execute("SET LOCAL search_path = pg_catalog; SET LOCAL quote_all_identifiers = off")
        .await
        .map_err(|_| StartupError::Inspection)?;
    expected(version(tx).await.map_err(history)?)?;
    if !k24::compatible(tx)
        .await
        .map_err(|_| StartupError::Inspection)?
    {
        return Err(StartupError::K24Layout);
    }
    for (check, mismatch) in [
        (include_str!("schema/k26.sql"), StartupError::K26Layout),
        (include_str!("schema/k27.sql"), StartupError::K27Layout),
        (include_str!("schema/kn2.sql"), StartupError::Kn2Layout),
    ] {
        let compatible: bool = tx
            .query_one(check, &[])
            .await
            .map_err(|_| StartupError::Inspection)?
            .try_get(0)
            .map_err(|_| StartupError::Inspection)?;
        if !compatible {
            return Err(mismatch);
        }
    }
    crate::integrity::verify_integrity(tx)
        .await
        .map_err(|_| StartupError::Integrity)?;
    Ok(())
}

async fn startup_lease(c: &mut Client) -> Result<(), StartupError> {
    // Keep the session, not an open transaction. PostgreSQL releases the
    // lease if the session drops; the server's existing heartbeat then stops
    // the listener. Migration holds the exclusive transaction lock on this key.
    let shared: bool = c
        .query_one(
            "SELECT pg_catalog.pg_try_advisory_lock_shared($1,$2)",
            &[&MIGRATION_LOCK.0, &MIGRATION_LOCK.1],
        )
        .await
        .map_err(|_| StartupError::Inspection)?
        .try_get(0)
        .map_err(|_| StartupError::Inspection)?;
    if !shared {
        return Err(StartupError::Busy);
    }

    // Report a genuinely old version before trying to lock K24 relations.
    expected(version(c).await.map_err(history)?)?;
    let tx = c
        .build_transaction()
        .isolation_level(IsolationLevel::RepeatableRead)
        .start()
        .await
        .map_err(|_| StartupError::Inspection)?;
    // Guard DDL on the inspected relations during inspection, including trigger
    // enablement, without conflicting with normal row writes. Fail rather
    // than queue behind manual DDL. Health probes do not take these locks.
    tx.batch_execute(
        "LOCK TABLE v2.schema_migrations,v2.drugs,v2.drug_ingredients,
            v2.stock_units,v2.stock_lots,v2.stock_documents,v2.stock_approvals,v2.stock_entries,
            v2.users,v2.request_receipts,v2.controlled_policies,v2.controlled_ledger,v2.controlled_identity_events
         IN ACCESS SHARE MODE NOWAIT",
    )
    .await
    .map_err(lock_error)?;
    tx.batch_execute("LOCK TABLE v2.document_prints IN ACCESS SHARE MODE NOWAIT")
        .await
        .map_err(|err| match err.code() {
            Some(&SqlState::UNDEFINED_TABLE) => StartupError::K26Layout,
            _ => lock_error(err),
        })?;
    tx.batch_execute(
        "LOCK TABLE v2.ksk_contracts,v2.ksk_postings,v2.ksk_events,v2.ksk_contract_settlements
         IN ACCESS SHARE MODE NOWAIT",
    )
    .await
    .map_err(|err| match err.code() {
        Some(&SqlState::UNDEFINED_TABLE) => StartupError::K27Layout,
        _ => lock_error(err),
    })?;
    inspect_catalog(&tx).await?;
    tx.commit().await.map_err(|_| StartupError::Inspection)?;
    Ok(())
}

/// Gate for every serving entrypoint. Retain the returned client until the
/// listener and business tasks have shut down. This does not run migrations.
pub async fn open_ready_database(url: &str) -> Result<Client, StartupError> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut c = connect(url).await.map_err(StartupError::Connection)?;
        startup_lease(&mut c).await?;
        Ok(c)
    })
    .await
    .map_err(|_| StartupError::Timeout)?
}

/// Production listeners must use the non-owner application role.
pub async fn open_runtime_database(url: &str) -> Result<Client, StartupError> {
    let c = open_ready_database(url).await?;
    tokio::time::timeout(Duration::from_secs(3), crate::roles::runtime(&c))
        .await
        .map_err(|_| StartupError::Timeout)?
        .map_err(|_| StartupError::RuntimeRole)?;
    Ok(c)
}

/// Point-in-time readiness probe without retaining a server lease or taking
/// startup's stronger table locks. The write-side migration gate excludes a
/// migration during the probe; the structural checks share a repeatable snapshot.
pub async fn check_readiness(url: &str) -> Result<i32, StartupError> {
    probe(url, false, None).await.map(|_| LATEST)
}

pub async fn check_runtime_readiness(url: &str) -> Result<i32, StartupError> {
    probe(url, true, None).await.map(|_| LATEST)
}

pub(crate) async fn runtime_proof(url: &str, nonce: &[u8]) -> Result<[u8; 32], StartupError> {
    probe(url, true, Some(nonce))
        .await?
        .ok_or(StartupError::Integrity)
}

async fn probe(
    url: &str,
    runtime: bool,
    nonce: Option<&[u8]>,
) -> Result<Option<[u8; 32]>, StartupError> {
    tokio::time::timeout(Duration::from_secs(3), async {
        let mut c = connect(url).await.map_err(StartupError::Connection)?;
        let tx = c
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await
            .map_err(|_| StartupError::Inspection)?;
        let checked = async {
            let shared: bool = tx
                .query_one(
                    "SELECT pg_catalog.pg_try_advisory_xact_lock_shared($1,$2)",
                    &[&MIGRATION_LOCK.0, &MIGRATION_LOCK.1],
                )
                .await
                .map_err(|_| StartupError::Inspection)?
                .try_get(0)
                .map_err(|_| StartupError::Inspection)?;
            if !shared {
                return Err(StartupError::Busy);
            }
            inspect_catalog(&tx).await?;
            if runtime {
                crate::roles::runtime(&tx)
                    .await
                    .map_err(|_| StartupError::RuntimeRole)?;
            }
            match nonce {
                Some(nonce) => crate::integrity::deployment::proof(&tx, url, nonce)
                    .await
                    .map(Some),
                None => Ok(None),
            }
        }
        .await;
        // Release the transaction-scoped lease before responding, including
        // 503 responses. Do not rely on asynchronous connection teardown.
        let rolled_back = tx.rollback().await.map_err(|_| StartupError::Inspection);
        let proof = checked?;
        rolled_back?;
        Ok(proof)
    })
    .await
    .map_err(|_| StartupError::Timeout)?
}
