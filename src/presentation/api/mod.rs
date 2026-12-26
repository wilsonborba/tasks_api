//! Axum HTTP router, application state, and request logging middleware.

pub mod auth;
pub mod lists;
pub mod logs;
pub mod system;
pub mod workspaces;

use std::sync::Arc;

use axum::{
    Router,
    middleware::{self, Next},
    response::Response,
    routing::{delete, get, patch, post},
};
use tokio::sync::broadcast;

use crate::{
    core::{error::AppError, settings::Settings},
    dal::{default_store_hooks, local::db::Db},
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
    pub db: Option<Arc<Db>>,
}

impl AppState {
    pub fn new(settings: Settings, logs_tx: broadcast::Sender<String>) -> Self {
        let hooks = default_store_hooks(&settings);
        Self::with_hooks(settings, logs_tx, hooks)
    }

    pub fn with_db(settings: Settings, logs_tx: broadcast::Sender<String>, db: Arc<Db>) -> Self {
        let mut hooks = default_store_hooks(&settings);
        hooks.postgres = Arc::new(crate::dal::local::PostgresHook::with_db(db.clone()));
        Self {
            service_keys: ServiceKeyRing::new(&settings.service_app_keys),
            settings,
            logs_tx,
            system: Arc::new(SystemService::new(hooks)),
            agent_auth: Arc::new(DisabledAgentAuthenticator),
            db: Some(db),
        }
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
            db: None,
        }
    }

    pub fn require_db(&self) -> Result<&Db, AppError> {
        self.db.as_deref().ok_or_else(|| AppError::Unavailable {
            text: "Database pool is not configured.".into(),
            details: None,
        })
    }
}

/// Build the Tasks API Axum router.
pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(system::health))
        .route("/ready", get(system::ready))
        .route("/version", get(system::version))
        .route("/logs/stream", get(logs::stream))
        .route(
            "/workspaces",
            get(workspaces::list_workspaces).post(workspaces::create_workspace),
        )
        .route(
            "/workspaces/{workspace_id}",
            get(workspaces::get_workspace)
                .patch(workspaces::update_workspace)
                .delete(workspaces::delete_workspace),
        )
        .route(
            "/workspaces/{workspace_id}/members",
            get(workspaces::list_members).post(workspaces::add_member),
        )
        .route(
            "/workspaces/{workspace_id}/members/{user_uuid_id}",
            patch(workspaces::update_member_role).delete(workspaces::remove_member),
        )
        .route(
            "/workspaces/{workspace_id}/invites",
            get(workspaces::list_invites).post(workspaces::create_invite),
        )
        .route(
            "/workspaces/{workspace_id}/invites/{invite_id}",
            delete(workspaces::revoke_invite),
        )
        .route("/invites/{token}/accept", post(workspaces::accept_invite))
        .route(
            "/workspaces/{workspace_id}/list-groups",
            get(lists::list_groups).post(lists::create_list_group),
        )
        .route(
            "/workspaces/{workspace_id}/list-groups/{group_id}",
            patch(lists::update_list_group).delete(lists::delete_list_group),
        )
        .route(
            "/workspaces/{workspace_id}/lists",
            get(lists::list_lists).post(lists::create_list),
        )
        .route(
            "/workspaces/{workspace_id}/lists/{list_id}",
            patch(lists::update_list).delete(lists::delete_list),
        )
        .fallback(not_found_handler)
        .layer(middleware::from_fn(request_log))
        .with_state(state)
}

async fn not_found_handler() -> AppError {
    AppError::not_found("Requested endpoint was not found.")
}

/// Redact sensitive path segments (such as plaintext invite tokens) before logging.
pub fn sanitize_logged_path(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("/invites/") {
        if let Some((_, suffix)) = rest.split_once('/') {
            return format!("/invites/[redacted]/{suffix}");
        }
        if !rest.is_empty() {
            return "/invites/[redacted]".to_owned();
        }
    }
    path.to_owned()
}

/// Log completed requests using only method, sanitized path, and status code.
pub async fn request_log(request: axum::extract::Request, next: Next) -> Response {
    let method = request.method().clone();
    let raw_path = request.uri().path().to_owned();
    let path = sanitize_logged_path(&raw_path);
    let mut response = next.run(request).await;
    tracing::info!(
        module = "http",
        %method,
        %path,
        status = response.status().as_u16(),
        "Request completed"
    );
    if raw_path == "/logs/stream" {
        response
            .headers_mut()
            .insert("cache-control", "no-store".parse().unwrap());
        response
            .headers_mut()
            .insert("x-accel-buffering", "no".parse().unwrap());
    }
    response
}
