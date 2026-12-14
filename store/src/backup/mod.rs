//! Logical K10 backup of the migration-managed v2 database. CLI only.
mod archive;
mod data;
pub(crate) use data::check_controlled_stock;

use std::{
    io::BufReader,
    path::{Path, PathBuf},
};
use time::OffsetDateTime;
use tokio_postgres::{Client, Config, IsolationLevel, NoTls, Transaction};

use archive::{Key, Pending, Verified};

const BUSY: &str = "CSDL đích còn kết nối hoặc giao dịch chuẩn bị. Dừng dịch vụ và đóng mọi kết nối khác; khôi phục không ngắt phiên thay bạn.";
const METADATA: &str = "Không kiểm chứng được trạng thái CSDL đích hoặc quyền PostgreSQL.";
const UNSUPPORTED: &str =
    "CSDL chứa đối tượng, extension hoặc quyền ngoài bố cục v2 được hỗ trợ; không đụng dữ liệu.";
const EMPTY: &str = "CSDL đích không trống. Dùng CSDL trống hoặc xác nhận ghi đè đúng tên CSDL.";
const LOCKED: &str = "CSDL đang được bảo trì hoặc đang có lệnh khôi phục khác.";

pub struct Replace<'a> {
    pub db_name: &'a str,
    pub safety_dir: &'a Path,
}

pub struct Restored {
    pub safety_backup: Option<PathBuf>,
}

fn local_config(url: &str) -> Result<Config, String> {
    let c = crate::local::config(url)?;
    // Both target and maintenance must be pinned to one endpoint, otherwise
    // the maintenance connection could fence a different PostgreSQL instance.
    if c.get_hosts().len() > 1 || c.get_hostaddrs().len() > 1 || c.get_ports().len() > 1 {
        return Err(
            "Sao lưu/khôi phục chỉ nhận một socket hoặc một IP/cổng PostgreSQL cục bộ.".into(),
        );
    }
    Ok(c)
}

async fn connect(config: &Config) -> Result<Client, String> {
    let (client, connection) = config
        .connect(NoTls)
        .await
        .map_err(|_| "Không kết nối được PostgreSQL cục bộ để bảo trì.")?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    Ok(client)
}

pub fn init_dir(dir: &Path) -> Result<(), String> {
    Ok(archive::init_dir(dir)?)
}

async fn layout(client: &Client) -> Result<bool, String> {
    // Detect functions/types as well as relations in public. An empty public
    // schema and the built-in plpgsql extension are PostgreSQL defaults.
    let row = client.query_one(
        "SELECT EXISTS(SELECT FROM pg_catalog.pg_namespace WHERE nspname='v2'),
            EXISTS(SELECT FROM pg_catalog.pg_namespace WHERE
              nspname NOT IN ('pg_catalog','information_schema','public','v2')
              AND nspname !~ '^pg_(toast|temp_[0-9]+|toast_temp_[0-9]+)$')
            OR EXISTS(SELECT FROM pg_catalog.pg_extension WHERE extname<>'plpgsql')
            OR EXISTS(SELECT FROM pg_catalog.pg_depend d JOIN pg_catalog.pg_namespace n ON n.oid=d.refobjid
              WHERE n.nspname='public' AND d.refclassid='pg_catalog.pg_namespace'::regclass)
            OR EXISTS(SELECT FROM pg_catalog.pg_publication)
            OR EXISTS(SELECT FROM pg_catalog.pg_largeobject_metadata)
            OR EXISTS(SELECT FROM pg_catalog.pg_event_trigger)
            OR EXISTS(SELECT FROM pg_catalog.pg_default_acl)
            OR EXISTS (SELECT FROM pg_catalog.pg_namespace n
                         WHERE n.nspname='v2' AND n.nspowner<>(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=current_user))
            OR EXISTS(SELECT FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
              WHERE n.nspname='v2' AND (c.relowner<>(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=current_user)
                                      OR c.relrowsecurity OR c.relforcerowsecurity OR c.relkind NOT IN ('r','S','i')))
            OR EXISTS(SELECT FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace
              WHERE n.nspname='v2' AND (p.proacl IS NOT NULL OR p.proowner<>(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=current_user)
                 OR p.oid NOT IN (
                    coalesce(pg_catalog.to_regprocedure('v2.reject_record_change()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.reject_audit_change()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.phone_key(text)')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.patient_profile(v2.patients)')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.clinic_now()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.settlement_gate(date)')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.guard_settlement_write()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.guard_settlement_assignment()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.require_transfer()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.guard_cls_payment()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.guard_ksk_posting()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.controlled_identity(text)')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.controlled_same_identity(jsonb,jsonb)')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.controlled_reconfirmation_required(text)')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.controlled_note_identity_change(text)')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.check_controlled_catalog()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.bind_controlled_policy()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.guard_controlled_policy()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.open_controlled_lots()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.controlled_issue_status(text,bigint)')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.post_controlled_entry()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.guard_controlled_row()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.guard_settlement_match()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.guard_cls_adjustment_decision()')::oid,0),
                    coalesce(pg_catalog.to_regprocedure('v2.require_stock_postings()')::oid,0))))",
        &[],
    ).await.map_err(|_| METADATA)?;
    // The only additional grants K10 knows how to recreate are the exact
    // KN2 application-role grants. Never discard custom permissions.
    let populated = row.get::<_, bool>(0);
    if row.get::<_, bool>(1)
        || (populated
            && !crate::roles::acl_supported(client)
                .await
                .map_err(|_| METADATA)?)
    {
        return Err(UNSUPPORTED.into());
    }
    Ok(populated)
}

