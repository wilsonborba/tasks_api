//! Phase 5 planning services: Cycles (Sprints), Milestones (Modules), Saved Views with
//! schema validation and Redis-cached execution, and workspace webhook management.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    core::{error::AppError, logs},
    dal::{
        data::schemas::SYSTEM_SCOPE_ID,
        local::{
            collaboration as collab_dal,
            db::Db,
            lists as lists_dal,
            planning_pro::{
                self as dal, NewCycleRow, NewMilestoneRow, NewSavedViewRow, NewWebhookRow,
                SavedViewQueryParams, UpdateCycleRow, UpdateMilestoneRow, UpdateSavedViewRow,
            },
            schemas, structured as structured_dal, tasks as tasks_dal,
        },
        remote::{
            couchdb::{DocumentStore, save_validated_document},
            redis_cache::CacheStore,
        },
    },
    domain::{
        models::{
            auth::{ActorType, RequestContext},
            planning_pro::{
                BoardColumn, CYCLE_STATES, CalendarBucket, CreatedWorkspaceWebhook, Cycle,
                MILESTONE_STATES, Milestone, SAVED_VIEW_DATE_FIELDS, SAVED_VIEW_GROUP_FIELDS,
                SAVED_VIEW_SORT_FIELDS, SAVED_VIEW_SORT_ORDERS, SAVED_VIEW_TYPES, SavedViewDetail,
                SavedViewExecution, SavedViewHeader, SavedViewSpec, TimelineItem,
                WebhookDeliveryRecord, WorkspaceWebhookView,
            },
            tasks::{TASK_HORIZONS, TASK_KINDS, TASK_STATUSES, TaskSummary},
        },
        services::{
            guardrail::{schema_not_found_422, validate_payload_or_422},
            policy::AccessAction,
            tasks::{TASK_LIST_CACHE_TTL_SECS, invalidate_task_caches},
            workspaces::{load_authorized_workspace, require_admin_or_owner},
        },
    },
};

pub const SAVED_VIEW_SCHEMA_NAME: &str = "saved_view_payload";

fn validate_non_empty(field: &str, raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation {
            text: format!("Field '{field}' must not be empty."),
            details: Some(json!({ "field": field })),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_iso_date(field: &str, raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").map_err(|_| AppError::Validation {
        text: format!("Field '{field}' must use YYYY-MM-DD date format."),
        details: Some(json!({ "field": field })),
    })?;
    Ok(trimmed.to_owned())
}

fn validate_enum(field: &str, raw: &str, allowed: &[&str]) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if !allowed.contains(&trimmed) {
        return Err(AppError::Validation {
            text: format!("Field '{field}' must be one of: {}.", allowed.join(", ")),
            details: Some(json!({ "field": field })),
        });
    }
    Ok(trimmed.to_owned())
}

fn ensure_not_agent(ctx: &RequestContext) -> Result<(), AppError> {
    if ctx.actor.actor_type == ActorType::Agent {
        return Err(AppError::Forbidden(
            "Workspace agents cannot manage workspace webhooks.".into(),
        ));
    }
    Ok(())
}

async fn validate_optional_project(
    db: &Db,
    workspace_id: &str,
    project_id: Option<&str>,
) -> Result<Option<String>, AppError> {
    let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if structured_dal::get_project(db, workspace_id, pid)
        .await?
        .is_none()
    {
        return Err(AppError::Validation {
            text: "Project does not belong to this workspace.".into(),
            details: Some(json!({ "field": "project_id" })),
        });
    }
    Ok(Some(pid.to_owned()))
}

// --- Cycles (Sprints) ---

pub struct CycleInput {
    pub name: String,
    pub description: Option<String>,
    pub project_id: Option<String>,
    pub start_date: String,
    pub end_date: String,
    pub state: Option<String>,
}

pub struct CyclePatchInput {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub project_id: Option<Option<String>>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub state: Option<String>,
}

pub async fn create_cycle(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    input: CycleInput,
) -> Result<Cycle, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let name = validate_non_empty("name", &input.name)?;
    let start_date = validate_iso_date("start_date", &input.start_date)?;
    let end_date = validate_iso_date("end_date", &input.end_date)?;
    if end_date < start_date {
        return Err(AppError::Validation {
            text: "Field 'end_date' must be on or after 'start_date'.".into(),
            details: Some(json!({ "field": "end_date" })),
        });
    }
    let state = match input.state.as_deref() {
        Some(raw) => validate_enum("state", raw, CYCLE_STATES)?,
        None => "planned".to_owned(),
    };
    let project_id = validate_optional_project(db, &ws.id, input.project_id.as_deref()).await?;

    let row = NewCycleRow {
        id: Uuid::new_v4().hyphenated().to_string(),
        workspace_id: ws.id.clone(),
        project_id,
        name,
        description: input
            .description
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty()),
        start_date,
        end_date,
        state,
    };
    let cycle = dal::create_cycle(db, &row).await?;
    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "cycle_created",
        &format!("Created cycle '{}'", cycle.name),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(cycle)
}

