//! One gate per listener. Database-backed "read" endpoints may extend sessions;
//! pause all such operations while verification is failing.
use std::{future::Future, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::Request,
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio::{
    sync::RwLock,
    time::{Instant, MissedTickBehavior, interval_at},
};

const PERIOD: Duration = Duration::from_secs(5 * 60);

#[derive(Clone)]
pub struct IntegrityGate(Arc<RwLock<bool>>);

impl IntegrityGate {
    pub fn protect(router: Router, expires: Option<i64>) -> (Router, Self) {
        let gate = Self(Arc::new(RwLock::new(true)));
        let shared = gate.clone();
        let guarded = router.layer(middleware::from_fn(move |req: Request, next: Next| {
            let shared = shared.clone();
            async move {
                let pass = shared.0.read().await;
                if !*pass {
                    let health = req.uri().path() == "/api/v2/health";
                    return blocked(health, expires);
                }
                // Keep the permit until all request-side DB writes have finished.
                let response = next.run(req).await;
                drop(pass);
                response
            }
        }));
        (guarded, gate)
    }

    pub async fn monitor(&self, url: &str, changed: impl Fn(bool)) {
        self.schedule(
            || async { store::check_runtime_readiness(url).await.is_ok() },
            changed,
        )
        .await;
    }

    async fn schedule<F: Future<Output = bool>>(
        &self,
        mut verify: impl FnMut() -> F,
        changed: impl Fn(bool),
    ) {
        let mut tick = interval_at(Instant::now() + PERIOD, PERIOD);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            // Don't race a new write with transition to the closed state.
            let mut guard = self.0.write().await;
            let good = verify().await;
            if *guard != good {
                *guard = good;
                changed(good);
            }
        }
    }
}

fn blocked(health: bool, expires: Option<i64>) -> Response {
    let mut body = json!({
        "code":"KN2_INTEGRITY_FAILED",
        "message":"Không xác minh được toàn vẹn CSDL. Đã khóa ghi; liên hệ quản trị viên kiểm tra quy trình KN2/K10.",
        "status":503
    });
    if health {
        body["version"] = json!(env!("CARGO_PKG_VERSION"));
        body["database_ok"] = json!(false);
        body["migration_version"] = json!(null);
        body["tls"] =
            crate::certificate_status(expires, time::OffsetDateTime::now_utc().unix_timestamp());
    }
    let mut response = (StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request as HttpRequest, routing::post};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tower::ServiceExt;

    #[tokio::test(start_paused = true)]
    async fn five_minute_integrity_failure_blocks_requests_until_next_success() {
        let (router, gate) = IntegrityGate::protect(
            Router::new().route("/write", post(|| async { StatusCode::NO_CONTENT })),
            None,
        );
        let wrong_key = Arc::new(AtomicBool::new(true));
        let key = wrong_key.clone();
        let probes = Arc::new(AtomicUsize::new(0));
        let count = probes.clone();
        let task = tokio::spawn(async move {
            gate.schedule(
                || std::future::ready(!key.load(Ordering::Relaxed)),
                |_| {
                    count.fetch_add(1, Ordering::Relaxed);
                },
            )
            .await;
        });
        tokio::task::yield_now().await;
        let write = || {
            router
                .clone()
                .oneshot(HttpRequest::post("/write").body(Body::empty()).unwrap())
        };
        tokio::time::advance(PERIOD - Duration::from_secs(1)).await;
        assert_eq!(write().await.unwrap().status(), StatusCode::NO_CONTENT);
        assert_eq!(probes.load(Ordering::Relaxed), 0);
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(
            write().await.unwrap().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(probes.load(Ordering::Relaxed), 1);
        wrong_key.store(false, Ordering::Relaxed);
        assert_eq!(
            write().await.unwrap().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        tokio::time::advance(PERIOD).await;
        tokio::task::yield_now().await;
        assert_eq!(write().await.unwrap().status(), StatusCode::NO_CONTENT);
        assert_eq!(probes.load(Ordering::Relaxed), 2);
        task.abort();
    }
}
