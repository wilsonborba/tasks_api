//! HTTP handlers for private personal focus roles, role bindings, and role-grouped planning views.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
};
use serde::{Deserialize, Deserializer};

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::services::roles::{self as svc, UpdateRoleInput},
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CreateRoleRequest {
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateRoleRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub description: Option<Option<String>>,
}

#[derive(Debug, Deserialize)]
pub struct SetBindingRequest {
    pub target_type: String,
    pub target_id: String,
    pub user_role_id: String,
}

#[derive(Debug, Deserialize)]
pub struct BindingTargetQuery {
    pub target_type: String,
    pub target_id: String,
}

#[derive(Debug, Deserialize)]
pub struct PlanningQuery {
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

pub async fn list_roles(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let roles = svc::list_roles(db, &ctx).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "roles_listed",
        "Focus roles retrieved.",
        None,
        serde_json::json!({ "roles": roles }),
    ))
}

pub async fn create_role(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateRoleRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let role = svc::create_role(db, &ctx, body.name, body.description).await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "role_created",
        "Focus role created.",
        None,
        serde_json::json!({ "role": role }),
    ))
}

pub async fn update_role(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(role_id): Path<String>,
    Json(body): Json<UpdateRoleRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let role = svc::update_role(
        db,
        &ctx,
        &role_id,
        UpdateRoleInput {
            name: body.name,
            description: body.description,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "role_updated",
        "Focus role updated.",
        None,
        serde_json::json!({ "role": role }),
    ))
}

pub async fn delete_role(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(role_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_role(db, &ctx, &role_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "role_deleted",
        "Focus role deleted.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_bindings(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let bindings = svc::list_bindings(db, &ctx).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "role_bindings_listed",
        "Role bindings retrieved.",
        None,
        serde_json::json!({ "bindings": bindings }),
    ))
}

pub async fn set_binding(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Json(body): Json<SetBindingRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let binding = svc::set_binding(
        db,
        &ctx,
        body.target_type,
        body.target_id,
        body.user_role_id,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "role_binding_saved",
        "Role binding saved.",
        None,
        serde_json::json!({ "binding": binding }),
    ))
}

pub async fn remove_binding_query(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Query(query): Query<BindingTargetQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::remove_binding(db, &ctx, query.target_type, query.target_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "role_binding_removed",
        "Role binding removed.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn remove_binding_path(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((target_type, target_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::remove_binding(db, &ctx, target_type, target_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "role_binding_removed",
        "Role binding removed.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn planning_by_role(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Query(query): Query<PlanningQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let buckets = svc::planning_by_role(db, &ctx, query.horizon, query.horizon_key).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "planning_by_role_retrieved",
        "Role planning view retrieved.",
        None,
        serde_json::json!({ "buckets": buckets }),
    ))
}
