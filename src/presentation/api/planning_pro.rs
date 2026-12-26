//! HTTP handlers for Phase 5 Cycles, Milestones, Saved Views, and Workspace Webhooks.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::{
    core::{error::AppError, response::json_envelope},
    domain::services::planning_pro::{
        self as svc, CycleInput, CyclePatchInput, MilestoneInput, MilestonePatchInput,
        SavedViewInput, SavedViewPageParams, SavedViewPatchInput, WebhookInput, WebhookPatchInput,
    },
    presentation::api::{AppState, auth::AuthContext},
};

fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
pub struct CreateCycleRequest {
    pub name: String,
    pub description: Option<String>,
    pub project_id: Option<String>,
    pub start_date: String,
    pub end_date: String,
    pub state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateCycleRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub project_id: Option<Option<String>>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CycleFilterQuery {
    pub project_id: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AssignPlanningTasksRequest {
    pub task_id: Option<String>,
    #[serde(default)]
    pub task_ids: Vec<String>,
}

impl AssignPlanningTasksRequest {
    fn into_task_ids(mut self) -> Vec<String> {
        if let Some(tid) = self.task_id.take() {
            self.task_ids.insert(0, tid);
        }
        self.task_ids
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateMilestoneRequest {
    pub name: String,
    pub description: Option<String>,
    pub project_id: Option<String>,
    pub target_date: String,
    pub state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateMilestoneRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub project_id: Option<Option<String>>,
    pub target_date: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSavedViewRequest {
    pub name: String,
    pub project_id: Option<String>,
    pub view_type: String,
    pub spec: Value,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSavedViewRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub project_id: Option<Option<String>>,
    pub view_type: Option<String>,
    pub spec: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct SavedViewFilterQuery {
    pub project_id: Option<String>,
    pub view_type: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ExecuteSavedViewQuery {
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct CreateWebhookRequest {
    pub name: String,
    pub url: String,
    pub events: Vec<String>,
    pub signing_secret: Option<String>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateWebhookRequest {
    pub name: Option<String>,
    pub url: Option<String>,
    pub events: Option<Vec<String>>,
    pub is_active: Option<bool>,
}

// --- Cycles ---

pub async fn create_cycle(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateCycleRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let cycle = svc::create_cycle(
        db,
        state.cache_store(),
        &ctx,
        &workspace_id,
        CycleInput {
            name: body.name,
            description: body.description,
            project_id: body.project_id,
            start_date: body.start_date,
            end_date: body.end_date,
            state: body.state,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &cycle.workspace_id,
        "cycle.created",
        "cycle",
        &cycle.id,
        format!("Created cycle '{}'", cycle.name),
        Some(json!({ "name": cycle.name, "state": cycle.state })),
    );
    Ok(json_envelope(
        StatusCode::CREATED,
        "cycle_created",
        "Cycle created.",
        None,
        json!({ "cycle": cycle }),
    ))
}

pub async fn list_cycles(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<CycleFilterQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let cycles = svc::list_cycles(
        db,
        &ctx,
        &workspace_id,
        query.project_id.as_deref(),
        query.state.as_deref(),
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "cycles_listed",
        "Cycles retrieved.",
        None,
        json!({ "cycles": cycles }),
    ))
}

pub async fn get_cycle(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, cycle_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let cycle = svc::get_cycle(db, &ctx, &workspace_id, &cycle_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_retrieved",
        "Cycle retrieved.",
        None,
        json!({ "cycle": cycle }),
    ))
}

pub async fn update_cycle(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, cycle_id)): Path<(String, String)>,
    Json(body): Json<UpdateCycleRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let cycle = svc::update_cycle(
        db,
        state.cache_store(),
        &ctx,
        &workspace_id,
        &cycle_id,
        CyclePatchInput {
            name: body.name,
            description: body.description,
            project_id: body.project_id,
            start_date: body.start_date,
            end_date: body.end_date,
            state: body.state,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &cycle.workspace_id,
        "cycle.updated",
        "cycle",
        &cycle.id,
        format!("Updated cycle '{}'", cycle.name),
        Some(json!({ "name": cycle.name, "state": cycle.state })),
    );
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_updated",
        "Cycle updated.",
        None,
        json!({ "cycle": cycle }),
    ))
}

pub async fn delete_cycle(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, cycle_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_cycle(db, state.cache_store(), &ctx, &workspace_id, &cycle_id).await?;
    state.emit_resource_event(
        &ctx,
        &workspace_id,
        "cycle.deleted",
        "cycle",
        &cycle_id,
        format!("Deleted cycle {cycle_id}"),
        None,
    );
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_deleted",
        "Cycle deleted.",
        None,
        json!({ "cycle_id": cycle_id }),
    ))
}

pub async fn assign_workspace_cycle_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, cycle_id)): Path<(String, String)>,
    Json(body): Json<AssignPlanningTasksRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let cycle = svc::assign_tasks_to_cycle(
        db,
        state.cache_store(),
        &ctx,
        Some(&workspace_id),
        &cycle_id,
        body.into_task_ids(),
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_tasks_assigned",
        "Tasks assigned to cycle.",
        None,
        json!({ "cycle": cycle }),
    ))
}

