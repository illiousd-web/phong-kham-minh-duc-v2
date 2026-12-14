//! One gate per listener. Database-backed "read" endpoints may extend sessions;
//! pause all such operations while verification is failing.
use std::{
    future::Future,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::Request,
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio::time::{Instant, MissedTickBehavior, interval_at};

const PERIOD: Duration = Duration::from_secs(5 * 60);

#[derive(Clone)]
pub struct IntegrityGate(Arc<AtomicBool>);

impl IntegrityGate {
    pub fn protect(router: Router, expires: Option<i64>) -> (Router, Self) {
        let gate = Self(Arc::new(AtomicBool::new(true)));
        let shared = gate.clone();
        let guarded = router.layer(middleware::from_fn(move |mut req: Request, next: Next| {
            let shared = shared.clone();
            async move {
                let health = req.uri().path() == "/api/v2/health";
                if let Some(response) = shared.rejection(health, expires) {
                    return response;
                }
                // No lock/permit spans a slow upload or database operation.
                // The registered routes recheck admission after body extraction.
                req.extensions_mut().insert(shared.clone());
                let response = next.run(req).await;
                // Do not return a stale healthy response if the gate closed
                // during the probe. Never rewrite a committed write's response.
                if health {
                    shared.rejection(true, expires).unwrap_or(response)
                } else {
                    response
                }
            }
        }));
        (guarded, gate)
    }

    pub(super) fn rejection(&self, health: bool, expires: Option<i64>) -> Option<Response> {
        (!self.0.load(Ordering::Acquire)).then(|| blocked(health, expires))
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
            // The DB probe has its own deadline. Publish only completed
            // verdicts; never wait for in-flight HTTP handlers to drain.
            let good = verify().await;
            if self.0.swap(good, Ordering::AcqRel) != good {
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
    use std::sync::atomic::AtomicUsize;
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

    #[tokio::test(start_paused = true)]
    async fn slow_monitor_does_not_block_health_and_late_body_rechecks_gate() {
        use tokio::{
            sync::Notify,
            time::{advance, timeout},
        };
        let waiting = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        // Pause between admission and the real registered route, like a body
        // which has not finished uploading. No real login or DB is needed.
        let slow = crate::router(String::new()).layer(middleware::from_fn({
            let (waiting, resume) = (waiting.clone(), resume.clone());
            move |req: Request, next: Next| {
                let (waiting, resume) = (waiting.clone(), resume.clone());
                async move {
                    if req.uri().path() == "/api/v2/health" {
                        return StatusCode::OK.into_response();
                    }
                    waiting.notify_one();
                    resume.notified().await;
                    next.run(req).await
                }
            }
        }));
        let (router, gate) = IntegrityGate::protect(slow, None);
        let late = tokio::spawn(
            router.clone().oneshot(
                HttpRequest::post("/api/v2/login")
                    .body(Body::empty())
                    .unwrap(),
            ),
        );
        let bound = Duration::from_secs(1);
        timeout(bound, waiting.notified()).await.unwrap();
        let verifying = Arc::new(Notify::new());
        let verdict = Arc::new(Notify::new());
        let published = Arc::new(Notify::new());
        let monitor = tokio::spawn({
            let published = published.clone();
            let (gate, verifying, verdict) = (gate.clone(), verifying.clone(), verdict.clone());
            async move {
                gate.schedule(
                    || async {
                        verifying.notify_one();
                        verdict.notified().await;
                        false
                    },
                    |_| published.notify_one(),
                )
                .await
            }
        });
        tokio::task::yield_now().await;
        advance(PERIOD).await;
        timeout(bound, verifying.notified())
            .await
            .expect("monitor blocked by pending request");
        // Simulate a separate, already-ready health handler while the monitor
        // is waiting on I/O. A lock read here would hang behind the verifier.
        let health = || async {
            let request = HttpRequest::get("/api/v2/health")
                .body(Body::empty())
                .unwrap();
            timeout(bound, router.clone().oneshot(request))
                .await
                .unwrap()
                .unwrap()
                .status()
        };
        assert_eq!(health().await, StatusCode::OK);
        verdict.notify_one();
        timeout(bound, published.notified()).await.unwrap();
        assert_eq!(health().await, StatusCode::SERVICE_UNAVAILABLE);
        resume.notify_one();
        let delayed = timeout(bound, late).await.unwrap().unwrap().unwrap();
        assert_eq!(delayed.status(), StatusCode::SERVICE_UNAVAILABLE);
        monitor.abort();
    }
}
