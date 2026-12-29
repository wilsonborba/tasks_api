//! HTTP handlers for collapsible `list_groups` and `lists` CRUD.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use serde::{Deserialize, Deserializer};

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::services::workspaces::{self as svc, CreateListInput, UpdateListInput},
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CreateListGroupRequest {
    pub name: String,
    pub project_id: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateListGroupRequest {
    pub name: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateListRequest {
    pub name: String,
    pub project_id: Option<String>,
    pub list_group_id: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateListRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub project_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub list_group_id: Option<Option<String>>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

pub async fn list_groups(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let groups = svc::list_groups(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "list_groups_listed",
        "List groups retrieved.",
        None,
        serde_json::json!({ "list_groups": groups }),
    ))
}

pub async fn create_list_group(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateListGroupRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let group = svc::create_list_group(
        db,
        &ctx,
        &workspace_id,
        body.project_id,
        &body.name,
        body.position,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "list_group_created",
        "List group created.",
        None,
        serde_json::json!({ "list_group": group }),
    ))
}

pub async fn update_list_group(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, group_id)): Path<(String, String)>,
    Json(body): Json<UpdateListGroupRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let group =
        svc::update_list_group(db, &ctx, &workspace_id, &group_id, body.name, body.position)
            .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "list_group_updated",
        "List group updated.",
        None,
        serde_json::json!({ "list_group": group }),
    ))
}

pub async fn delete_list_group(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, group_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_list_group(db, &ctx, &workspace_id, &group_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "list_group_deleted",
        "List group deleted.",
        None,
        serde_json::json!({ "list_group_id": group_id }),
    ))
}

pub async fn list_lists(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let lists = svc::list_lists(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "lists_listed",
        "Lists retrieved.",
        None,
        serde_json::json!({ "lists": lists }),
    ))
}

pub async fn create_list(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateListRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let list = svc::create_list(
        db,
        &ctx,
        &workspace_id,
        CreateListInput {
            project_id: body.project_id,
            list_group_id: body.list_group_id,
            name: body.name,
            visibility: body.visibility,
            position: body.position,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "list_created",
        "List created.",
        None,
        serde_json::json!({ "list": list }),
    ))
}

pub async fn update_list(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, list_id)): Path<(String, String)>,
    Json(body): Json<UpdateListRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let list = svc::update_list(
        db,
        &ctx,
        &workspace_id,
        &list_id,
        UpdateListInput {
            project_id: body.project_id,
            list_group_id: body.list_group_id,
            name: body.name,
            visibility: body.visibility,
            position: body.position,
        },
    )
    .await?;
    crate::domain::services::tasks::invalidate_task_caches(
        state.cache.as_deref(),
        &workspace_id,
        "tasks",
    )
    .await;
    Ok(json_envelope(
        StatusCode::OK,
        "list_updated",
        "List updated.",
        None,
        serde_json::json!({ "list": list }),
    ))
}

pub async fn delete_list(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, list_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_list(db, &ctx, &workspace_id, &list_id).await?;
    crate::domain::services::tasks::invalidate_task_caches(
        state.cache.as_deref(),
        &workspace_id,
        "tasks",
    )
    .await;
    Ok(json_envelope(
        StatusCode::OK,
        "list_deleted",
        "List deleted.",
        None,
        serde_json::json!({ "list_id": list_id }),
    ))
}
