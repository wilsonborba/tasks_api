use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    response::IntoResponse,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;
use tracing_subscriber::fmt::MakeWriter;

use tasks_api::{
    core::{
        error::AppError,
        logs::{LineFormat, LogWriter, Redactor, STREAM_BUFFER_CAPACITY},
        settings::Settings,
        utils::{contains_emoji, is_ict_rfc3339},
    },
    dal::default_store_hooks,
    domain::{
        models::{HookFuture, StoreCheckOutcome, StoreHook},
        services::StoreHooks,
    },
    presentation::api::{AppState, router},
};

struct FailingHook {
    detail: &'static str,
}

impl StoreHook for FailingHook {
    fn check(&self) -> HookFuture<'_> {
        let detail = self.detail.to_owned();
        Box::pin(async move {
            StoreCheckOutcome {
                configured: true,
                ready: false,
                status: "unavailable",
                detail,
            }
        })
    }
}

fn configured_test_settings() -> Settings {
    Settings::from_map(&HashMap::from([
        ("HOST".into(), "127.0.0.1".into()),
        ("PORT".into(), "8115".into()),
        ("DEVELOPMENT".into(), "true".into()),
        (
            "DATABASE_URL".into(),
            "postgres://tasks_user:fixture-db-secret@127.0.0.1:5432/tasks_db".into(),
        ),
        ("COUCHDB_URL".into(), "http://127.0.0.1:5984".into()),
        ("COUCHDB_DATABASE".into(), "tasks_docs".into()),
        ("COUCHDB_PASSWORD".into(), "fixture-couch-secret".into()),
        (
            "REDIS_URL".into(),
            "redis://:fixture-redis-secret@127.0.0.1:6379/2".into(),
        ),
        ("FSM_URL".into(), "http://127.0.0.1:8484".into()),
        ("FSM_APP_NAME".into(), "tasks".into()),
        ("FSM_APP_KEY".into(), "fixture-fsm-secret".into()),
    ]))
}

