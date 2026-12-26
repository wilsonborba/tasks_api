//! Axum HTTP router, application state, and request logging middleware.

pub mod auth;
pub mod logs;
pub mod system;

use std::sync::Arc;

use axum::{
    Router,
    middleware::{self, Next},
    response::Response,
    routing::get,
};
use tokio::sync::broadcast;

use crate::{
    core::{error::AppError, settings::Settings},
    dal::default_store_hooks,
    domain::{
        models::auth::{AgentAuthenticator, DisabledAgentAuthenticator, ServiceKeyRing},
        services::{StoreHooks, SystemService},
    },
};

/// Shared runtime state injected into Axum route handlers.
#[derive(Clone)]
pub struct AppState {
    pub settings: Settings,
    pub logs_tx: broadcast::Sender<String>,
    pub system: Arc<SystemService>,
    pub service_keys: ServiceKeyRing,
    pub agent_auth: Arc<dyn AgentAuthenticator>,
}

impl AppState {
    pub fn new(settings: Settings, logs_tx: broadcast::Sender<String>) -> Self {
        let hooks = default_store_hooks(&settings);
        Self::with_hooks(settings, logs_tx, hooks)
    }

    pub fn with_hooks(
        settings: Settings,
        logs_tx: broadcast::Sender<String>,
        hooks: StoreHooks,
    ) -> Self {
        Self::with_hooks_and_agent_auth(
            settings,
            logs_tx,
            hooks,
            Arc::new(DisabledAgentAuthenticator),
        )
    }

    pub fn with_hooks_and_agent_auth(
        settings: Settings,
        logs_tx: broadcast::Sender<String>,
        hooks: StoreHooks,
        agent_auth: Arc<dyn AgentAuthenticator>,
    ) -> Self {
        let service_keys = ServiceKeyRing::new(&settings.service_app_keys);
        Self {
            settings,
            logs_tx,
            system: Arc::new(SystemService::new(hooks)),
            service_keys,
            agent_auth,
        }
    }
}

/// Build the Tasks API Axum router.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(system::health))
        .route("/ready", get(system::ready))
        .route("/version", get(system::version))
        .route("/logs/stream", get(logs::stream))
        .fallback(not_found_handler)
        .layer(middleware::from_fn(request_log))
        .with_state(state)
}

async fn not_found_handler() -> AppError {
    AppError::not_found("Requested endpoint was not found.")
}

/// Log completed requests using only method, path, and status code.
pub async fn request_log(request: axum::extract::Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let mut response = next.run(request).await;
    tracing::info!(
        module = "http",
        %method,
        %path,
        status = response.status().as_u16(),
        "Request completed"
    );
    if path == "/logs/stream" {
        response
            .headers_mut()
            .insert("cache-control", "no-store".parse().unwrap());
        response
            .headers_mut()
            .insert("x-accel-buffering", "no".parse().unwrap());
    }
    response
}