pub async fn list_cycles(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: Option<&str>,
    state: Option<&str>,
) -> Result<Vec<Cycle>, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    if let Some(st) = state {
        validate_enum("state", st, CYCLE_STATES)?;
    }
    dal::list_cycles(db, &ws.id, project_id, state).await
}

pub async fn get_cycle(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    cycle_id: &str,
) -> Result<Cycle, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    dal::get_cycle(db, &ws.id, cycle_id)
        .await?
        .ok_or_else(|| AppError::not_found("Cycle was not found."))
}

pub async fn update_cycle(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    cycle_id: &str,
    patch: CyclePatchInput,
) -> Result<Cycle, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = dal::get_cycle(db, &ws.id, cycle_id)
        .await?
        .ok_or_else(|| AppError::not_found("Cycle was not found."))?;

    let name = match patch.name {
        Some(n) => validate_non_empty("name", &n)?,
        None => existing.name,
    };
    let description = match patch.description {
        Some(opt_desc) => opt_desc
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty()),
        None => existing.description,
    };
    let project_id = match patch.project_id {
        Some(opt_pid) => validate_optional_project(db, &ws.id, opt_pid.as_deref()).await?,
        None => existing.project_id,
    };
    let start_date = match patch.start_date {
        Some(s) => validate_iso_date("start_date", &s)?,
        None => existing.start_date,
    };
    let end_date = match patch.end_date {
        Some(e) => validate_iso_date("end_date", &e)?,
        None => existing.end_date,
    };
    if end_date < start_date {
        return Err(AppError::Validation {
            text: "Field 'end_date' must be on or after 'start_date'.".into(),
            details: Some(json!({ "field": "end_date" })),
        });
    }
    let state = match patch.state.as_deref() {
        Some(raw) => validate_enum("state", raw, CYCLE_STATES)?,
        None => existing.state,
    };

    let updated = dal::update_cycle(
        db,
        &UpdateCycleRow {
            id: cycle_id.to_owned(),
            workspace_id: ws.id.clone(),
            project_id,
            name,
            description,
            start_date,
            end_date,
            state,
        },
    )
    .await?
    .ok_or_else(|| AppError::not_found("Cycle was not found."))?;

    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "cycle_updated",
        &format!("Updated cycle '{}'", updated.name),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(updated)
}

pub async fn delete_cycle(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    cycle_id: &str,
) -> Result<(), AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if !dal::delete_cycle(db, &ws.id, cycle_id).await? {
        return Err(AppError::not_found("Cycle was not found."));
    }
    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "cycle_deleted",
        &format!("Deleted cycle {cycle_id}"),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(())
}

async fn resolve_cycle_with_auth(
    db: &Db,
    ctx: &RequestContext,
    workspace_scope: Option<&str>,
    cycle_id: &str,
    action: AccessAction,
) -> Result<(String, String, Cycle), AppError> {
    let cycle = dal::get_cycle_by_id(db, cycle_id)
        .await?
        .ok_or_else(|| AppError::not_found("Cycle was not found."))?;
    if let Some(ws_id) = workspace_scope
        && cycle.workspace_id != ws_id
    {
        return Err(AppError::not_found(
            "Cycle was not found in this workspace.",
        ));
    }
    let (ws, _) = load_authorized_workspace(db, ctx, &cycle.workspace_id, action).await?;
    Ok((ws.id, ws.owner_app_id, cycle))
}

pub async fn assign_tasks_to_cycle(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_scope: Option<&str>,
    cycle_id: &str,
    task_ids: Vec<String>,
) -> Result<Cycle, AppError> {
    let (ws_id, owner_app_id, _) =
        resolve_cycle_with_auth(db, ctx, workspace_scope, cycle_id, AccessAction::Write).await?;
    if task_ids.is_empty() {
        return Err(AppError::Validation {
            text: "At least one task_id is required.".into(),
            details: Some(json!({ "field": "task_id" })),
        });
    }
    for tid in &task_ids {
        let task = tasks_dal::get_task(db, tid)
            .await?
            .ok_or_else(|| AppError::not_found("Task was not found."))?;
        if task.workspace_id != ws_id {
            return Err(AppError::Validation {
                text: "Cannot add task from another workspace into this cycle.".into(),
                details: Some(json!({ "field": "task_id" })),
            });
        }
        dal::assign_task_to_cycle(db, cycle_id, tid).await?;
    }
    let _ = collab_dal::record_activity(
        db,
        &ws_id,
        None,
        "cycle_tasks_assigned",
        &format!("Added {} task(s) to cycle {cycle_id}", task_ids.len()),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws_id, &owner_app_id).await;
    dal::get_cycle(db, &ws_id, cycle_id)
        .await?
        .ok_or_else(|| AppError::not_found("Cycle was not found."))
}

pub async fn remove_task_from_cycle(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_scope: Option<&str>,
    cycle_id: &str,
    task_id: &str,
) -> Result<Cycle, AppError> {
    let (ws_id, owner_app_id, _) =
        resolve_cycle_with_auth(db, ctx, workspace_scope, cycle_id, AccessAction::Write).await?;
    if !dal::remove_task_from_cycle(db, cycle_id, task_id).await? {
        return Err(AppError::not_found("Task is not assigned to this cycle."));
    }
    invalidate_task_caches(cache, &ws_id, &owner_app_id).await;
    dal::get_cycle(db, &ws_id, cycle_id)
        .await?
        .ok_or_else(|| AppError::not_found("Cycle was not found."))
}