#[tokio::test]
async fn health_endpoint_returns_option_2_envelope() {
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::new(configured_test_settings(), logs_tx));
    let app = router(state);

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 16_384).await.unwrap();
    let json_body: Value = serde_json::from_slice(&body).unwrap();

    assert_eq!(json_body["message"]["code"], "health_ok");
    assert!(json_body["message"].get("details").is_none());
    assert_eq!(json_body["data"]["status"], "ok");
    assert_eq!(json_body["data"]["app_id"], "tasks");
    assert_eq!(json_body["data"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(!contains_emoji(&json_body.to_string()));
}

#[tokio::test]
async fn version_endpoint_returns_exact_shape_and_ict_offset() {
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    // Unconfigured stores prove /version performs zero store/DB queries.
    let state = Arc::new(AppState::new(Settings::default(), logs_tx));
    let app = router(state);

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/version")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 16_384).await.unwrap();
    let json_body: Value = serde_json::from_slice(&body).unwrap();

    assert_eq!(json_body["message"]["code"], "version_retrieved");
    assert!(!json_body["message"]["text"].as_str().unwrap().is_empty());
    assert!(json_body["message"].get("details").is_none());
    assert_eq!(json_body["data"]["app_id"], "tasks");
    assert_eq!(json_body["data"]["version"], env!("CARGO_PKG_VERSION"));

    let deployed_at = json_body["data"]["deployed_at"].as_str().unwrap();
    assert!(
        is_ict_rfc3339(deployed_at),
        "deployed_at must be ICT (+07:00) RFC 3339, got: {deployed_at}"
    );
    assert!(!contains_emoji(&json_body.to_string()));
}

#[tokio::test]
async fn ready_endpoint_verifies_configured_store_hooks_and_failures() {
    let settings = configured_test_settings();
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let ready_state = Arc::new(AppState::new(settings.clone(), logs_tx.clone()));
    let ready_resp = router(ready_state)
        .oneshot(
            Request::builder()
                .uri("/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(ready_resp.status(), StatusCode::OK);
    let ready_json: Value =
        serde_json::from_slice(&to_bytes(ready_resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(ready_json["message"]["code"], "ready_ok");
    assert_eq!(ready_json["data"]["status"], "ready");
    assert_eq!(ready_json["data"]["ready"], true);
    assert_eq!(ready_json["data"]["checks"]["postgres"]["ready"], true);
    assert_eq!(ready_json["data"]["checks"]["couchdb"]["ready"], true);
    assert_eq!(ready_json["data"]["checks"]["redis"]["ready"], true);
    assert_eq!(ready_json["data"]["checks"]["fsm"]["ready"], true);

    // Unconfigured settings must fail readiness with 503.
    let unconfigured_state = Arc::new(AppState::new(Settings::default(), logs_tx.clone()));
    let unconfigured_resp = router(unconfigured_state)
        .oneshot(
            Request::builder()
                .uri("/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unconfigured_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let unconfigured_json: Value = serde_json::from_slice(
        &to_bytes(unconfigured_resp.into_body(), 16_384)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(unconfigured_json["message"]["code"], "service_not_ready");
    assert_eq!(unconfigured_json["data"]["ready"], false);

    // Failing remote store hook must fail readiness with 503.
    let mut hooks: StoreHooks = default_store_hooks(&settings);
    hooks.couchdb = Arc::new(FailingHook {
        detail: "CouchDB probe failed",
    });
    let failing_state = Arc::new(AppState::with_hooks(settings, logs_tx, hooks));
    let failing_resp = router(failing_state)
        .oneshot(
            Request::builder()
                .uri("/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(failing_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let failing_json: Value =
        serde_json::from_slice(&to_bytes(failing_resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(failing_json["message"]["code"], "service_not_ready");
    assert_eq!(failing_json["data"]["checks"]["couchdb"]["ready"], false);
    assert_eq!(
        failing_json["data"]["checks"]["couchdb"]["status"],
        "unavailable"
    );
}

#[tokio::test]
async fn unknown_route_and_app_errors_use_option_2_envelope() {
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::new(configured_test_settings(), logs_tx));
    let resp = router(state)
        .oneshot(
            Request::builder()
                .uri("/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let json_body: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(json_body["message"]["code"], "not_found");
    assert!(json_body["message"].get("details").is_none());
    assert_eq!(json_body["data"], Value::Null);

    let validation_resp = AppError::Validation {
        text: "Validation failed.".into(),
        details: Some(json!({"field": "title"})),
    }
    .into_response();
    assert_eq!(validation_resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let validation_json: Value =
        serde_json::from_slice(&to_bytes(validation_resp.into_body(), 16_384).await.unwrap())
            .unwrap();
    assert_eq!(validation_json["message"]["code"], "validation_failed");
    assert_eq!(validation_json["message"]["details"]["field"], "title");
    assert_eq!(validation_json["data"], Value::Null);
}

#[tokio::test]
async fn logs_stream_delivers_redacted_lines_and_handles_slow_consumer_lag() {
    let settings = configured_test_settings();
    let (logs_tx, _) = broadcast::channel(4);
    let state = Arc::new(AppState::new(settings.clone(), logs_tx.clone()));
    let app = router(state);

    let response = app
        .oneshot(
            Request::builder()
                .uri("/logs/stream")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["x-accel-buffering"], "no");

    let mut body = response.into_body().into_data_stream();

    // Emit a log event through LineFormat + LogWriter containing secrets to verify redaction.
    let writer = LogWriter(logs_tx.clone());
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .event_format(LineFormat {
            development: settings.development(),
            redactor: Redactor::new(&settings),
        })
        .with_writer(move || writer.make_writer())
        .finish();

    tracing::subscriber::with_default(subscriber, || {
        tracing::info!(
            module = "auth",
            token = "raw-bearer-token",
            "Loaded key fixture-fsm-secret and fixture-db-secret"
        );
    });

    let first_chunk = tokio::time::timeout(Duration::from_secs(2), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first_text = String::from_utf8_lossy(&first_chunk);
    assert!(first_text.contains("event: log"));
    assert!(first_text.contains("INFO tasks auth"));
    assert!(!first_text.contains("raw-bearer-token"));
    assert!(!first_text.contains("fixture-fsm-secret"));
    assert!(!first_text.contains("fixture-db-secret"));
    assert!(first_text.contains("[redacted]"));

    // Overflow the bounded channel (capacity 4) to trigger RecvError::Lagged safely.
    for i in 0..8 {
        let _ = logs_tx.send(format!(
            "2026-12-26T00:00:00.000Z INFO tasks test buffered-line-{i}"
        ));
    }

    let lag_chunk = tokio::time::timeout(Duration::from_secs(2), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let lag_text = String::from_utf8_lossy(&lag_chunk);
    assert!(
        lag_text.contains("event: gap"),
        "expected gap event on lag, got: {lag_text}"
    );
    assert!(lag_text.contains("log events skipped"));

    // Stream remains alive after lag and delivers subsequent log lines.
    let _ = logs_tx.send("2026-12-26T00:00:01.000Z INFO tasks test recovered-after-lag".into());
    let mut saw_recovered = false;
    for _ in 0..6 {
        let chunk = tokio::time::timeout(Duration::from_secs(2), body.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if String::from_utf8_lossy(&chunk).contains("recovered-after-lag") {
            saw_recovered = true;
            break;
        }
    }
    assert!(saw_recovered, "stream did not recover after lag");
}