pub async fn assign_cycle_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(cycle_id): Path<String>,
    Json(body): Json<AssignPlanningTasksRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let cycle = svc::assign_tasks_to_cycle(
        db,
        state.cache_store(),
        &ctx,
        None,
        &cycle_id,
        body.into_task_ids(),
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_tasks_assigned",
        "Tasks assigned to cycle.",
        None,
        json!({ "cycle": cycle }),
    ))
}

pub async fn remove_workspace_cycle_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, cycle_id, task_id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let cycle = svc::remove_task_from_cycle(
        db,
        state.cache_store(),
        &ctx,
        Some(&workspace_id),
        &cycle_id,
        &task_id,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_task_removed",
        "Task removed from cycle.",
        None,
        json!({ "cycle": cycle }),
    ))
}

pub async fn remove_cycle_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((cycle_id, task_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let cycle =
        svc::remove_task_from_cycle(db, state.cache_store(), &ctx, None, &cycle_id, &task_id)
            .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_task_removed",
        "Task removed from cycle.",
        None,
        json!({ "cycle": cycle }),
    ))
}

pub async fn list_workspace_cycle_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, cycle_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let tasks = svc::list_cycle_tasks(db, &ctx, Some(&workspace_id), &cycle_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_tasks_listed",
        "Cycle tasks retrieved.",
        None,
        json!({ "tasks": tasks }),
    ))
}

pub async fn list_cycle_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(cycle_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let tasks = svc::list_cycle_tasks(db, &ctx, None, &cycle_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "cycle_tasks_listed",
        "Cycle tasks retrieved.",
        None,
        json!({ "tasks": tasks }),
    ))
}

// --- Milestones ---

pub async fn create_milestone(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateMilestoneRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let milestone = svc::create_milestone(
        db,
        state.cache_store(),
        &ctx,
        &workspace_id,
        MilestoneInput {
            name: body.name,
            description: body.description,
            project_id: body.project_id,
            target_date: body.target_date,
            state: body.state,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &milestone.workspace_id,
        "milestone.created",
        "milestone",
        &milestone.id,
        format!("Created milestone '{}'", milestone.name),
        Some(json!({ "name": milestone.name, "state": milestone.state })),
    );
    Ok(json_envelope(
        StatusCode::CREATED,
        "milestone_created",
        "Milestone created.",
        None,
        json!({ "milestone": milestone }),
    ))
}

pub async fn list_milestones(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<CycleFilterQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let milestones = svc::list_milestones(
        db,
        &ctx,
        &workspace_id,
        query.project_id.as_deref(),
        query.state.as_deref(),
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "milestones_listed",
        "Milestones retrieved.",
        None,
        json!({ "milestones": milestones }),
    ))
}

pub async fn get_milestone(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, milestone_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let milestone = svc::get_milestone(db, &ctx, &workspace_id, &milestone_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_retrieved",
        "Milestone retrieved.",
        None,
        json!({ "milestone": milestone }),
    ))
}

