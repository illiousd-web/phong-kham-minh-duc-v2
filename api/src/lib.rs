use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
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
    Database(bool),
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
            Self::Database(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "DATABASE_UNAVAILABLE",
                "Chưa đọc được trạng thái cơ sở dữ liệu",
            ),
        };
        let mut body = json!({"code":code,"message":message,"status":status.as_u16()});
        if let Self::Database(connected) = self {
            body["version"] = json!(env!("CARGO_PKG_VERSION"));
            body["database_ok"] = json!(connected);
            body["migration_version"] = json!(null);
        }
        (status, Json(body)).into_response()
    }
}

async fn health(State(url): State<Arc<str>>) -> Response {
    let mut connected = false;
    let probe = async {
        let client = store::connect(&url).await.ok()?;
        connected = true;
        Some(store::version(&client).await)
    };
    match tokio::time::timeout(Duration::from_secs(3), probe).await {
        Ok(Some(Ok(version))) => Json(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "database_ok": true,
            "migration_version": version
        }))
        .into_response(),
        Ok(Some(Err(error))) => {
            use store::MigrationError::*;
            let (code, version) = match error {
                Newer(n) => ("DATABASE_NEWER", Some(n)),
                InvalidHistory => ("MIGRATION_HISTORY_INVALID", None),
                Database => return ApiError::Database(true).into_response(),
            };
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "version":env!("CARGO_PKG_VERSION"), "database_ok":true,
                    "migration_version":version,"status":503,"code":code,"message":error.message()
                })),
            )
                .into_response()
        }
        _ => ApiError::Database(connected).into_response(),
    }
}

mod routes;

pub fn router(url: String) -> Router {
    routes::registered()
        .route_layer(middleware::from_fn(routes::require_declaration))
        .fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async { ApiError::Method })
        .with_state(Arc::<str>::from(url))
        .layer(middleware::from_fn(identify))
}