pub async fn list_cycle_tasks(
    db: &Db,
    ctx: &RequestContext,
    workspace_scope: Option<&str>,
    cycle_id: &str,
) -> Result<Vec<TaskSummary>, AppError> {
    let _ = resolve_cycle_with_auth(db, ctx, workspace_scope, cycle_id, AccessAction::Read).await?;
    dal::list_cycle_tasks(db, cycle_id).await
}

// --- Milestones (Modules) ---

pub struct MilestoneInput {
    pub name: String,
    pub description: Option<String>,
    pub project_id: Option<String>,
    pub target_date: String,
    pub state: Option<String>,
}

pub struct MilestonePatchInput {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    pub project_id: Option<Option<String>>,
    pub target_date: Option<String>,
    pub state: Option<String>,
}

pub async fn create_milestone(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    input: MilestoneInput,
) -> Result<Milestone, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let name = validate_non_empty("name", &input.name)?;
    let target_date = validate_iso_date("target_date", &input.target_date)?;
    let state = match input.state.as_deref() {
        Some(raw) => validate_enum("state", raw, MILESTONE_STATES)?,
        None => "open".to_owned(),
    };
    let project_id = validate_optional_project(db, &ws.id, input.project_id.as_deref()).await?;

    let milestone = dal::create_milestone(
        db,
        &NewMilestoneRow {
            id: Uuid::new_v4().hyphenated().to_string(),
            workspace_id: ws.id.clone(),
            project_id,
            name,
            description: input
                .description
                .map(|d| d.trim().to_owned())
                .filter(|d| !d.is_empty()),
            target_date,
            state,
        },
    )
    .await?;
    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "milestone_created",
        &format!("Created milestone '{}'", milestone.name),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(milestone)
}

pub async fn list_milestones(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: Option<&str>,
    state: Option<&str>,
) -> Result<Vec<Milestone>, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    if let Some(st) = state {
        validate_enum("state", st, MILESTONE_STATES)?;
    }
    dal::list_milestones(db, &ws.id, project_id, state).await
}

pub async fn get_milestone(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    milestone_id: &str,
) -> Result<Milestone, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    dal::get_milestone(db, &ws.id, milestone_id)
        .await?
        .ok_or_else(|| AppError::not_found("Milestone was not found."))
}

pub async fn update_milestone(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    milestone_id: &str,
    patch: MilestonePatchInput,
) -> Result<Milestone, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = dal::get_milestone(db, &ws.id, milestone_id)
        .await?
        .ok_or_else(|| AppError::not_found("Milestone was not found."))?;

    let name = match patch.name {
        Some(n) => validate_non_empty("name", &n)?,
        None => existing.name,
    };
    let description = match patch.description {
        Some(opt_desc) => opt_desc
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty()),
        None => existing.description,
    };
    let project_id = match patch.project_id {
        Some(opt_pid) => validate_optional_project(db, &ws.id, opt_pid.as_deref()).await?,
        None => existing.project_id,
    };
    let target_date = match patch.target_date {
        Some(d) => validate_iso_date("target_date", &d)?,
        None => existing.target_date,
    };
    let state = match patch.state.as_deref() {
        Some(raw) => validate_enum("state", raw, MILESTONE_STATES)?,
        None => existing.state,
    };

    let updated = dal::update_milestone(
        db,
        &UpdateMilestoneRow {
            id: milestone_id.to_owned(),
            workspace_id: ws.id.clone(),
            project_id,
            name,
            description,
            target_date,
            state,
        },
    )
    .await?
    .ok_or_else(|| AppError::not_found("Milestone was not found."))?;

    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "milestone_updated",
        &format!("Updated milestone '{}'", updated.name),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(updated)
}

pub async fn delete_milestone(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    milestone_id: &str,
) -> Result<(), AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if !dal::delete_milestone(db, &ws.id, milestone_id).await? {
        return Err(AppError::not_found("Milestone was not found."));
    }
    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "milestone_deleted",
        &format!("Deleted milestone {milestone_id}"),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(())
}

async fn resolve_milestone_with_auth(
    db: &Db,
    ctx: &RequestContext,
    workspace_scope: Option<&str>,
    milestone_id: &str,
    action: AccessAction,
) -> Result<(String, String, Milestone), AppError> {
    let milestone = dal::get_milestone_by_id(db, milestone_id)
        .await?
        .ok_or_else(|| AppError::not_found("Milestone was not found."))?;
    if let Some(ws_id) = workspace_scope
        && milestone.workspace_id != ws_id
    {
        return Err(AppError::not_found(
            "Milestone was not found in this workspace.",
        ));
    }
    let (ws, _) = load_authorized_workspace(db, ctx, &milestone.workspace_id, action).await?;
    Ok((ws.id, ws.owner_app_id, milestone))
}