async fn snapshot(
    client: &mut Client,
    dir: &Path,
    key: &Key,
    safety: bool,
) -> Result<PathBuf, String> {
    if !layout(client).await? {
        return Err("CSDL nguồn chưa có schema v2.".into());
    }
    let tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()
        .await
        .map_err(|_| "Không mở được ảnh chụp CSDL.")?;
    // Dump only from a single repeatable snapshot; no plaintext file.
    let mut pending = Pending::new(dir, key)?;
    data::dump(&tx, &mut pending).await?;
    tx.commit()
        .await
        .map_err(|_| "Không xác nhận được lần đọc CSDL; chưa công bố bản sao.")?;
    Ok(pending.finish(key, safety)?)
}

pub async fn backup(url: &str, dir: &Path) -> Result<PathBuf, String> {
    let key = Key::from_env()?;
    let config = local_config(url)?;
    let mut client = connect(&config).await?;
    prepare_target(&client).await?;
    snapshot(&mut client, dir, &key, false).await
}

fn verified(path: &Path, key: &Key) -> Result<Verified, String> {
    let mut archive = archive::verify(path, key)?;
    data::validate(&mut BufReader::new(archive.reader()?))?;
    Ok(archive)
}

pub fn verify(path: &Path) -> Result<(), String> {
    let key = Key::from_env()?;
    verified(path, &key)?;
    Ok(())
}

struct Target {
    oid: i64,
    pid: i32,
    started: OffsetDateTime,
}

async fn target(maintenance: &Client, client: &Client, db: &str) -> Result<Target, String> {
    let row = client.query_one(
        "SELECT datid::bigint,pid,backend_start FROM pg_catalog.pg_stat_activity WHERE pid=pg_catalog.pg_backend_pid()",
        &[],
    ).await.map_err(|_| METADATA)?;
    let t = Target {
        oid: row.get(0),
        pid: row.get(1),
        started: row.get(2),
    };
    // Confirm the exact live target connection is visible on this cluster
    // before making changes through the dedicated maintenance connection.
    let match_found = maintenance.query_one(
        "SELECT EXISTS(SELECT FROM pg_catalog.pg_stat_activity a JOIN pg_catalog.pg_database d ON d.oid=a.datid
          WHERE d.datname=$1 AND a.datid=$2::bigint::oid AND pid=$3 AND backend_start=$4 AND datallowconn)",
        &[&db,&t.oid,&t.pid,&t.started],
    ).await.map_err(|_| METADATA)?.get::<_,bool>(0);
    if !match_found {
        return Err(METADATA.into());
    }
    Ok(t)
}

