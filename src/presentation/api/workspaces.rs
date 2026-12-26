//! HTTP handlers for workspaces, RBAC members, and shareable invite links.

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
    domain::{
        models::workspaces::DEFAULT_INBOX_LIST_NAME,
        services::{
            policy::AccessAction,
            workspaces::{
                self as svc, CreateInviteInput, CreateWorkspaceInput, UpdateWorkspaceInput,
            },
        },
    },
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CreateWorkspaceRequest {
    pub name: String,
    pub kind: Option<String>,
    pub owner_app_id: Option<String>,
    pub allow_tasks_app_writes: Option<bool>,
    pub allow_public_task_sharing: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateWorkspaceRequest {
    pub name: Option<String>,
    pub allow_tasks_app_writes: Option<bool>,
    pub allow_public_task_sharing: Option<bool>,
    pub visibility: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AddMemberRequest {
    pub user_uuid_id: String,
    pub member_role: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateMemberRoleRequest {
    pub member_role: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateInviteRequest {
    pub target_member_role: String,
    pub expires_at: Option<String>,
    pub max_uses: Option<i64>,
}

pub async fn list_workspaces(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let workspaces = svc::list_workspaces(db, &ctx).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspaces_listed",
        "Workspaces retrieved.",
        None,
        serde_json::json!({ "workspaces": workspaces }),
    ))
}

pub async fn create_workspace(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateWorkspaceRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let (workspace, created) = svc::create_workspace(
        db,
        &ctx,
        CreateWorkspaceInput {
            name: body.name,
            kind: body.kind,
            owner_app_id: body.owner_app_id,
            allow_tasks_app_writes: body.allow_tasks_app_writes,
            allow_public_task_sharing: body.allow_public_task_sharing,
        },
    )
    .await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(json_envelope(
        status,
        if created {
            "workspace_created"
        } else {
            "workspace_provisioned"
        },
        if created {
            "Workspace created."
        } else {
            "App workspace already exists."
        },
        None,
        serde_json::json!({
            "workspace": workspace,
            "default_list_name": DEFAULT_INBOX_LIST_NAME,
        }),
    ))
}

pub async fn get_workspace(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let (workspace, _) =
        svc::load_authorized_workspace(db, &ctx, &workspace_id, AccessAction::Read).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_retrieved",
        "Workspace retrieved.",
        None,
        serde_json::json!({ "workspace": workspace }),
    ))
}

pub async fn update_workspace(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<UpdateWorkspaceRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let workspace = svc::update_workspace(
        db,
        &ctx,
        &workspace_id,
        UpdateWorkspaceInput {
            name: body.name,
            allow_tasks_app_writes: body.allow_tasks_app_writes,
            allow_public_task_sharing: body.allow_public_task_sharing,
            visibility: body.visibility,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_updated",
        "Workspace updated.",
        None,
        serde_json::json!({ "workspace": workspace }),
    ))
}

pub async fn delete_workspace(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_workspace(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_deleted",
        "Workspace deleted.",
        None,
        serde_json::json!({ "workspace_id": workspace_id }),
    ))
}

pub async fn list_members(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let members = svc::list_members(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_members_listed",
        "Workspace members retrieved.",
        None,
        serde_json::json!({ "members": members }),
    ))
}

pub async fn add_member(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<AddMemberRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let member = svc::add_member(
        db,
        &ctx,
        &workspace_id,
        &body.user_uuid_id,
        &body.member_role,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "workspace_member_added",
        "Workspace member added.",
        None,
        serde_json::json!({ "member": member }),
    ))
}

pub async fn update_member_role(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, user_uuid_id)): Path<(String, String)>,
    Json(body): Json<UpdateMemberRoleRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let member =
        svc::update_member_role(db, &ctx, &workspace_id, &user_uuid_id, &body.member_role).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_member_updated",
        "Workspace member role updated.",
        None,
        serde_json::json!({ "member": member }),
    ))
}

pub async fn remove_member(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, user_uuid_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::remove_member(db, &ctx, &workspace_id, &user_uuid_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_member_removed",
        "Workspace member removed.",
        None,
        serde_json::json!({ "workspace_id": workspace_id, "user_uuid_id": user_uuid_id }),
    ))
}

pub async fn create_invite(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateInviteRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let created = svc::create_invite(
        db,
        &ctx,
        &workspace_id,
        CreateInviteInput {
            target_member_role: body.target_member_role,
            expires_at: body.expires_at,
            max_uses: body.max_uses,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "workspace_invite_created",
        "Workspace invite created.",
        None,
        created,
    ))
}

pub async fn list_invites(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let invites = svc::list_invites(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_invites_listed",
        "Workspace invites retrieved.",
        None,
        serde_json::json!({ "invites": invites }),
    ))
}

pub async fn revoke_invite(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, invite_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::revoke_invite(db, &ctx, &workspace_id, &invite_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_invite_revoked",
        "Workspace invite revoked.",
        None,
        serde_json::json!({ "invite_id": invite_id }),
    ))
}

pub async fn accept_invite(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let accepted = svc::accept_invite(db, &ctx, &token).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_invite_accepted",
        "Joined workspace via invite.",
        None,
        accepted,
    ))
}