pub async fn assign_tasks_to_milestone(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_scope: Option<&str>,
    milestone_id: &str,
    task_ids: Vec<String>,
) -> Result<Milestone, AppError> {
    let (ws_id, owner_app_id, _) =
        resolve_milestone_with_auth(db, ctx, workspace_scope, milestone_id, AccessAction::Write)
            .await?;
    if task_ids.is_empty() {
        return Err(AppError::Validation {
            text: "At least one task_id is required.".into(),
            details: Some(json!({ "field": "task_id" })),
        });
    }
    for tid in &task_ids {
        let task = tasks_dal::get_task(db, tid)
            .await?
            .ok_or_else(|| AppError::not_found("Task was not found."))?;
        if task.workspace_id != ws_id {
            return Err(AppError::Validation {
                text: "Cannot add task from another workspace into this milestone.".into(),
                details: Some(json!({ "field": "task_id" })),
            });
        }
        dal::assign_task_to_milestone(db, milestone_id, tid).await?;
    }
    let _ = collab_dal::record_activity(
        db,
        &ws_id,
        None,
        "milestone_tasks_assigned",
        &format!(
            "Added {} task(s) to milestone {milestone_id}",
            task_ids.len()
        ),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws_id, &owner_app_id).await;
    dal::get_milestone(db, &ws_id, milestone_id)
        .await?
        .ok_or_else(|| AppError::not_found("Milestone was not found."))
}

pub async fn remove_task_from_milestone(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_scope: Option<&str>,
    milestone_id: &str,
    task_id: &str,
) -> Result<Milestone, AppError> {
    let (ws_id, owner_app_id, _) =
        resolve_milestone_with_auth(db, ctx, workspace_scope, milestone_id, AccessAction::Write)
            .await?;
    if !dal::remove_task_from_milestone(db, milestone_id, task_id).await? {
        return Err(AppError::not_found(
            "Task is not assigned to this milestone.",
        ));
    }
    invalidate_task_caches(cache, &ws_id, &owner_app_id).await;
    dal::get_milestone(db, &ws_id, milestone_id)
        .await?
        .ok_or_else(|| AppError::not_found("Milestone was not found."))
}

pub async fn list_milestone_tasks(
    db: &Db,
    ctx: &RequestContext,
    workspace_scope: Option<&str>,
    milestone_id: &str,
) -> Result<Vec<TaskSummary>, AppError> {
    let _ = resolve_milestone_with_auth(db, ctx, workspace_scope, milestone_id, AccessAction::Read)
        .await?;
    dal::list_milestone_tasks(db, milestone_id).await
}

// --- Saved Views ---

pub struct SavedViewInput {
    pub name: String,
    pub project_id: Option<String>,
    pub view_type: String,
    pub spec: Value,
}

pub struct SavedViewPatchInput {
    pub name: Option<String>,
    pub project_id: Option<Option<String>>,
    pub view_type: Option<String>,
    pub spec: Option<Value>,
}

async fn validate_saved_view_semantics(
    db: &Db,
    workspace_id: &str,
    raw_spec: &Value,
) -> Result<SavedViewSpec, AppError> {
    if schemas::get_latest_published(db, SYSTEM_SCOPE_ID, SAVED_VIEW_SCHEMA_NAME)
        .await?
        .is_none()
    {
        schemas::seed_system_schemas(db).await?;
    }
    let schema = schemas::get_latest_published(db, SYSTEM_SCOPE_ID, SAVED_VIEW_SCHEMA_NAME)
        .await?
        .ok_or_else(|| schema_not_found_422(SYSTEM_SCOPE_ID, SAVED_VIEW_SCHEMA_NAME, None))?;
    validate_payload_or_422(&schema.fields, raw_spec)?;

    let parsed: SavedViewSpec =
        serde_json::from_value(raw_spec.clone()).map_err(|err| AppError::Validation {
            text: format!("Invalid saved view specification: {err}"),
            details: Some(json!({ "field": "spec" })),
        })?;

    if let Some(sb) = parsed.sort_by.as_deref() {
        validate_enum("spec.sort_by", sb, SAVED_VIEW_SORT_FIELDS)?;
    }
    if let Some(so) = parsed.sort_order.as_deref() {
        validate_enum("spec.sort_order", so, SAVED_VIEW_SORT_ORDERS)?;
    }
    if let Some(gb) = parsed.group_by.as_deref() {
        validate_enum("spec.group_by", gb, SAVED_VIEW_GROUP_FIELDS)?;
    }
    if let Some(df) = parsed.date_field.as_deref() {
        validate_enum("spec.date_field", df, SAVED_VIEW_DATE_FIELDS)?;
    }
    if let Some(ps) = parsed.page_size
        && !(1..=100).contains(&ps)
    {
        return Err(AppError::Validation {
            text: "Field 'spec.page_size' must be between 1 and 100.".into(),
            details: Some(json!({ "field": "spec.page_size" })),
        });
    }

    if let Some(filters) = &parsed.filters {
        if let Some(st) = filters.status.as_deref() {
            validate_enum("spec.filters.status", st, TASK_STATUSES)?;
        }
        if let Some(hz) = filters.horizon.as_deref() {
            validate_enum("spec.filters.horizon", hz, TASK_HORIZONS)?;
        }
        if let Some(tk) = filters.task_kind.as_deref() {
            validate_enum("spec.filters.task_kind", tk, TASK_KINDS)?;
        }
        if let Some(pid) = filters.project_id.as_deref()
            && structured_dal::get_project(db, workspace_id, pid)
                .await?
                .is_none()
        {
            return Err(AppError::Validation {
                text: "Filter project_id does not belong to this workspace.".into(),
                details: Some(json!({ "field": "spec.filters.project_id" })),
            });
        }
        if let Some(lid) = filters.list_id.as_deref()
            && lists_dal::get_list(db, workspace_id, lid).await?.is_none()
        {
            return Err(AppError::Validation {
                text: "Filter list_id does not belong to this workspace.".into(),
                details: Some(json!({ "field": "spec.filters.list_id" })),
            });
        }
        if let Some(cid) = filters.cycle_id.as_deref()
            && dal::get_cycle(db, workspace_id, cid).await?.is_none()
        {
            return Err(AppError::Validation {
                text: "Filter cycle_id does not belong to this workspace.".into(),
                details: Some(json!({ "field": "spec.filters.cycle_id" })),
            });
        }
        if let Some(mid) = filters.milestone_id.as_deref()
            && dal::get_milestone(db, workspace_id, mid).await?.is_none()
        {
            return Err(AppError::Validation {
                text: "Filter milestone_id does not belong to this workspace.".into(),
                details: Some(json!({ "field": "spec.filters.milestone_id" })),
            });
        }
    }

    Ok(parsed)
}