pub async fn update_milestone(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, milestone_id)): Path<(String, String)>,
    Json(body): Json<UpdateMilestoneRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let milestone = svc::update_milestone(
        db,
        state.cache_store(),
        &ctx,
        &workspace_id,
        &milestone_id,
        MilestonePatchInput {
            name: body.name,
            description: body.description,
            project_id: body.project_id,
            target_date: body.target_date,
            state: body.state,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &milestone.workspace_id,
        "milestone.updated",
        "milestone",
        &milestone.id,
        format!("Updated milestone '{}'", milestone.name),
        Some(json!({ "name": milestone.name, "state": milestone.state })),
    );
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_updated",
        "Milestone updated.",
        None,
        json!({ "milestone": milestone }),
    ))
}

pub async fn delete_milestone(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, milestone_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_milestone(db, state.cache_store(), &ctx, &workspace_id, &milestone_id).await?;
    state.emit_resource_event(
        &ctx,
        &workspace_id,
        "milestone.deleted",
        "milestone",
        &milestone_id,
        format!("Deleted milestone {milestone_id}"),
        None,
    );
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_deleted",
        "Milestone deleted.",
        None,
        json!({ "milestone_id": milestone_id }),
    ))
}

pub async fn assign_workspace_milestone_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, milestone_id)): Path<(String, String)>,
    Json(body): Json<AssignPlanningTasksRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let milestone = svc::assign_tasks_to_milestone(
        db,
        state.cache_store(),
        &ctx,
        Some(&workspace_id),
        &milestone_id,
        body.into_task_ids(),
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_tasks_assigned",
        "Tasks assigned to milestone.",
        None,
        json!({ "milestone": milestone }),
    ))
}

pub async fn assign_milestone_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(milestone_id): Path<String>,
    Json(body): Json<AssignPlanningTasksRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let milestone = svc::assign_tasks_to_milestone(
        db,
        state.cache_store(),
        &ctx,
        None,
        &milestone_id,
        body.into_task_ids(),
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_tasks_assigned",
        "Tasks assigned to milestone.",
        None,
        json!({ "milestone": milestone }),
    ))
}

pub async fn remove_workspace_milestone_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, milestone_id, task_id)): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let milestone = svc::remove_task_from_milestone(
        db,
        state.cache_store(),
        &ctx,
        Some(&workspace_id),
        &milestone_id,
        &task_id,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_task_removed",
        "Task removed from milestone.",
        None,
        json!({ "milestone": milestone }),
    ))
}

pub async fn remove_milestone_task(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((milestone_id, task_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let milestone = svc::remove_task_from_milestone(
        db,
        state.cache_store(),
        &ctx,
        None,
        &milestone_id,
        &task_id,
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_task_removed",
        "Task removed from milestone.",
        None,
        json!({ "milestone": milestone }),
    ))
}

pub async fn list_workspace_milestone_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, milestone_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let tasks = svc::list_milestone_tasks(db, &ctx, Some(&workspace_id), &milestone_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_tasks_listed",
        "Milestone tasks retrieved.",
        None,
        json!({ "tasks": tasks }),
    ))
}

pub async fn list_milestone_tasks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(milestone_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let tasks = svc::list_milestone_tasks(db, &ctx, None, &milestone_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "milestone_tasks_listed",
        "Milestone tasks retrieved.",
        None,
        json!({ "tasks": tasks }),
    ))
}

// --- Saved Views ---

pub async fn create_saved_view(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateSavedViewRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let view = svc::create_saved_view(
        db,
        docs,
        state.cache_store(),
        &ctx,
        &workspace_id,
        SavedViewInput {
            name: body.name,
            project_id: body.project_id,
            view_type: body.view_type,
            spec: body.spec,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &view.header.workspace_id,
        "saved_view.created",
        "saved_view",
        &view.header.id,
        format!("Created saved view '{}'", view.header.name),
        Some(json!({ "view_type": view.header.view_type })),
    );
    Ok(json_envelope(
        StatusCode::CREATED,
        "saved_view_created",
        "Saved view created.",
        None,
        json!({ "view": view }),
    ))
}

pub async fn list_saved_views(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Query(query): Query<SavedViewFilterQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let views = svc::list_saved_views(
        db,
        &ctx,
        &workspace_id,
        query.project_id.as_deref(),
        query.view_type.as_deref(),
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "saved_views_listed",
        "Saved views retrieved.",
        None,
        json!({ "views": views }),
    ))
}

