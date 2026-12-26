//! Operational endpoints: `/health`, `/ready`, and `/version`.

use std::sync::Arc;

use axum::{
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::Response,
};

use crate::{core::response::json_envelope, presentation::api::AppState};

/// `GET /health` - liveness check returning Option 2 JSON envelope.
pub async fn health(State(state): State<Arc<AppState>>) -> Response {
    let data = state.system.health();
    json_envelope(
        StatusCode::OK,
        "health_ok",
        "Tasks service is alive.",
        None,
        data,
    )
}

/// `GET /ready` - readiness check verifying configured store hooks.
pub async fn ready(State(state): State<Arc<AppState>>) -> Response {
    let report = state.system.readiness().await;
    let status = if report.ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let (code, text) = if report.ready {
        ("ready_ok", "Configured store hooks are ready.")
    } else {
        (
            "service_not_ready",
            "One or more required or configured store hooks are not ready.",
        )
    };
    let mut response = json_envelope(status, code, text, None, report);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

/// `GET /version` - read-only package and deployment timestamp metadata (no DB query).
pub async fn version(State(state): State<Arc<AppState>>) -> Response {
    let data = state.system.version();
    json_envelope(
        StatusCode::OK,
        "version_retrieved",
        "Tasks backend version retrieved.",
        None,
        data,
    )
}
