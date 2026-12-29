//! HTTP handlers for task CRUD, multi-level subtasks, smart views, and thin list projections.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::{
        models::{
            auth::Actor,
            tasks::{ChecklistItem, parse_actor_type},
        },
        services::tasks::{
            self as svc, CreateTaskInput, ListTasksParams, PromoteTaskInput, UpdateTaskInput,
            UpdateTaskVisibilityInput,
        },
    },
    presentation::api::{AppState, auth::AuthContext},
};

#[derive(Debug, Deserialize)]
pub struct CreateTaskRequest {
    pub title: String,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub task_kind: Option<String>,
    pub status: Option<String>,
    pub workflow_flag_id: Option<String>,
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
    pub custom_fields: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTaskRequest {
    pub workspace_id: Option<String>,
    pub title: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub project_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub list_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub parent_task_id: Option<Option<String>>,
    pub task_kind: Option<String>,
    pub status: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub workflow_flag_id: Option<Option<String>>,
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
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub custom_fields: Option<Option<Value>>,
    pub revision: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct TaskListQuery {
    pub view: Option<String>,
    pub date: Option<String>,
    #[serde(default)]
    pub include_suggestions: bool,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub task_kind: Option<String>,
    pub status: Option<String>,
    pub workflow_flag_id: Option<String>,
    pub tag_id: Option<String>,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, Default)]
pub struct PromoteTaskRequest {
    pub target_kind: Option<String>,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub workflow_flag_id: Option<String>,
    pub custom_fields: Option<Value>,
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
            project_id: body.project_id,
            list_id: body.list_id,
            parent_task_id: body.parent_task_id,
            task_kind: body.task_kind,
            status: body.status,
            workflow_flag_id: body.workflow_flag_id,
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
            custom_fields: body.custom_fields,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &detail.summary.workspace_id,
        "task.created",
        "task",
        &detail.summary.id,
        format!("Created task '{}'", detail.summary.title),
        Some(serde_json::json!({
            "title": detail.summary.title,
            "status": detail.summary.status,
            "task_kind": detail.summary.task_kind,
        })),
    );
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
            project_id: query.project_id,
            list_id: query.list_id,
            parent_task_id: query.parent_task_id,
            task_kind: query.task_kind,
            status: query.status,
            workflow_flag_id: query.workflow_flag_id,
            tag_id: query.tag_id,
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
            project_id: query.project_id,
            list_id: query.list_id,
            parent_task_id: query.parent_task_id,
            task_kind: query.task_kind,
            status: query.status,
            workflow_flag_id: query.workflow_flag_id,
            tag_id: query.tag_id,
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
            workspace_id: body.workspace_id,
            title: body.title,
            project_id: body.project_id,
            list_id: body.list_id,
            parent_task_id: body.parent_task_id,
            task_kind: body.task_kind,
            status: body.status,
            workflow_flag_id: body.workflow_flag_id,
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
            custom_fields: body.custom_fields,
            revision: body.revision,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &detail.summary.workspace_id,
        "task.updated",
        "task",
        &detail.summary.id,
        format!("Updated task '{}'", detail.summary.title),
        Some(serde_json::json!({
            "status": detail.summary.status,
            "revision": detail.summary.revision,
        })),
    );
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
    let workspace_id = svc::delete_task(db, docs, state.cache_store(), &ctx, &task_id).await?;
    state.emit_resource_event(
        &ctx,
        &workspace_id,
        "task.deleted",
        "task",
        &task_id,
        format!("Deleted task {task_id}"),
        None,
    );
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

pub async fn promote_workspace_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, task_id)): Path<(String, String)>,
    body: Option<Json<PromoteTaskRequest>>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let detail = svc::promote_task(
        db,
        docs,
        state.cache_store(),
        &ctx,
        Some(&workspace_id),
        &task_id,
        PromoteTaskInput {
            target_kind: req.target_kind,
            project_id: req.project_id,
            list_id: req.list_id,
            workflow_flag_id: req.workflow_flag_id,
            custom_fields: req.custom_fields,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &detail.summary.workspace_id,
        "task.promoted",
        "task",
        &detail.summary.id,
        format!(
            "Updated mode of task '{}' to {}",
            detail.summary.title, detail.summary.task_kind
        ),
        Some(serde_json::json!({
            "task_kind": detail.summary.task_kind,
            "task_key": detail.summary.task_key,
        })),
    );
    Ok(json_envelope(
        StatusCode::OK,
        "task_promoted",
        "Task mode updated.",
        None,
        serde_json::json!({ "task": detail }),
    ))
}

pub async fn promote_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(task_id): Path<String>,
    body: Option<Json<PromoteTaskRequest>>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let detail = svc::promote_task(
        db,
        docs,
        state.cache_store(),
        &ctx,
        None,
        &task_id,
        PromoteTaskInput {
            target_kind: req.target_kind,
            project_id: req.project_id,
            list_id: req.list_id,
            workflow_flag_id: req.workflow_flag_id,
            custom_fields: req.custom_fields,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &detail.summary.workspace_id,
        "task.promoted",
        "task",
        &detail.summary.id,
        format!(
            "Updated mode of task '{}' to {}",
            detail.summary.title, detail.summary.task_kind
        ),
        Some(serde_json::json!({
            "task_kind": detail.summary.task_kind,
            "task_key": detail.summary.task_key,
        })),
    );
    Ok(json_envelope(
        StatusCode::OK,
        "task_promoted",
        "Task mode updated.",
        None,
        serde_json::json!({ "task": detail }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct TaskSearchQuery {
    pub q: Option<String>,
    pub workspace_id: Option<String>,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub status: Option<String>,
    #[serde(default)]
    pub open_only: bool,
    pub exclude_task_id: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

pub async fn search_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Query(query): Query<TaskSearchQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let page = crate::domain::services::drafts::search_tasks(
        db,
        &ctx,
        crate::domain::services::drafts::SearchTasksParams {
            q: query.q,
            workspace_id: query.workspace_id,
            project_id: query.project_id,
            list_id: query.list_id,
            status: query.status,
            open_only: query.open_only,
            exclude_task_id: query.exclude_task_id,
            cursor: query.cursor,
            limit: query.limit,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "tasks_searched",
        "Task search results retrieved.",
        None,
        page,
    ))
}