pub async fn create_saved_view(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    input: SavedViewInput,
) -> Result<SavedViewDetail, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let name = validate_non_empty("name", &input.name)?;
    let view_type = validate_enum("view_type", &input.view_type, SAVED_VIEW_TYPES)?;
    let project_id = validate_optional_project(db, &ws.id, input.project_id.as_deref()).await?;

    let _ = validate_saved_view_semantics(db, &ws.id, &input.spec).await?;

    let view_id = Uuid::new_v4().hyphenated().to_string();
    let doc_id = format!("saved_view:{view_id}:v1");

    let mut header_out: Option<SavedViewHeader> = None;
    let doc = save_validated_document(
        db,
        docs,
        SYSTEM_SCOPE_ID,
        SAVED_VIEW_SCHEMA_NAME,
        &doc_id,
        "saved_view_payload",
        input.spec,
        |stored| {
            let ws_id = ws.id.clone();
            let view_id = view_id.clone();
            let project_id = project_id.clone();
            let name = name.clone();
            let view_type = view_type.clone();
            let actor = ctx.actor.clone();
            let header_slot = &mut header_out;
            async move {
                let inserted = dal::insert_saved_view(
                    db,
                    &NewSavedViewRow {
                        id: view_id,
                        workspace_id: ws_id,
                        project_id,
                        name,
                        view_type,
                        couch_doc_id: stored.id,
                        schema_name: stored.schema_name,
                        schema_version: stored.schema_version,
                        actor,
                    },
                )
                .await?;
                *header_slot = Some(inserted);
                Ok(())
            }
        },
    )
    .await?;

    let header =
        header_out.ok_or_else(|| AppError::Internal("Saved view header missing.".into()))?;
    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "saved_view_created",
        &format!(
            "Created saved view '{}' ({})",
            header.name, header.view_type
        ),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;

    Ok(SavedViewDetail {
        header,
        spec: doc.payload,
    })
}

pub async fn list_saved_views(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: Option<&str>,
    view_type: Option<&str>,
) -> Result<Vec<SavedViewHeader>, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    if let Some(vt) = view_type {
        validate_enum("view_type", vt, SAVED_VIEW_TYPES)?;
    }
    dal::list_saved_views(db, &ws.id, project_id, view_type).await
}

pub async fn get_saved_view(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    workspace_id: &str,
    view_id: &str,
) -> Result<SavedViewDetail, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    let header = dal::get_saved_view(db, &ws.id, view_id)
        .await?
        .ok_or_else(|| AppError::not_found("Saved view was not found."))?;
    let spec = docs
        .get_doc(&header.couch_doc_id)
        .await?
        .map(|d| d.payload)
        .unwrap_or_else(|| json!({}));
    Ok(SavedViewDetail { header, spec })
}

