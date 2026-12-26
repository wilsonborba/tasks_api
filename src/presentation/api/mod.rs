//! Axum HTTP router, application state, and request logging middleware.

pub mod attachments;
pub mod auth;
pub mod collaboration;
pub mod drafts;
pub mod goals;
pub mod lists;
pub mod logs;
pub mod roles;
pub mod schedules;
pub mod structured;
pub mod system;
pub mod tasks;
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
    dal::{
        default_store_hooks,
        local::{PostgresHook, collaboration::DbAgentAuthenticator, db::Db},
        remote::{
            CouchDbHook, FsmHook, RedisHook, couchdb::DocumentStore, fsm::MediaStore,
            redis_cache::CacheStore,
        },
    },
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
    pub docs: Option<Arc<dyn DocumentStore>>,
    pub cache: Option<Arc<dyn CacheStore>>,
    pub media: Option<Arc<dyn MediaStore>>,
}

impl AppState {
    pub fn new(settings: Settings, logs_tx: broadcast::Sender<String>) -> Self {
        let hooks = default_store_hooks(&settings);
        Self::with_hooks(settings, logs_tx, hooks)
    }

    pub fn with_db(settings: Settings, logs_tx: broadcast::Sender<String>, db: Arc<Db>) -> Self {
        let mut hooks = default_store_hooks(&settings);
        hooks.postgres = Arc::new(PostgresHook::with_db(db.clone()));
        Self {
            service_keys: ServiceKeyRing::new(&settings.service_app_keys),
            settings,
            logs_tx,
            system: Arc::new(SystemService::new(hooks)),
            agent_auth: Arc::new(DbAgentAuthenticator::new(db.clone())),
            db: Some(db),
            docs: None,
            cache: None,
            media: None,
        }
    }

    pub fn with_stores(
        settings: Settings,
        logs_tx: broadcast::Sender<String>,
        db: Arc<Db>,
        docs: Arc<dyn DocumentStore>,
        cache: Arc<dyn CacheStore>,
        media: Arc<dyn MediaStore>,
    ) -> Self {
        let hooks = StoreHooks {
            postgres: Arc::new(PostgresHook::with_db(db.clone())),
            couchdb: Arc::new(CouchDbHook::with_store(docs.clone())),
            redis: Arc::new(RedisHook::with_cache(cache.clone())),
            fsm: Arc::new(FsmHook::with_media(media.clone())),
        };
        Self {
            service_keys: ServiceKeyRing::new(&settings.service_app_keys),
            settings,
            logs_tx,
            system: Arc::new(SystemService::new(hooks)),
            agent_auth: Arc::new(DbAgentAuthenticator::new(db.clone())),
            db: Some(db),
            docs: Some(docs),
            cache: Some(cache),
            media: Some(media),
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
            docs: None,
            cache: None,
            media: None,
        }
    }

    pub fn require_db(&self) -> Result<&Db, AppError> {
        self.db.as_deref().ok_or_else(|| AppError::Unavailable {
            text: "Database pool is not configured.".into(),
            details: None,
        })
    }

    pub fn require_docs(&self) -> Result<&dyn DocumentStore, AppError> {
        self.docs.as_deref().ok_or_else(|| AppError::Unavailable {
            text: "Document store is not configured.".into(),
            details: None,
        })
    }

    pub fn cache_store(&self) -> Option<&dyn CacheStore> {
        self.cache.as_deref()
    }

