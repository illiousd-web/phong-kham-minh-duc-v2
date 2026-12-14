use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(1);

async fn identify(req: Request, next: Next) -> Response {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut response = next.run(req).await;
    response
        .headers_mut()
        .insert("x-request-id", HeaderValue::from(id));
    eprintln!("request_id={id} status={}", response.status().as_u16());
    response
}

enum ApiError {
    NotFound,
    Method,
    Database(bool, serde_json::Value),
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "Không tìm thấy đường dẫn",
            ),
            Self::Method => (
                StatusCode::METHOD_NOT_ALLOWED,
                "METHOD_NOT_ALLOWED",
                "Phương thức không được hỗ trợ",
            ),
            Self::Database(..) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "DATABASE_UNAVAILABLE",
                "Chưa đọc được trạng thái cơ sở dữ liệu",
            ),
        };
        let mut body = json!({"code":code,"message":message,"status":status.as_u16()});
        if let Self::Database(connected, tls) = self {
            body["tls"] = tls;
            body["version"] = json!(env!("CARGO_PKG_VERSION"));
            body["database_ok"] = json!(connected);
            body["migration_version"] = json!(null);
        }
        (status, Json(body)).into_response()
    }
}

fn certificate_status(expires: Option<i64>, now: i64) -> serde_json::Value {
    let Some(end) = expires else {
        return serde_json::Value::Null;
    };
    let seconds = (end - now).max(0);
    let days = (seconds + 86399) / 86400;
    let warning = if end <= now {
        Some("Chứng chỉ máy chủ đã hết hạn. Hãy thay ngay.")
    } else if days <= 30 {
        Some("Chứng chỉ máy chủ còn tối đa 30 ngày. Hãy gia hạn ngay.")
    } else {
        None
    };
    json!({"days_remaining":days,"warning":warning})
}

#[test]
fn expiry_threshold() {
    for (seconds, days, warn) in [
        (31 * 86400, 31, false),
        (30 * 86400 + 1, 31, false),
        (30 * 86400, 30, true),
        (86400, 1, true),
        (0, 0, true),
    ] {
        let tls = certificate_status(Some(seconds), 0);
        assert_eq!(tls["days_remaining"], days);
        assert_eq!(tls["warning"].is_string(), warn);
    }
    assert!(certificate_status(None, 0).is_null());
}

async fn health(
    State(url): State<Arc<str>>,
    expires: Option<i64>,
    challenge: Option<&str>,
    lease: Option<store::integrity::deployment::RuntimeLease>,
) -> Response {
    let tls = certificate_status(expires, time::OffsetDateTime::now_utc().unix_timestamp());
    let readiness = match challenge {
        Some(request) => {
            let Some(lease) = lease.filter(|_| expires.is_some()) else {
                return ApiError::Database(false, tls).into_response();
            };
            store::integrity::deployment::answer(&url, &lease, request)
                .await
                .map(|proof| (store::LATEST, Some(proof)))
        }
        None => store::check_readiness(&url)
            .await
            .map(|version| (version, None)),
    };
    match readiness {
        Ok((version, proof)) => {
            let mut data = json!({
                "version": env!("CARGO_PKG_VERSION"),
                "database_ok": true,
                "tls":tls,"migration_version": version
            });
            if let Some(proof) = proof {
                data["runtime_proof"] = json!(proof);
            }
            Json(data).into_response()
        }
        Err(error) => {
            use store::StartupError::*;
            let (code, version) = match error {
                Newer(n) => ("DATABASE_NEWER", Some(n)),
                Older(n) => ("DATABASE_OLDER", Some(n)),
                InvalidHistory => ("MIGRATION_HISTORY_INVALID", None),
                Kn2Layout => ("KN2_SCHEMA_INCOMPATIBLE", Some(store::LATEST)),
                Integrity => ("KN2_INTEGRITY_FAILED", Some(store::LATEST)),
                RuntimeRole => ("KN2_RUNTIME_ROLE", Some(store::LATEST)),
                K27Layout => ("K27_SCHEMA_INCOMPATIBLE", Some(store::LATEST)),
                K26Layout => ("K26_SCHEMA_INCOMPATIBLE", Some(store::LATEST)),
                K24Layout => ("K24_SCHEMA_INCOMPATIBLE", Some(store::LATEST)),
                Busy => ("MIGRATION_IN_PROGRESS", None),
                Inspection => return ApiError::Database(true, tls).into_response(),
                Connection(_) | Timeout => return ApiError::Database(false, tls).into_response(),
            };
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "version":env!("CARGO_PKG_VERSION"), "database_ok":true,
                    "tls":tls,"migration_version":version,"status":503,"code":code,"message":error.to_string()
                })),
            )
                .into_response()
        }
    }
}

mod integrity_gate;
pub use integrity_gate::IntegrityGate;
mod imaging_image;
mod print_pdf;
mod routes;

pub fn router(url: String) -> Router {
    build_router(url, None)
}

pub fn https_router(url: String, expires: i64) -> Router {
    build_router(url, Some(expires))
}

fn build_router(url: String, expires: Option<i64>) -> Router {
    routes::registered(expires)
        .route_layer(middleware::from_fn(routes::require_declaration))
        .fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async { ApiError::Method })
        .with_state(Arc::<str>::from(url))
        .layer(middleware::from_fn(identify))
}