pub async fn update_saved_view(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    view_id: &str,
    patch: SavedViewPatchInput,
) -> Result<SavedViewDetail, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = dal::get_saved_view(db, &ws.id, view_id)
        .await?
        .ok_or_else(|| AppError::not_found("Saved view was not found."))?;

    let name = match patch.name {
        Some(n) => validate_non_empty("name", &n)?,
        None => existing.name.clone(),
    };
    let view_type = match patch.view_type {
        Some(vt) => validate_enum("view_type", &vt, SAVED_VIEW_TYPES)?,
        None => existing.view_type.clone(),
    };
    let project_id = match patch.project_id {
        Some(opt_pid) => validate_optional_project(db, &ws.id, opt_pid.as_deref()).await?,
        None => existing.project_id.clone(),
    };

    let detail = if let Some(new_spec) = patch.spec {
        let _ = validate_saved_view_semantics(db, &ws.id, &new_spec).await?;
        let new_doc_id = format!("saved_view:{view_id}:v{}", Uuid::new_v4().simple());
        let old_doc_id = existing.couch_doc_id.clone();
        let mut header_out: Option<SavedViewHeader> = None;

        let doc = save_validated_document(
            db,
            docs,
            SYSTEM_SCOPE_ID,
            SAVED_VIEW_SCHEMA_NAME,
            &new_doc_id,
            "saved_view_payload",
            new_spec,
            |stored| {
                let ws_id = ws.id.clone();
                let view_id = view_id.to_owned();
                let project_id = project_id.clone();
                let name = name.clone();
                let view_type = view_type.clone();
                let header_slot = &mut header_out;
                async move {
                    let updated = dal::update_saved_view(
                        db,
                        &UpdateSavedViewRow {
                            id: view_id,
                            workspace_id: ws_id,
                            project_id,
                            name,
                            view_type,
                            couch_doc_id: stored.id,
                            schema_name: stored.schema_name,
                            schema_version: stored.schema_version,
                        },
                    )
                    .await?
                    .ok_or_else(|| AppError::not_found("Saved view was not found."))?;
                    *header_slot = Some(updated);
                    Ok(())
                }
            },
        )
        .await?;

        if old_doc_id != doc.id
            && let Err(err) = docs.delete_doc(&old_doc_id).await
        {
            logs::warning(
                "planning_pro",
                &format!("Failed to delete superseded saved view doc {old_doc_id}: {err}"),
            );
        }

        let header =
            header_out.ok_or_else(|| AppError::Internal("Saved view header missing.".into()))?;
        SavedViewDetail {
            header,
            spec: doc.payload,
        }
    } else {
        let updated = dal::update_saved_view(
            db,
            &UpdateSavedViewRow {
                id: view_id.to_owned(),
                workspace_id: ws.id.clone(),
                project_id,
                name,
                view_type,
                couch_doc_id: existing.couch_doc_id.clone(),
                schema_name: existing.schema_name,
                schema_version: existing.schema_version,
            },
        )
        .await?
        .ok_or_else(|| AppError::not_found("Saved view was not found."))?;

        let spec = docs
            .get_doc(&existing.couch_doc_id)
            .await?
            .map(|d| d.payload)
            .unwrap_or_else(|| json!({}));
        SavedViewDetail {
            header: updated,
            spec,
        }
    };

    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "saved_view_updated",
        &format!("Updated saved view '{}'", detail.header.name),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(detail)
}

pub async fn delete_saved_view(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    view_id: &str,
) -> Result<(), AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let removed = dal::delete_saved_view(db, &ws.id, view_id)
        .await?
        .ok_or_else(|| AppError::not_found("Saved view was not found."))?;

    if let Err(err) = docs.delete_doc(&removed.couch_doc_id).await {
        logs::warning(
            "planning_pro",
            &format!(
                "Failed to delete CouchDB doc {} for deleted saved view: {err}",
                removed.couch_doc_id
            ),
        );
    }

    let _ = collab_dal::record_activity(
        db,
        &ws.id,
        None,
        "saved_view_deleted",
        &format!("Deleted saved view '{}'", removed.name),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(())
}

fn saved_view_cache_key(
    ctx: &RequestContext,
    workspace_id: &str,
    view_id: &str,
    cursor: Option<&str>,
    limit: Option<usize>,
) -> String {
    let actor_scope = match ctx.actor.actor_type {
        ActorType::Agent => format!("agent:{}", ctx.actor.actor_id),
        _ => format!(
            "human:{}",
            ctx.user_uuid_id.as_deref().unwrap_or(&ctx.caller_app_id)
        ),
    };
    let raw = format!(
        "actor={actor_scope}|c={}|lim={}",
        cursor.unwrap_or(""),
        limit.map(|l| l.to_string()).unwrap_or_default()
    );
    let digest = Sha256::digest(raw.as_bytes());
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("tasks:ws:{workspace_id}:view:{view_id}:{hex}")
}

fn parse_offset_cursor(cursor: Option<&str>) -> Result<usize, AppError> {
    let Some(raw) = cursor.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    raw.parse::<usize>().map_err(|_| AppError::Validation {
        text: "Invalid pagination cursor.".into(),
        details: Some(json!({ "field": "cursor" })),
    })
}

fn status_label(status: &str) -> &'static str {
    match status {
        "idea" => "Idea",
        "todo" => "To Do",
        "in_progress" => "In Progress",
        "completed" => "Completed",
        "cancelled" => "Cancelled",
        _ => "Other",
    }
}

pub struct SavedViewPageParams<'a> {
    pub cursor: Option<&'a str>,
    pub limit: Option<usize>,
}

