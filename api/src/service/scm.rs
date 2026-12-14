use super::{Event, Settings, log, parse};
use std::{
    env,
    ffi::OsString,
    fs::OpenOptions,
    io::Read,
    net::TcpListener,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use windows_service::{
    define_windows_service,
    service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle},
    service_dispatcher,
};

const NAME: &str = "MinhDucApi";
static SERVICE_FAILED: AtomicBool = AtomicBool::new(false);
type Result<T> = std::result::Result<T, Event>;

pub fn dispatch() -> std::result::Result<(), &'static str> {
    // Neither panic payloads nor exception text are service log inputs.
    std::panic::set_hook(Box::new(|_| {}));
    service_dispatcher::start(NAME, service_main).map_err(|_| "Cannot start MinhDucApi via SCM")?;
    if SERVICE_FAILED.load(Ordering::Acquire) {
        return Err("MinhDucApi failed; see the SCM service exit code and service log");
    }
    Ok(())
}

define_windows_service!(service_main, entry);

fn entry(_args: Vec<OsString>) {
    let (stop, stopped) = oneshot::channel();
    let mut shutdown = Some(stop);
    let Ok(status) = service_control_handler::register(NAME, move |request| match request {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Stop | ServiceControl::Shutdown => {
            if let Some(sender) = shutdown.take() {
                let _ = sender.send(());
            }
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    }) else {
        SERVICE_FAILED.store(true, Ordering::Release);
        return;
    };
    // The channel and runtime are dropped on panic; no state is reused.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        report(&status, ServiceState::StartPending, None)?;
        let root = verify_access()?;
        let logs = root.join("logs");
        let result = run(&root, &logs, &status, stopped);
        let _ = log(
            &logs,
            result.as_ref().err().copied().unwrap_or(Event::Stopped),
        );
        result
    }))
    .unwrap_or(Err(Event::Control));
    let failure = result.err();
    SERVICE_FAILED.store(failure.is_some(), Ordering::Release);
    let _ = report(&status, ServiceState::Stopped, failure);
}

fn report(status: &ServiceStatusHandle, state: ServiceState, error: Option<Event>) -> Result<()> {
    let pending = matches!(
        state,
        ServiceState::StartPending | ServiceState::StopPending
    );
    status
        .set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Running {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
            } else {
                ServiceControlAccept::empty()
            },
            exit_code: error.map_or(ServiceExitCode::Win32(0), |e| {
                ServiceExitCode::ServiceSpecific(e as u32)
            }),
            checkpoint: u32::from(pending),
            wait_hint: if pending {
                Duration::from_secs(45)
            } else {
                Duration::ZERO
            },
            process_id: None,
        })
        .map_err(|_| Event::Control)
}

// Before reading configuration or writing any log, verify both the virtual
// service identity and the dedicated, non-inherited K12 ACLs. No arbitrary
// script paths, user profiles, configuration or credentials reach PowerShell.
fn verify_access() -> Result<PathBuf> {
    let system = PathBuf::from(env::var_os("SystemRoot").ok_or(Event::IdentityOrAcl)?);
    let data = PathBuf::from(env::var_os("ProgramData").ok_or(Event::IdentityOrAcl)?);
    if !system.is_absolute() || !data.is_absolute() {
        return Err(Event::IdentityOrAcl);
    }
    let powershell = system.join("System32/WindowsPowerShell/v1.0");
    let mut check = Command::new(powershell.join("powershell.exe"))
        .env_clear()
        .env("SystemRoot", &system)
        .env("windir", &system)
        .env("Path", system.join("System32"))
        .env("ProgramData", &data)
        .env("PSModulePath", powershell.join("Modules"))
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("verify-acl.ps1"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Event::IdentityOrAcl)?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match check.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(data.join("MinhDuc").join("Server")),
            Ok(Some(_)) => return Err(Event::IdentityOrAcl),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => {
                let _ = check.kill();
                let _ = check.wait();
                return Err(Event::IdentityOrAcl);
            }
        }
    }
}

// Private construction keeps the service TLS profile inaccessible to K2
// callers and prevents an arbitrary V2_TLS_DIR overriding the verified dir.
pub struct VerifiedConfig {
    path: PathBuf,
    settings: Settings,
}

impl VerifiedConfig {
    pub fn dir(&self) -> &Path {
        &self.path
    }
    pub fn name(&self) -> &str {
        &self.settings.name
    }
}

fn run(
    root: &Path,
    logs: &Path,
    status: &ServiceStatusHandle,
    stopped: oneshot::Receiver<()>,
) -> Result<()> {
    let config = root.join("config");
    let mut raw = String::new();
    OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(config.join("service.env"))
        .map_err(|_| Event::Config)?
        .take(65_537)
        .read_to_string(&mut raw)
        .map_err(|_| Event::Config)?;
    if raw.len() > 65_536 {
        return Err(Event::Config);
    }
    let path = config.join("tls");
    let settings = parse(&raw, &path)?;
    drop(raw);
    let verified = VerifiedConfig { path, settings };
    let tls =
        crate::tls::service(verified.settings.bind.ip(), &verified).map_err(|_| Event::Tls)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|_| Event::Control)?;
    runtime.block_on(serve(verified.settings, tls, logs, status, stopped))
}

async fn serve(
    settings: Settings,
    tls: crate::tls::Tls,
    logs: &Path,
    status: &ServiceStatusHandle,
    stopped: oneshot::Receiver<()>,
) -> Result<()> {
    // Same fail-closed gate as the console; no listener or readiness signal
    // is published while the schema is missing, stale or under migration.
    store::integrity::configure_runtime(settings.integrity_key).map_err(|_| Event::Integrity)?;
    let db = store::open_runtime_database(&settings.url)
        .await
        .map_err(Event::for_schema)?;

    // The service can only reach the verified rustls listener; never loopback HTTP.
    let listener = TcpListener::bind(settings.bind).map_err(|_| Event::Listen)?;
    listener.set_nonblocking(true).map_err(|_| Event::Listen)?;
    let handle = axum_server::Handle::new();
    let db = store::integrity::deployment::RuntimeLease::new(db);
    let router =
        api::https_router(settings.url.clone(), tls.expires).layer(axum::Extension(db.clone()));
    let (router, integrity) = api::IntegrityGate::protect(router, Some(tls.expires));
    let monitor = integrity.monitor(&settings.url, |healthy| {
        let _ = log(
            logs,
            if healthy {
                Event::IntegrityRecovered
            } else {
                Event::Integrity
            },
        );
    });
    let server = axum_server::from_tcp_rustls(listener, tls.config)
        .map_err(|_| Event::Listen)?
        .handle(handle.clone())
        .serve(router.into_make_service());
    tokio::pin!(server);
    log(logs, Event::Running).map_err(|_| Event::Log)?;
    report(status, ServiceState::Running, None)?;
    // Keep the same dedicated PostgreSQL lease during idle periods as the
    // console server. A dropped lease must stop serving during K10 maintenance.
    let heartbeat = async {
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        loop {
            tick.tick().await;
            if !matches!(
                tokio::time::timeout(Duration::from_secs(5), db.query_one("SELECT 1", &[])).await,
                Ok(Ok(_))
            ) {
                return Event::Lease;
            }
        }
    };
    tokio::select! {
        _ = &mut server => Err(Event::Listen),
        failure = heartbeat => Err(failure),
        _ = monitor => Err(Event::Integrity),
        _ = stopped => {
            report(status, ServiceState::StopPending, None)?;
            handle.graceful_shutdown(Some(Duration::from_secs(10)));
            server.await.map_err(|_| Event::Listen)
        }
    }
}
