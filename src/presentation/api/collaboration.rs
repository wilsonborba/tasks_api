//! HTTP handlers for `workspace_agents`, multi-assignees, task dependencies, comments,
//! immutable `activity_log`, and `external_resource_links`.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use serde::Deserialize;

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::services::collaboration as svc,
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct RegisterAgentRequest {
    pub agent_id: Option<String>,
    pub name: String,
    pub owner_user_uuid_id: Option<String>,
    pub member_role: String,
}

#[derive(Debug, Deserialize)]
pub struct AssignActorRequest {
    pub actor_type: Option<String>,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTaskLinkRequest {
    pub target_task_id: String,
    pub link_type: String,
}

#[derive(Debug, Deserialize)]
pub struct CommentBodyRequest {
    pub body: String,
    pub mentions: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct CreateExternalLinkRequest {
    pub source_app: String,
    pub resource_type: String,
    pub resource_id: String,
    pub label: Option<String>,
}

pub async fn list_agents(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let agents = svc::list_agents(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_agents_listed",
        "Workspace agents retrieved.",
        None,
        serde_json::json!({ "agents": agents }),
    ))
}

pub async fn register_agent(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<RegisterAgentRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let issued = svc::register_agent(
        db,
        &ctx,
        &workspace_id,
        body.agent_id,
        body.name,
        body.owner_user_uuid_id,
        body.member_role,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "workspace_agent_registered",
        "Workspace agent registered.",
        None,
        issued,
    ))
}

pub async fn rotate_agent_token(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, agent_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let issued = svc::rotate_agent_token(db, &ctx, &workspace_id, &agent_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_agent_rotated",
        "Workspace agent token rotated.",
        None,
        issued,
    ))
}

pub async fn revoke_agent(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, agent_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let agent = svc::revoke_agent(db, &ctx, &workspace_id, &agent_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_agent_revoked",
        "Workspace agent revoked.",
        None,
        serde_json::json!({ "agent": agent }),
    ))
}

pub async fn list_assignees(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let assignees = svc::list_assignees(db, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_assignees_listed",
        "Task assignees retrieved.",
        None,
        serde_json::json!({ "assignees": assignees }),
    ))
}

pub async fn assign_actor(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<AssignActorRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let assignee = svc::assign_actor(
        db,
        state.cache_store(),
        &ctx,
        &task_id,
        body.actor_type,
        body.actor_id,
        body.on_behalf_of_user_uuid_id,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_assigned",
        "Task assignee added.",
        None,
        serde_json::json!({ "task_id": task_id, "assignee": assignee }),
    ))
}

pub async fn unassign_actor(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((task_id, actor_type, actor_id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::unassign_actor(
        db,
        state.cache_store(),
        &ctx,
        &task_id,
        &actor_type,
        &actor_id,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_unassigned",
        "Task assignee removed.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_task_links(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let links = svc::list_task_links(db, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_links_listed",
        "Task links retrieved.",
        None,
        serde_json::json!({ "links": links }),
    ))
}

pub async fn add_task_link(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<CreateTaskLinkRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let link = svc::add_task_link(db, &ctx, &task_id, body.target_task_id, body.link_type).await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "task_link_created",
        "Task dependency link created.",
        None,
        serde_json::json!({ "link": link }),
    ))
}

pub async fn remove_task_link(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((task_id, link_type, target_task_id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::remove_task_link(db, &ctx, &task_id, &link_type, &target_task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_link_removed",
        "Task dependency link removed.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_comments(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let comments = svc::list_comments(db, docs, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "comments_listed",
        "Task comments retrieved.",
        None,
        serde_json::json!({ "comments": comments }),
    ))
}

pub async fn add_comment(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<CommentBodyRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let comment = svc::add_comment(db, docs, &ctx, &task_id, body.body, body.mentions).await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "comment_created",
        "Comment created.",
        None,
        serde_json::json!({ "comment": comment }),
    ))
}

pub async fn update_comment(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(comment_id): Path<String>,
    Json(body): Json<CommentBodyRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let comment =
        svc::update_comment(db, docs, &ctx, &comment_id, body.body, body.mentions).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "comment_updated",
        "Comment updated.",
        None,
        serde_json::json!({ "comment": comment }),
    ))
}

pub async fn delete_comment(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(comment_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    svc::delete_comment(db, docs, &ctx, &comment_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "comment_deleted",
        "Comment deleted.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_task_activity(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let activity = svc::list_task_activity(db, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_activity_listed",
        "Task activity log retrieved.",
        None,
        serde_json::json!({ "activity": activity }),
    ))
}

pub async fn list_workspace_activity(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let activity = svc::list_workspace_activity(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_activity_listed",
        "Workspace activity log retrieved.",
        None,
        serde_json::json!({ "activity": activity }),
    ))
}

pub async fn list_external_links(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let links = svc::list_external_links(db, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "external_links_listed",
        "External resource links retrieved.",
        None,
        serde_json::json!({ "external_links": links }),
    ))
}

pub async fn add_external_link(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<CreateExternalLinkRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let link = svc::add_external_link(
        db,
        &ctx,
        &task_id,
        body.source_app,
        body.resource_type,
        body.resource_id,
        body.label,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "external_link_created",
        "External resource link created.",
        None,
        serde_json::json!({ "external_link": link }),
    ))
}

pub async fn delete_external_link(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((task_id, link_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_external_link(db, &ctx, &task_id, &link_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "external_link_deleted",
        "External resource link removed.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}