pub async fn execute_saved_view(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    view_id: &str,
    page: SavedViewPageParams<'_>,
) -> Result<SavedViewExecution, AppError> {
    let cursor = page.cursor;
    let limit = page.limit;
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    let header = dal::get_saved_view(db, &ws.id, view_id)
        .await?
        .ok_or_else(|| AppError::not_found("Saved view was not found."))?;

    let cache_key = saved_view_cache_key(ctx, &ws.id, &header.id, cursor, limit);
    if let Some(cache) = cache
        && let Some(cached) = cache.get(&cache_key).await
        && let Ok(parsed) = serde_json::from_str::<SavedViewExecution>(&cached)
    {
        return Ok(parsed);
    }

    let spec: SavedViewSpec = docs
        .get_doc(&header.couch_doc_id)
        .await?
        .map(|d| serde_json::from_value(d.payload))
        .transpose()
        .map_err(|err| AppError::Internal(format!("Corrupt saved view spec in store: {err}")))?
        .unwrap_or_default();

    let (assignee_actor_type, assignee_actor_id) = match ctx.actor.actor_type {
        ActorType::Agent => ("agent", Some(ctx.actor.actor_id.as_str())),
        _ => ("human", ctx.user_uuid_id.as_deref()),
    };

    let all_tasks = dal::query_tasks_for_saved_view(
        db,
        &SavedViewQueryParams {
            workspace_id: &ws.id,
            spec: &spec,
            assignee_actor_type,
            assignee_actor_id,
        },
    )
    .await?;

    let total_count = all_tasks.len();
    let execution = match header.view_type.as_str() {
        "list" => {
            let page_size = limit
                .or(spec.page_size.map(|n| n as usize))
                .unwrap_or(50)
                .clamp(1, 100);
            let offset = parse_offset_cursor(cursor)?;
            let slice: Vec<TaskSummary> =
                all_tasks.into_iter().skip(offset).take(page_size).collect();
            let has_more = offset + slice.len() < total_count;
            let next_cursor = has_more.then(|| (offset + slice.len()).to_string());
            SavedViewExecution::List {
                view_id: header.id,
                workspace_id: header.workspace_id,
                name: header.name,
                total_count,
                items: slice,
                next_cursor,
                has_more,
            }
        }
        "board" => {
            let group_by = spec.group_by.clone().unwrap_or_else(|| "status".to_owned());
            let columns = if group_by == "workflow_flag" {
                let flags = structured_dal::list_workflow_flags(db, &ws.id).await?;
                let mut cols: Vec<BoardColumn> = flags
                    .into_iter()
                    .map(|f| {
                        let items: Vec<TaskSummary> = all_tasks
                            .iter()
                            .filter(|t| t.workflow_flag_id.as_deref() == Some(&f.id))
                            .cloned()
                            .collect();
                        BoardColumn {
                            key: f.id,
                            label: f.name,
                            count: items.len(),
                            items,
                        }
                    })
                    .collect();
                let unassigned: Vec<TaskSummary> = all_tasks
                    .iter()
                    .filter(|t| t.workflow_flag_id.is_none())
                    .cloned()
                    .collect();
                cols.push(BoardColumn {
                    key: "unassigned".to_owned(),
                    label: "Unassigned".to_owned(),
                    count: unassigned.len(),
                    items: unassigned,
                });
                cols
            } else {
                TASK_STATUSES
                    .iter()
                    .map(|st| {
                        let items: Vec<TaskSummary> = all_tasks
                            .iter()
                            .filter(|t| t.status == *st)
                            .cloned()
                            .collect();
                        BoardColumn {
                            key: (*st).to_owned(),
                            label: status_label(st).to_owned(),
                            count: items.len(),
                            items,
                        }
                    })
                    .collect()
            };
            SavedViewExecution::Board {
                view_id: header.id,
                workspace_id: header.workspace_id,
                name: header.name,
                total_count,
                group_by,
                columns,
            }
        }
        "calendar" => {
            let date_field = spec
                .date_field
                .clone()
                .unwrap_or_else(|| "due_date".to_owned());
            let mut map: BTreeMap<String, Vec<TaskSummary>> = BTreeMap::new();
            let mut undated = Vec::new();
            for task in all_tasks {
                let raw_date = match date_field.as_str() {
                    "start_date" => task.start_date.clone(),
                    "my_day_date" => task.my_day_date.clone(),
                    _ => task.due_date.clone(),
                };
                if let Some(d) = raw_date.filter(|v| !v.is_empty()) {
                    map.entry(d).or_default().push(task);
                } else {
                    undated.push(task);
                }
            }
            let buckets = map
                .into_iter()
                .map(|(date, items)| CalendarBucket { date, items })
                .collect();
            SavedViewExecution::Calendar {
                view_id: header.id,
                workspace_id: header.workspace_id,
                name: header.name,
                total_count,
                date_field,
                buckets,
                undated,
            }
        }
        "timeline" => {
            let mut items = Vec::new();
            let mut unscheduled = Vec::new();
            for task in all_tasks {
                if task.start_date.is_none() && task.due_date.is_none() {
                    unscheduled.push(task);
                    continue;
                }
                let start_date = task.start_date.clone().or_else(|| task.due_date.clone());
                let end_date = task.due_date.clone().or_else(|| task.start_date.clone());
                items.push(TimelineItem {
                    task,
                    start_date,
                    end_date,
                });
            }
            items.sort_by(|a, b| {
                a.start_date
                    .cmp(&b.start_date)
                    .then_with(|| a.end_date.cmp(&b.end_date))
                    .then_with(|| a.task.position.cmp(&b.task.position))
            });
            SavedViewExecution::Timeline {
                view_id: header.id,
                workspace_id: header.workspace_id,
                name: header.name,
                total_count,
                items,
                unscheduled,
            }
        }
        other => {
            return Err(AppError::Internal(format!(
                "Unsupported saved view_type in DB: {other}"
            )));
        }
    };

    if let Some(cache) = cache
        && let Ok(serialized) = serde_json::to_string(&execution)
    {
        cache
            .set(&cache_key, &serialized, TASK_LIST_CACHE_TTL_SECS)
            .await;
    }

    Ok(execution)
}