    pub fn require_media(&self) -> Result<&dyn MediaStore, AppError> {
        self.media.as_deref().ok_or_else(|| AppError::Unavailable {
            text: "Media attachment store is not configured.".into(),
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
        .route(
            "/workspaces/{workspace_id}/projects",
            get(structured::list_projects).post(structured::create_project),
        )
        .route(
            "/workspaces/{workspace_id}/projects/{project_id}",
            get(structured::get_project)
                .patch(structured::update_project)
                .delete(structured::delete_project),
        )
        .route(
            "/workspaces/{workspace_id}/projects/{project_id}/sections",
            get(structured::list_sections).post(structured::create_section),
        )
        .route(
            "/workspaces/{workspace_id}/projects/{project_id}/sections/{section_id}",
            patch(structured::update_section).delete(structured::delete_section),
        )
        .route(
            "/workspaces/{workspace_id}/workflow-flags",
            get(structured::list_workflow_flags).post(structured::create_workflow_flag),
        )
        .route(
            "/workspaces/{workspace_id}/workflow-flags/{flag_id}",
            patch(structured::update_workflow_flag).delete(structured::delete_workflow_flag),
        )
        .route(
            "/workspaces/{workspace_id}/tags",
            get(structured::list_tags).post(structured::create_tag),
        )
        .route(
            "/workspaces/{workspace_id}/tags/{tag_id}",
            delete(structured::delete_tag),
        )
        .route(
            "/workspaces/{workspace_id}/agents",
            get(collaboration::list_agents).post(collaboration::register_agent),
        )
        .route(
            "/workspaces/{workspace_id}/agents/{agent_id}/rotate",
            post(collaboration::rotate_agent_token),
        )
        .route(
            "/workspaces/{workspace_id}/agents/{agent_id}/revoke",
            post(collaboration::revoke_agent),
        )
        .route(
            "/workspaces/{workspace_id}/agents/{agent_id}",
            delete(collaboration::revoke_agent),
        )
        .route(
            "/workspaces/{workspace_id}/activity",
            get(collaboration::list_workspace_activity),
        )
        .route(
            "/workspaces/{workspace_id}/custom-fields",
            get(structured::get_custom_fields)
                .put(structured::publish_custom_fields)
                .post(structured::publish_custom_fields),
        )
        .route(
            "/workspaces/{workspace_id}/tasks",
            get(tasks::list_workspace_tasks).post(tasks::create_task),
        )
        .route(
            "/workspaces/{workspace_id}/tasks/{task_id}/promote",
            post(tasks::promote_workspace_task),
        )
        .route("/tasks", get(tasks::list_unified_tasks))
        .route("/tasks/{task_id}/promote", post(tasks::promote_task))
        .route(
            "/tasks/{task_id}/tags",
            get(structured::list_task_tags).post(structured::attach_task_tag),
        )
        .route(
            "/tasks/{task_id}/tags/{tag_id}",
            delete(structured::detach_task_tag),
        )
        .route(
            "/tasks/{task_id}",
            get(tasks::get_task)
                .patch(tasks::update_task)
                .delete(tasks::delete_task),
        )
        .route(
            "/tasks/{task_id}/assignees",
            get(collaboration::list_assignees).post(collaboration::assign_actor),
        )
        .route(
            "/tasks/{task_id}/assignees/{actor_type}/{actor_id}",
            delete(collaboration::unassign_actor),
        )
        .route(
            "/tasks/{task_id}/links",
            get(collaboration::list_task_links).post(collaboration::add_task_link),
        )
        .route(
            "/tasks/{task_id}/links/{link_type}/{target_task_id}",
            delete(collaboration::remove_task_link),
        )
        .route(
            "/tasks/{task_id}/comments",
            get(collaboration::list_comments).post(collaboration::add_comment),
        )
        .route(
            "/comments/{comment_id}",
            patch(collaboration::update_comment).delete(collaboration::delete_comment),
        )
        .route(
            "/tasks/{task_id}/activity",
            get(collaboration::list_task_activity),
        )
        .route(
            "/tasks/{task_id}/external-links",
            get(collaboration::list_external_links).post(collaboration::add_external_link),
        )
        .route(
            "/tasks/{task_id}/external-links/{link_id}",
            delete(collaboration::delete_external_link),
        )
        .route(
            "/tasks/{task_id}/public-preview",
            get(tasks::get_public_preview),
        )
        .route(
            "/tasks/{task_id}/visibility",
            patch(tasks::update_task_visibility),
        )
        .route(
            "/public/tasks/{public_share_id}",
            get(tasks::get_public_task),
        )
        .route(
            "/tasks/{task_id}/attachments",
            get(attachments::list_attachments).post(attachments::upload_attachment),
        )
        .route(
            "/attachments/{attachment_id}",
            get(attachments::download_attachment).delete(attachments::delete_attachment),
        )
        .route(
            "/tasks/{task_id}/schedule",
            get(schedules::get_schedule).put(schedules::set_schedule),
        )
        .route(
            "/tasks/{task_id}/complete-occurrence",
            post(schedules::complete_occurrence),
        )
        .route(
            "/tasks/{task_id}/reminders",
            get(schedules::list_task_reminders).post(schedules::create_reminder),
        )
        .route("/reminders/due", get(schedules::list_due_reminders))
        .route(
            "/reminders/{reminder_id}",
            patch(schedules::update_reminder).delete(schedules::delete_reminder),
        )
        .route("/roles", get(roles::list_roles).post(roles::create_role))
        .route(
            "/roles/bindings",
            get(roles::list_bindings)
                .put(roles::set_binding)
                .post(roles::set_binding)
                .delete(roles::remove_binding_query),
        )
        .route(
            "/roles/bindings/{target_type}/{target_id}",
            delete(roles::remove_binding_path),
        )
        .route(
            "/roles/{role_id}",
            patch(roles::update_role).delete(roles::delete_role),
        )
        .route("/planning/by-role", get(roles::planning_by_role))
        .route("/goals", get(goals::list_goals).post(goals::create_goal))
        .route(
            "/goals/{goal_id}",
            get(goals::get_goal)
                .patch(goals::update_goal)
                .delete(goals::delete_goal),
        )
        .route(
            "/goals/{goal_id}/links",
            get(goals::list_goal_links).post(goals::add_goal_link),
        )
        .route(
            "/goals/{goal_id}/links/{target_type}/{target_id}",
            delete(goals::remove_goal_link),
        )
        .route(
            "/drafts",
            get(drafts::list_drafts).post(drafts::create_draft),
        )
        .route(
            "/drafts/{draft_id}",
            get(drafts::get_draft).patch(drafts::update_draft),
        )
        .route("/drafts/{draft_id}/apply", post(drafts::apply_draft))
        .route("/drafts/{draft_id}/discard", post(drafts::discard_draft))
        .fallback(not_found_handler)
        .layer(middleware::from_fn(request_log))
        .with_state(state)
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

async fn not_found_handler() -> AppError {
    AppError::not_found("Requested endpoint was not found.")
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