pub async fn get_saved_view(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, view_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let view = svc::get_saved_view(db, docs, &ctx, &workspace_id, &view_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "saved_view_retrieved",
        "Saved view retrieved.",
        None,
        json!({ "view": view }),
    ))
}

pub async fn update_saved_view(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, view_id)): Path<(String, String)>,
    Json(body): Json<UpdateSavedViewRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let view = svc::update_saved_view(
        db,
        docs,
        state.cache_store(),
        &ctx,
        &workspace_id,
        &view_id,
        SavedViewPatchInput {
            name: body.name,
            project_id: body.project_id,
            view_type: body.view_type,
            spec: body.spec,
        },
    )
    .await?;
    state.emit_resource_event(
        &ctx,
        &view.header.workspace_id,
        "saved_view.updated",
        "saved_view",
        &view.header.id,
        format!("Updated saved view '{}'", view.header.name),
        None,
    );
    Ok(json_envelope(
        StatusCode::OK,
        "saved_view_updated",
        "Saved view updated.",
        None,
        json!({ "view": view }),
    ))
}

pub async fn delete_saved_view(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, view_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    svc::delete_saved_view(db, docs, state.cache_store(), &ctx, &workspace_id, &view_id).await?;
    state.emit_resource_event(
        &ctx,
        &workspace_id,
        "saved_view.deleted",
        "saved_view",
        &view_id,
        format!("Deleted saved view {view_id}"),
        None,
    );
    Ok(json_envelope(
        StatusCode::OK,
        "saved_view_deleted",
        "Saved view deleted.",
        None,
        json!({ "view_id": view_id }),
    ))
}

pub async fn execute_saved_view(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, view_id)): Path<(String, String)>,
    Query(query): Query<ExecuteSavedViewQuery>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let docs = state.require_docs()?;
    let result = svc::execute_saved_view(
        db,
        docs,
        state.cache_store(),
        &ctx,
        &workspace_id,
        &view_id,
        SavedViewPageParams {
            cursor: query.cursor.as_deref(),
            limit: query.limit,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "saved_view_executed",
        "Saved view executed.",
        None,
        json!({ "result": result }),
    ))
}

// --- Webhooks ---

pub async fn create_webhook(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
    Json(body): Json<CreateWebhookRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let created = svc::create_webhook(
        db,
        &ctx,
        &workspace_id,
        WebhookInput {
            name: body.name,
            url: body.url,
            events: body.events,
            signing_secret: body.signing_secret,
            is_active: body.is_active,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "webhook_created",
        "Workspace webhook created.",
        None,
        json!(created),
    ))
}

pub async fn list_webhooks(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path(workspace_id): Path<String>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let webhooks = svc::list_webhooks(db, &ctx, &workspace_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "webhooks_listed",
        "Workspace webhooks retrieved.",
        None,
        json!({ "webhooks": webhooks }),
    ))
}

pub async fn update_webhook(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, webhook_id)): Path<(String, String)>,
    Json(body): Json<UpdateWebhookRequest>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let webhook = svc::update_webhook(
        db,
        &ctx,
        &workspace_id,
        &webhook_id,
        WebhookPatchInput {
            name: body.name,
            url: body.url,
            events: body.events,
            is_active: body.is_active,
        },
    )
    .await?;
    Ok(json_envelope(
        StatusCode::OK,
        "webhook_updated",
        "Workspace webhook updated.",
        None,
        json!({ "webhook": webhook }),
    ))
}

pub async fn delete_webhook(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, webhook_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    svc::delete_webhook(db, &ctx, &workspace_id, &webhook_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "webhook_deleted",
        "Workspace webhook deleted.",
        None,
        json!({ "webhook_id": webhook_id }),
    ))
}

pub async fn list_webhook_deliveries(
    AuthContext(ctx): AuthContext,
    State(state): State<Arc<AppState>>,
    Path((workspace_id, webhook_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let deliveries = svc::list_webhook_deliveries(db, &ctx, &workspace_id, &webhook_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "webhook_deliveries_listed",
        "Webhook delivery records retrieved.",
        None,
        json!({ "deliveries": deliveries }),
    ))
}