// --- Workspace Webhooks ---

pub struct WebhookInput {
    pub name: String,
    pub url: String,
    pub events: Vec<String>,
    pub signing_secret: Option<String>,
    pub is_active: Option<bool>,
}

pub struct WebhookPatchInput {
    pub name: Option<String>,
    pub url: Option<String>,
    pub events: Option<Vec<String>>,
    pub is_active: Option<bool>,
}

fn validate_webhook_url(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(AppError::Validation {
            text: "Field 'url' must use http:// or https://.".into(),
            details: Some(json!({ "field": "url" })),
        });
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| AppError::Validation {
        text: "Field 'url' must be a valid HTTP or HTTPS URL.".into(),
        details: Some(json!({ "field": "url" })),
    })?;
    if parsed.host_str().is_none() {
        return Err(AppError::Validation {
            text: "Field 'url' must include a valid hostname.".into(),
            details: Some(json!({ "field": "url" })),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_webhook_events(events: Vec<String>) -> Result<Vec<String>, AppError> {
    let mut set = BTreeSet::new();
    for raw in events {
        let trimmed = raw.trim();
        let valid = !trimmed.is_empty()
            && (trimmed == "*"
                || trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-'));
        if !valid {
            return Err(AppError::Validation {
                text: "Each subscribed webhook event must be '*' or an ASCII event name.".into(),
                details: Some(json!({ "field": "events" })),
            });
        }
        set.insert(trimmed.to_owned());
    }
    if set.is_empty() {
        return Err(AppError::Validation {
            text: "Field 'events' must contain at least one event subscription.".into(),
            details: Some(json!({ "field": "events" })),
        });
    }
    Ok(set.into_iter().collect())
}

pub async fn create_webhook(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    input: WebhookInput,
) -> Result<CreatedWorkspaceWebhook, AppError> {
    ensure_not_agent(ctx)?;
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    let name = validate_non_empty("name", &input.name)?;
    let url = validate_webhook_url(&input.url)?;
    let events = validate_webhook_events(input.events)?;
    let signing_secret = match input
        .signing_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(secret) => {
            if secret.len() < 8 {
                return Err(AppError::Validation {
                    text: "Field 'signing_secret' must be at least 8 characters.".into(),
                    details: Some(json!({ "field": "signing_secret" })),
                });
            }
            secret.to_owned()
        }
        None => dal::generate_webhook_secret(),
    };
    let created_by = ctx
        .user_uuid_id
        .clone()
        .unwrap_or_else(|| ctx.actor.actor_id.clone());

    dal::create_webhook(
        db,
        &NewWebhookRow {
            id: Uuid::new_v4().hyphenated().to_string(),
            workspace_id: ws.id,
            name,
            url,
            signing_secret,
            is_active: input.is_active.unwrap_or(true),
            created_by_user_uuid_id: created_by,
            events,
        },
    )
    .await
}

pub async fn list_webhooks(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<WorkspaceWebhookView>, AppError> {
    ensure_not_agent(ctx)?;
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    require_admin_or_owner(&ws, ctx, role)?;
    dal::list_webhooks(db, &ws.id).await
}

pub async fn update_webhook(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    webhook_id: &str,
    patch: WebhookPatchInput,
) -> Result<WorkspaceWebhookView, AppError> {
    ensure_not_agent(ctx)?;
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    let existing = dal::get_webhook(db, &ws.id, webhook_id)
        .await?
        .ok_or_else(|| AppError::not_found("Webhook was not found."))?;

    let name = match patch.name {
        Some(n) => validate_non_empty("name", &n)?,
        None => existing.name,
    };
    let url = match patch.url {
        Some(u) => validate_webhook_url(&u)?,
        None => existing.url,
    };
    let events = patch.events.map(validate_webhook_events).transpose()?;
    let is_active = patch.is_active.unwrap_or(existing.is_active);

    dal::update_webhook(
        db,
        &ws.id,
        webhook_id,
        &name,
        &url,
        is_active,
        events.as_deref(),
    )
    .await?
    .ok_or_else(|| AppError::not_found("Webhook was not found."))
}

pub async fn delete_webhook(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    webhook_id: &str,
) -> Result<(), AppError> {
    ensure_not_agent(ctx)?;
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    if !dal::delete_webhook(db, &ws.id, webhook_id).await? {
        return Err(AppError::not_found("Webhook was not found."));
    }
    Ok(())
}

pub async fn list_webhook_deliveries(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    webhook_id: &str,
) -> Result<Vec<WebhookDeliveryRecord>, AppError> {
    ensure_not_agent(ctx)?;
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    if dal::get_webhook(db, &ws.id, webhook_id).await?.is_none() {
        return Err(AppError::not_found("Webhook was not found."));
    }
    dal::list_webhook_deliveries(db, &ws.id, webhook_id).await
}
