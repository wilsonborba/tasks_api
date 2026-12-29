//! HTTP handlers for Projects, Sections, Workflow Flags, Tags, Task Tags, and Workspace Custom Field Schemas.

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
    domain::services::{
        guardrail::SchemaField,
        structured::{
            self as svc, CreateProjectInput, CreateSectionInput, CreateWorkflowFlagInput,
            UpdateProjectInput, UpdateSectionInput, UpdateWorkflowFlagInput,
        },
    },
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CreateProjectRequest {
    pub name: String,
    pub key_prefix: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateProjectRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub key_prefix: Option<Option<String>>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSectionRequest {
    pub name: String,
    pub list_group_id: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSectionRequest {
    pub name: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateWorkflowFlagRequest {
    pub name: String,
    pub bound_status: Option<String>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateWorkflowFlagRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub bound_status: Option<Option<String>>,
    pub position: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateTagRequest {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct AttachTaskTagRequest {
    pub tag_id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PublishCustomFieldsRequest {
    pub description: Option<String>,
    pub fields: Vec<SchemaField>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

pub async fn list_projects(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let projects = svc::list_projects(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "projects_listed",
        "Projects retrieved.",
        None,
        serde_json::json!({ "projects": projects }),
    ))
}

pub async fn get_project(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, project_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let project = svc::get_project(db, &ctx, &workspace_id, &project_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "project_retrieved",
        "Project retrieved.",
        None,
        serde_json::json!({ "project": project }),
    ))
}

pub async fn create_project(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateProjectRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let project = svc::create_project(
        db,
        &ctx,
        &workspace_id,
        CreateProjectInput {
            name: body.name,
            key_prefix: body.key_prefix,
            visibility: body.visibility,
            position: body.position,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "project_created",
        "Project created.",
        None,
        serde_json::json!({ "project": project }),
    ))
}

pub async fn update_project(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, project_id)): Path<(String, String)>,
    Json(body): Json<UpdateProjectRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let project = svc::update_project(
        db,
        &ctx,
        &workspace_id,
        &project_id,
        UpdateProjectInput {
            name: body.name,
            key_prefix: body.key_prefix,
            visibility: body.visibility,
            position: body.position,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "project_updated",
        "Project updated.",
        None,
        serde_json::json!({ "project": project }),
    ))
}

pub async fn delete_project(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, project_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_project(db, &ctx, &workspace_id, &project_id).await?;
    crate::domain::services::tasks::invalidate_task_caches(
        state.cache.as_deref(),
        &workspace_id,
        "tasks",
    )
    .await;
    Ok(json_envelope(
        StatusCode::OK,
        "project_deleted",
        "Project deleted.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_sections(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, project_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let sections = svc::list_sections(db, &ctx, &workspace_id, &project_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "sections_listed",
        "Sections retrieved.",
        None,
        serde_json::json!({ "sections": sections }),
    ))
}

pub async fn create_section(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, project_id)): Path<(String, String)>,
    Json(body): Json<CreateSectionRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let section = svc::create_section(
        db,
        &ctx,
        &workspace_id,
        &project_id,
        CreateSectionInput {
            name: body.name,
            list_group_id: body.list_group_id,
            visibility: body.visibility,
            position: body.position,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "section_created",
        "Section created.",
        None,
        serde_json::json!({ "section": section }),
    ))
}

pub async fn update_section(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, project_id, section_id)): Path<(String, String, String)>,
    Json(body): Json<UpdateSectionRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let section = svc::update_section(
        db,
        &ctx,
        &workspace_id,
        &project_id,
        &section_id,
        UpdateSectionInput {
            name: body.name,
            visibility: body.visibility,
            position: body.position,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "section_updated",
        "Section updated.",
        None,
        serde_json::json!({ "section": section }),
    ))
}

pub async fn delete_section(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, project_id, section_id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_section(db, &ctx, &workspace_id, &project_id, &section_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "section_deleted",
        "Section deleted.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_workflow_flags(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let flags = svc::list_workflow_flags(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workflow_flags_listed",
        "Workflow flags retrieved.",
        None,
        serde_json::json!({ "workflow_flags": flags }),
    ))
}

pub async fn create_workflow_flag(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateWorkflowFlagRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let flag = svc::create_workflow_flag(
        db,
        &ctx,
        &workspace_id,
        CreateWorkflowFlagInput {
            name: body.name,
            bound_status: body.bound_status,
            position: body.position,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "workflow_flag_created",
        "Workflow flag created.",
        None,
        serde_json::json!({ "workflow_flag": flag }),
    ))
}

pub async fn update_workflow_flag(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, flag_id)): Path<(String, String)>,
    Json(body): Json<UpdateWorkflowFlagRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let flag = svc::update_workflow_flag(
        db,
        &ctx,
        &workspace_id,
        &flag_id,
        UpdateWorkflowFlagInput {
            name: body.name,
            bound_status: body.bound_status,
            position: body.position,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workflow_flag_updated",
        "Workflow flag updated.",
        None,
        serde_json::json!({ "workflow_flag": flag }),
    ))
}

pub async fn delete_workflow_flag(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, flag_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_workflow_flag(db, &ctx, &workspace_id, &flag_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "workflow_flag_deleted",
        "Workflow flag deleted.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_tags(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let tags = svc::list_tags(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "tags_listed",
        "Tags retrieved.",
        None,
        serde_json::json!({ "tags": tags }),
    ))
}

pub async fn create_tag(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateTagRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let tag = svc::create_tag(db, &ctx, &workspace_id, body.name).await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "tag_created",
        "Tag created.",
        None,
        serde_json::json!({ "tag": tag }),
    ))
}

pub async fn delete_tag(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, tag_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_tag(db, &ctx, &workspace_id, &tag_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "tag_deleted",
        "Tag deleted.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn list_task_tags(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let tags = svc::list_task_tags(db, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_tags_listed",
        "Task tags retrieved.",
        None,
        serde_json::json!({ "tags": tags }),
    ))
}

pub async fn attach_task_tag(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<AttachTaskTagRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let tag = svc::attach_task_tag(
        db,
        state.cache_store(),
        &ctx,
        &task_id,
        body.tag_id,
        body.name,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "task_tag_attached",
        "Tag attached to task.",
        None,
        serde_json::json!({ "tag": tag }),
    ))
}

pub async fn detach_task_tag(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((task_id, tag_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::detach_task_tag(db, state.cache_store(), &ctx, &task_id, &tag_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_tag_detached",
        "Tag detached from task.",
        None,
        serde_json::json!({ "deleted": true }),
    ))
}

pub async fn get_custom_fields(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let schema = svc::get_custom_field_schema(db, state.cache_store(), &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "custom_field_schema_retrieved",
        "Workspace custom field schema retrieved.",
        None,
        serde_json::json!({ "schema": schema }),
    ))
}

pub async fn publish_custom_fields(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<PublishCustomFieldsRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let schema = svc::publish_custom_field_schema(
        db,
        state.cache_store(),
        &ctx,
        &workspace_id,
        body.description,
        body.fields,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "custom_field_schema_published",
        "Workspace custom field schema published.",
        None,
        serde_json::json!({ "schema": schema }),
    ))
}