async fn no_other_sessions(maintenance: &Client, db: &str, t: &Target) -> Result<(), String> {
    // Startup holds a pg_database object lock before publishing pg_stat_activity.
    // Check locks first, then fresh activity; don't overlook a login in flight.
    let startup = maintenance.query_one(
        "SELECT EXISTS(SELECT FROM pg_catalog.pg_locks WHERE locktype='object'
          AND classid='pg_catalog.pg_database'::regclass AND objid=$1::bigint::oid AND pid IS DISTINCT FROM $2)",
        &[&t.oid,&t.pid],
    ).await.map_err(|_| METADATA)?.get::<_,bool>(0);
    let busy = maintenance.query_one(
        "SELECT EXISTS(SELECT FROM pg_catalog.pg_stat_activity WHERE datid=$1::bigint::oid AND pid<>$2)
          OR EXISTS(SELECT FROM pg_catalog.pg_prepared_xacts WHERE database=$3)",
        &[&t.oid,&t.pid,&db],
    ).await.map_err(|_| METADATA)?.get::<_,bool>(0);
    if startup || busy {
        return Err(BUSY.into());
    }
    Ok(())
}

async fn prepare_target(client: &Client) -> Result<(), String> {
    client.batch_execute("SET search_path=pg_catalog; SET row_security=off; SET idle_session_timeout=0; SET idle_in_transaction_session_timeout=0")
        .await.map_err(|_| METADATA)?;
    crate::roles::owner(client).await?;
    Ok(())
}

async fn fence_present(maintenance: &Client, name: &str, target: &Target) -> Result<(), String> {
    let off = maintenance
        .query_one(
            "SELECT EXISTS(SELECT FROM pg_catalog.pg_database
          WHERE datname=$1 AND oid=$2::bigint::oid AND NOT datallowconn)",
            &[&name, &target.oid],
        )
        .await
        .map_err(|_| METADATA)?
        .get::<_, bool>(0);
    if off {
        Ok(())
    } else {
        Err("Không còn xác nhận được hàng rào CSDL; hủy khôi phục.".into())
    }
}

async fn verify_fenced(maintenance: &Client, db: &str, t: &Target) -> Result<(), String> {
    fence_present(maintenance, db, t).await?;
    no_other_sessions(maintenance, db, t).await
}

async fn apply_restore(
    tx: &Transaction<'_>,
    archive: &mut Verified,
    replacing: bool,
) -> Result<(), String> {
    if replacing {
        // No other user schemas, objects in public, or extension-owned
        // objects are permitted. Drop only the migration-managed schema.
        data::drop_schema(tx).await?;
    }
    data::load(tx, &mut BufReader::new(archive.reader()?)).await?;
    if crate::version(tx).await.map_err(|e| e.message())? != crate::LATEST {
        return Err("Kiểm chứng sau khôi phục: phiên bản migration không khớp.".into());
    }
    Ok(())
}

struct Fence<'a> {
    maintenance: &'a Client,
    database: &'a str,
    target: &'a Target,
}

async fn under_fence(
    client: &mut Client,
    fence: &Fence<'_>,
    archive: &mut Verified,
    replace: Option<Replace<'_>>,
    key: &Key,
    safety: &mut Option<PathBuf>,
) -> Result<(), String> {
    verify_fenced(fence.maintenance, fence.database, fence.target).await?;
    let populated = layout(client).await?;
    if populated && replace.is_none() {
        return Err(EMPTY.into());
    }
    if populated {
        let dir = replace.expect("validated replacement").safety_dir;
        let saved = snapshot(client, dir, key, true).await.map_err(|e| {
            format!("Hủy ghi đè trước khi sửa dữ liệu: sao lưu tự động thất bại. {e}")
        })?;
        eprintln!("Đã kiểm chứng bản sao trước ghi đè: {}", saved.display());
        *safety = Some(saved);
    }
    verify_fenced(fence.maintenance, fence.database, fence.target).await?;
    // K16 day guards rely on a fresh snapshot after their lock. Keep the
    // database fenced throughout the restore, including deferred checks.
    let tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::ReadCommitted)
        .start()
        .await
        .map_err(|_| "Không mở được giao dịch khôi phục.")?;
    if let Err(e) = apply_restore(&tx, archive, populated).await {
        return match tx.rollback().await {
            Ok(()) => Err(format!(
                "Đã hoàn tác giao dịch; dữ liệu cũ không bị thay. {e}"
            )),
            Err(_) => Err(format!(
                "Không xác nhận được hoàn tác; kiểm tra CSDL trước khi khởi động lại. {e}"
            )),
        };
    }
    if let Err(e) = verify_fenced(fence.maintenance, fence.database, fence.target).await {
        let _ = tx.rollback().await;
        return Err(e);
    }
    tx.commit().await.map_err(|_| {
        "Không xác nhận được COMMIT. Không chạy lại hoặc bật dịch vụ trước khi kiểm tra CSDL."
            .into()
    })
}

