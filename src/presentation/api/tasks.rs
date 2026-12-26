//! HTTP handlers for task CRUD, multi-level subtasks, smart views, and thin list projections.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use serde::{Deserialize, Deserializer};

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::{
        models::{
            auth::Actor,
            tasks::{ChecklistItem, parse_actor_type},
        },
        services::tasks::{
            self as svc, CreateTaskInput, ListTasksParams, UpdateTaskInput,
            UpdateTaskVisibilityInput,
        },
    },
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CreateTaskRequest {
    pub title: String,
    pub list_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub status: Option<String>,
    pub priority: Option<i32>,
    pub is_important: Option<bool>,
    pub my_day_date: Option<String>,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub position: Option<i64>,
    pub description: Option<String>,
    #[serde(alias = "checklist_items")]
    pub checklist: Option<Vec<ChecklistItem>>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTaskRequest {
    pub title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub list_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub parent_task_id: Option<Option<String>>,
    pub status: Option<String>,
    pub priority: Option<i32>,
    pub is_important: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub my_day_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub horizon: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub horizon_key: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub start_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub due_date: Option<Option<String>>,
    pub position: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub description: Option<Option<String>>,
    #[serde(alias = "checklist_items")]
    pub checklist: Option<Vec<ChecklistItem>>,
    pub revision: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct TaskListQuery {
    pub view: Option<String>,
    pub date: Option<String>,
    #[serde(default)]
    pub include_suggestions: bool,
    pub list_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub status: Option<String>,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct AssignTaskActorRequest {
    pub actor_type: Option<String>,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
}

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

pub async fn create_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateTaskRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let detail = svc::create_task(
        db,
        docs,
        state.cache_store(),
        &ctx,
        &workspace_id,
        CreateTaskInput {
            title: body.title,
            list_id: body.list_id,
            parent_task_id: body.parent_task_id,
            status: body.status,
            priority: body.priority,
            is_important: body.is_important,
            my_day_date: body.my_day_date,
            horizon: body.horizon,
            horizon_key: body.horizon_key,
            start_date: body.start_date,
            due_date: body.due_date,
            position: body.position,
            description: body.description,
            checklist: body.checklist,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "task_created",
        "Task created.",
        None,
        serde_json::json!({ "task": detail }),
    ))
}

pub async fn list_workspace_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<TaskListQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let page = svc::list_tasks(
        db,
        state.cache_store(),
        &ctx,
        ListTasksParams {
            workspace_id: Some(workspace_id),
            view: query.view,
            date: query.date,
            include_suggestions: query.include_suggestions,
            list_id: query.list_id,
            parent_task_id: query.parent_task_id,
            status: query.status,
            horizon: query.horizon,
            horizon_key: query.horizon_key,
            cursor: query.cursor,
            limit: query.limit,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "tasks_listed",
        "Tasks retrieved.",
        None,
        page,
    ))
}

pub async fn list_unified_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Query(query): Query<TaskListQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let page = svc::list_tasks(
        db,
        state.cache_store(),
        &ctx,
        ListTasksParams {
            workspace_id: None,
            view: query.view,
            date: query.date,
            include_suggestions: query.include_suggestions,
            list_id: query.list_id,
            parent_task_id: query.parent_task_id,
            status: query.status,
            horizon: query.horizon,
            horizon_key: query.horizon_key,
            cursor: query.cursor,
            limit: query.limit,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "tasks_listed",
        "Tasks retrieved.",
        None,
        page,
    ))
}

pub async fn get_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let detail = svc::get_task_detail(db, docs, &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_retrieved",
        "Task retrieved.",
        None,
        serde_json::json!({ "task": detail }),
    ))
}

pub async fn update_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<UpdateTaskRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let detail = svc::update_task(
        db,
        docs,
        state.cache_store(),
        &ctx,
        &task_id,
        UpdateTaskInput {
            title: body.title,
            list_id: body.list_id,
            parent_task_id: body.parent_task_id,
            status: body.status,
            priority: body.priority,
            is_important: body.is_important,
            my_day_date: body.my_day_date,
            horizon: body.horizon,
            horizon_key: body.horizon_key,
            start_date: body.start_date,
            due_date: body.due_date,
            position: body.position,
            description: body.description,
            checklist: body.checklist,
            revision: body.revision,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_updated",
        "Task updated.",
        None,
        serde_json::json!({ "task": detail }),
    ))
}

pub async fn delete_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    svc::delete_task(db, docs, state.cache_store(), &ctx, &task_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_deleted",
        "Task deleted.",
        None,
        serde_json::json!({ "task_id": task_id }),
    ))
}

pub async fn assign_task_actor(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<AssignTaskActorRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let actor_type_raw = body.actor_type.as_deref().unwrap_or("human");
    let actor_type = parse_actor_type(actor_type_raw).ok_or_else(|| AppError::Validation {
        text: "Field 'actor_type' must be human, agent, or app.".into(),
        details: Some(serde_json::json!({ "field": "actor_type" })),
    })?;
    let actor = Actor {
        actor_type,
        actor_id: body.actor_id,
        on_behalf_of_user_uuid_id: body.on_behalf_of_user_uuid_id,
    };
    svc::assign_task_actor(db, state.cache_store(), &ctx, &task_id, actor).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_assigned",
        "Task assignee added.",
        None,
        serde_json::json!({ "task_id": task_id }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct PublicPreviewQuery {
    pub include_description: Option<bool>,
    pub include_subtasks: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTaskVisibilityRequest {
    pub visibility: Option<String>,
    pub confirm_public: Option<bool>,
    pub public_include_description: Option<bool>,
    pub public_include_subtasks: Option<bool>,
}

pub async fn get_public_preview(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Query(query): Query<PublicPreviewQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let view = svc::get_public_preview(
        db,
        docs,
        &ctx,
        &task_id,
        query.include_description,
        query.include_subtasks,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "public_task_preview_retrieved",
        "Public task preview generated.",
        None,
        serde_json::json!({ "public_task": view }),
    ))
}

pub async fn update_task_visibility(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    Json(body): Json<UpdateTaskVisibilityRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let visibility_state = svc::update_task_visibility(
        db,
        docs,
        state.cache_store(),
        &ctx,
        &task_id,
        UpdateTaskVisibilityInput {
            visibility: body.visibility,
            confirm_public: body.confirm_public,
            public_include_description: body.public_include_description,
            public_include_subtasks: body.public_include_subtasks,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "task_visibility_updated",
        "Task visibility updated.",
        None,
        visibility_state,
    ))
}

pub async fn get_public_task(
    State(state): State<Arc<AppState>>,
    Path(public_share_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let view = svc::get_public_task(db, docs, &public_share_id).await?;
    let mut response = json_envelope(
        StatusCode::OK,
        "public_task_retrieved",
        "Public task retrieved.",
        None,
        serde_json::json!({ "public_task": view }),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}