pub async fn restore(
    url: &str,
    archive: &Path,
    replace: Option<Replace<'_>>,
) -> Result<Restored, String> {
    let key = Key::from_env()?;
    let mut archive = verified(archive, &key)?;
    let config = local_config(url)?;
    let name = config.get_dbname().ok_or(METADATA)?;
    if replace.as_ref().is_some_and(|r| r.db_name != name) {
        return Err("Từ chối: --replace phải đúng tên CSDL đã cấu hình.".into());
    }
    let mut maint_config = config.clone();
    maint_config.dbname("postgres");
    let maintenance = connect(&maint_config).await?;
    maintenance.batch_execute("SET search_path=pg_catalog; SET idle_session_timeout=0; SET lock_timeout='5s'; SET statement_timeout='20s'").await
        .map_err(|_| METADATA)?;
    let lock = maintenance
        .query_one(
            "SELECT pg_catalog.pg_try_advisory_lock(1296323158,pg_catalog.hashtext($1))",
            &[&name],
        )
        .await
        .map_err(|_| METADATA)?
        .get::<_, bool>(0);
    if !lock {
        return Err(LOCKED.into());
    }
    let mut client = connect(&config).await?;
    prepare_target(&client).await?;
    let t = target(&maintenance, &client, name).await?;
    no_other_sessions(&maintenance, name, &t).await?;
    if layout(&client).await? && replace.is_none() {
        return Err(EMPTY.into());
    }

    // Identifier is restricted by local::config to three fixed literal names.
    // SQL is maintenance-only; never kill or terminate any other backend.
    let pause = format!("ALTER DATABASE \"{name}\" WITH ALLOW_CONNECTIONS false");
    let resume = format!("ALTER DATABASE \"{name}\" WITH ALLOW_CONNECTIONS true");
    maintenance.batch_execute(&pause).await.map_err(|_|
        format!("Không xác nhận được trạng thái chặn kết nối cho {name}; kiểm tra từ CSDL postgres. Chưa ghi dữ liệu."))?;
    let mut safety = None;
    let fence = Fence {
        maintenance: &maintenance,
        database: name,
        target: &t,
    };
    let result = under_fence(
        &mut client,
        &fence,
        &mut archive,
        replace,
        &key,
        &mut safety,
    )
    .await;
    drop(archive);
    // Close target before reopening the fence. The maintenance advisory lock
    // remains held until this function exits.
    drop(client);
    let reopened = fence_present(&maintenance, name, &t).await.is_ok()
        && maintenance.batch_execute(&resume).await.is_ok();
    if let Some(path) = &safety {
        archive::prune_after_safety(path, &key);
    }
    let recovery = safety
        .as_ref()
        .map(|p| format!(" Bản sao trước ghi đè: {}.", p.display()))
        .unwrap_or_default();
    match (result, reopened) {
        (Ok(()), true) => Ok(Restored {
            safety_backup: safety,
        }),
        (Err(e), true) => Err(format!("{e}{recovery}")),
        (result, false) => {
            let state = result
                .err()
                .unwrap_or_else(|| "Khôi phục đã COMMIT.".into());
            Err(format!(
                "{state}{recovery} Chưa mở lại được CSDL {name}. Kiểm tra trạng thái từ postgres, xem docs/SAO_LUU.md trước khi mở dịch vụ."
            ))
        }
    }
}
