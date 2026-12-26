//! Task CRUD, multi-level subtask cycle checks, Redis thin cache, smart views, and FSM attachments.

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    core::{error::AppError, logs},
    dal::{
        local::{
            attachments as att_dal,
            db::Db,
            lists as lists_dal, schemas,
            tasks::{self as tasks_dal, NewTaskRow, TaskQueryScope, UpdateTaskRow},
        },
        remote::{
            couchdb::{DocumentStore, save_validated_document},
            fsm::MediaStore,
            redis_cache::CacheStore,
        },
    },
    domain::{
        models::{
            auth::{Actor, ActorType, RequestContext, TASKS_APP_ID},
            tasks::{
                Attachment, ChecklistItem, PublicTaskView, SmartView, TASK_HORIZONS, TASK_STATUSES,
                TaskDetail, TaskPage, TaskVisibilityState,
            },
        },
        services::{
            policy::{AccessAction, task_provenance},
            workspaces::load_authorized_workspace,
        },
    },
};

pub const TASK_LIST_CACHE_TTL_SECS: u64 = 60;
pub const MAX_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;

pub struct CreateTaskInput {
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
    pub checklist: Option<Vec<ChecklistItem>>,
}

pub struct UpdateTaskInput {
    pub title: Option<String>,
    pub list_id: Option<Option<String>>,
    pub parent_task_id: Option<Option<String>>,
    pub status: Option<String>,
    pub priority: Option<i32>,
    pub is_important: Option<bool>,
    pub my_day_date: Option<Option<String>>,
    pub horizon: Option<Option<String>>,
    pub horizon_key: Option<Option<String>>,
    pub start_date: Option<Option<String>>,
    pub due_date: Option<Option<String>>,
    pub position: Option<i64>,
    pub description: Option<Option<String>>,
    pub checklist: Option<Vec<ChecklistItem>>,
    pub revision: Option<i64>,
}

pub struct ListTasksParams {
    pub workspace_id: Option<String>,
    pub view: Option<String>,
    pub date: Option<String>,
    pub include_suggestions: bool,
    pub list_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub status: Option<String>,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

fn validate_title(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation {
            text: "Field 'title' must not be empty.".into(),
            details: Some(json!({ "field": "title" })),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_status(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if !TASK_STATUSES.contains(&trimmed) {
        return Err(AppError::Validation {
            text: format!(
                "Field 'status' must be one of: {}.",
                TASK_STATUSES.join(", ")
            ),
            details: Some(json!({ "field": "status" })),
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

pub fn validate_horizon(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if !TASK_HORIZONS.contains(&trimmed) {
        return Err(AppError::Validation {
            text: format!(
                "Field 'horizon' must be one of: {}.",
                TASK_HORIZONS.join(", ")
            ),
            details: Some(json!({ "field": "horizon" })),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_horizon_key(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation {
            text: "Field 'horizon_key' must not be empty.".into(),
            details: Some(json!({ "field": "horizon_key" })),
        });
    }
    Ok(trimmed.to_owned())
}

fn ict_today_date() -> String {
    let ict = chrono::FixedOffset::east_opt(7 * 3600).unwrap();
    chrono::Utc::now()
        .with_timezone(&ict)
        .format("%Y-%m-%d")
        .to_string()
}

fn encode_cursor(created_at: &str, id: &str) -> String {
    format!("{created_at}|{id}")
}

fn decode_cursor(raw: &str) -> Result<(&str, &str), AppError> {
    let Some((ts, id)) = raw.rsplit_once('|') else {
        return Err(AppError::bad_request("Invalid pagination cursor."));
    };
    if ts.is_empty() || id.is_empty() {
        return Err(AppError::bad_request("Invalid pagination cursor."));
    }
    Ok((ts, id))
}

fn build_task_payload(description: Option<String>, checklist: Vec<ChecklistItem>) -> Option<Value> {
    let mut map = Map::new();
    if let Some(desc) = description {
        map.insert("description".to_owned(), Value::String(desc));
    }
    if !checklist.is_empty() {
        map.insert("checklist".to_owned(), json!(checklist));
    }
    (!map.is_empty()).then_some(Value::Object(map))
}

fn extract_body_fields(payload: Option<&Value>) -> (Option<String>, Vec<ChecklistItem>) {
    let Some(obj) = payload.and_then(Value::as_object) else {
        return (None, Vec::new());
    };
    let description = obj
        .get("description")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let checklist = obj
        .get("checklist")
        .and_then(|v| serde_json::from_value::<Vec<ChecklistItem>>(v.clone()).ok())
        .unwrap_or_default();
    (description, checklist)
}

async fn ensure_task_payload_schema(db: &Db) -> Result<(), AppError> {
    if schemas::get_latest_published(db, "system", "task_payload")
        .await?
        .is_none()
    {
        schemas::seed_system_schemas(db).await?;
    }
    Ok(())
}

pub(crate) async fn invalidate_task_caches(
    cache: Option<&dyn CacheStore>,
    workspace_id: &str,
    owner_app_id: &str,
) {
    let Some(cache) = cache else {
        return;
    };
    let _ = cache
        .invalidate_prefix(&format!("tasks:ws:{workspace_id}:"))
        .await;
    let _ = cache
        .invalidate_prefix(&format!("tasks:app:{owner_app_id}:"))
        .await;
    let _ = cache.invalidate_prefix("tasks:user:").await;
}

pub async fn create_task(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    input: CreateTaskInput,
) -> Result<TaskDetail, AppError> {
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let provenance = task_provenance(ctx, &ws.to_policy_target(role))?;

    let title = validate_title(&input.title)?;
    let status = match input.status {
        Some(raw) => validate_status(&raw)?,
        None => "todo".to_owned(),
    };
    let my_day_date = input
        .my_day_date
        .map(|v| validate_iso_date("my_day_date", &v))
        .transpose()?;
    let horizon = input.horizon.map(|v| validate_horizon(&v)).transpose()?;
    let horizon_key = input
        .horizon_key
        .map(|v| validate_horizon_key(&v))
        .transpose()?;
    let start_date = input
        .start_date
        .map(|v| validate_iso_date("start_date", &v))
        .transpose()?;
    let due_date = input
        .due_date
        .map(|v| validate_iso_date("due_date", &v))
        .transpose()?;

    let list_id = match input.list_id {
        Some(lid) => {
            if lists_dal::get_list(db, &ws.id, &lid).await?.is_none() {
                return Err(AppError::Validation {
                    text: "List does not belong to this workspace.".into(),
                    details: Some(json!({ "field": "list_id" })),
                });
            }
            Some(lid)
        }
        None => tasks_dal::default_inbox_list_id(db, &ws.id).await?,
    };

    if let Some(pid) = &input.parent_task_id {
        tasks_dal::verify_no_subtask_cycle(db, &ws.id, None, pid).await?;
    }

    let task_id = Uuid::new_v4().hyphenated().to_string();
    let completed_at = (status == "completed").then(|| chrono::Utc::now().to_rfc3339());
    let checklist = input.checklist.unwrap_or_default();
    let payload_opt = build_task_payload(input.description.clone(), checklist.clone());

    let summary = if let Some(payload) = payload_opt {
        ensure_task_payload_schema(db).await?;
        let doc_id = format!("task:{task_id}:r1");
        let new_row = NewTaskRow {
            id: task_id.clone(),
            workspace_id: ws.id.clone(),
            project_id: None,
            list_id,
            parent_task_id: input.parent_task_id,
            title,
            owner_app_id: provenance.owner_app_id.clone(),
            created_via_app_id: provenance.created_via_app_id,
            actor: ctx.actor.clone(),
            status,
            priority: input.priority.unwrap_or(0),
            is_important: input.is_important.unwrap_or(false),
            my_day_date,
            horizon,
            horizon_key,
            start_date,
            due_date,
            position: input.position.unwrap_or(0),
            couch_doc_id: None,
            schema_name: None,
            schema_version: None,
            completed_at,
        };
        save_validated_document(
            db,
            docs,
            "system",
            "task_payload",
            &doc_id,
            "task_payload",
            payload,
            move |doc| async move {
                let row = NewTaskRow {
                    couch_doc_id: Some(doc.id),
                    schema_name: Some(doc.schema_name),
                    schema_version: Some(doc.schema_version),
                    ..new_row
                };
                tasks_dal::insert_task(db, &row).await?;
                Ok(())
            },
        )
        .await?;
        tasks_dal::get_task(db, &task_id)
            .await?
            .ok_or_else(|| AppError::Internal("Created task could not be reloaded.".into()))?
    } else {
        let new_row = NewTaskRow {
            id: task_id.clone(),
            workspace_id: ws.id.clone(),
            project_id: None,
            list_id,
            parent_task_id: input.parent_task_id,
            title,
            owner_app_id: provenance.owner_app_id.clone(),
            created_via_app_id: provenance.created_via_app_id,
            actor: ctx.actor.clone(),
            status,
            priority: input.priority.unwrap_or(0),
            is_important: input.is_important.unwrap_or(false),
            my_day_date,
            horizon,
            horizon_key,
            start_date,
            due_date,
            position: input.position.unwrap_or(0),
            couch_doc_id: None,
            schema_name: None,
            schema_version: None,
            completed_at,
        };
        tasks_dal::insert_task(db, &new_row).await?
    };

    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;

    Ok(TaskDetail {
        summary,
        description: input.description,
        checklist,
    })
}

pub async fn get_task_detail(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<TaskDetail, AppError> {
    let summary = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &summary.workspace_id, AccessAction::Read).await?;

    let (description, checklist) = match &summary.couch_doc_id {
        Some(doc_id) => {
            let doc = docs.get_doc(doc_id).await?;
            extract_body_fields(doc.as_ref().map(|d| &d.payload))
        }
        None => (None, Vec::new()),
    };

    Ok(TaskDetail {
        summary,
        description,
        checklist,
    })
}

pub async fn update_task(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    input: UpdateTaskInput,
) -> Result<TaskDetail, AppError> {
    let existing = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &existing.workspace_id, AccessAction::Write).await?;

    if let Some(submitted_rev) = input.revision
        && submitted_rev != existing.revision
    {
        return Err(AppError::Conflict {
            code: "revision_conflict",
            text: "The task changed after you opened it. Reload it before saving.".into(),
            details: Some(json!({
                "submitted_revision": submitted_rev,
                "current_revision": existing.revision,
            })),
        });
    }

    let title = match input.title {
        Some(raw) => validate_title(&raw)?,
        None => existing.title.clone(),
    };
    let status = match input.status {
        Some(raw) => validate_status(&raw)?,
        None => existing.status.clone(),
    };
    let completed_at = match (existing.status.as_str(), status.as_str()) {
        (old, "completed") if old != "completed" => Some(chrono::Utc::now().to_rfc3339()),
        ("completed", new) if new != "completed" => None,
        _ => existing.completed_at.clone(),
    };

    let list_id = match input.list_id {
        Some(Some(lid)) => {
            if lists_dal::get_list(db, &ws.id, &lid).await?.is_none() {
                return Err(AppError::Validation {
                    text: "List does not belong to this workspace.".into(),
                    details: Some(json!({ "field": "list_id" })),
                });
            }
            Some(lid)
        }
        Some(None) => None,
        None => existing.list_id.clone(),
    };

    let parent_task_id = match input.parent_task_id {
        Some(Some(pid)) => {
            tasks_dal::verify_no_subtask_cycle(db, &ws.id, Some(task_id), &pid).await?;
            Some(pid)
        }
        Some(None) => None,
        None => existing.parent_task_id.clone(),
    };

    let my_day_date = match input.my_day_date {
        Some(Some(d)) => Some(validate_iso_date("my_day_date", &d)?),
        Some(None) => None,
        None => existing.my_day_date.clone(),
    };
    let horizon = match input.horizon {
        Some(Some(h)) => Some(validate_horizon(&h)?),
        Some(None) => None,
        None => existing.horizon.clone(),
    };
    let horizon_key = match input.horizon_key {
        Some(Some(hk)) => Some(validate_horizon_key(&hk)?),
        Some(None) => None,
        None => existing.horizon_key.clone(),
    };
    let start_date = match input.start_date {
        Some(Some(d)) => Some(validate_iso_date("start_date", &d)?),
        Some(None) => None,
        None => existing.start_date.clone(),
    };
    let due_date = match input.due_date {
        Some(Some(d)) => Some(validate_iso_date("due_date", &d)?),
        Some(None) => None,
        None => existing.due_date.clone(),
    };

    let body_changed = input.description.is_some() || input.checklist.is_some();
    let (mut description, mut checklist) = if let Some(doc_id) = &existing.couch_doc_id {
        let doc = docs.get_doc(doc_id).await?;
        extract_body_fields(doc.as_ref().map(|d| &d.payload))
    } else {
        (None, Vec::new())
    };
    if let Some(desc_patch) = input.description {
        description = desc_patch;
    }
    if let Some(items_patch) = input.checklist {
        checklist = items_patch;
    }

    let summary = if body_changed {
        if let Some(payload) = build_task_payload(description.clone(), checklist.clone()) {
            ensure_task_payload_schema(db).await?;
            let next_rev = existing.revision + 1;
            let doc_id = format!("task:{task_id}:r{next_rev}");
            let patch = UpdateTaskRow {
                id: task_id.to_owned(),
                list_id,
                parent_task_id,
                title,
                status,
                priority: input.priority.unwrap_or(existing.priority),
                is_important: input.is_important.unwrap_or(existing.is_important),
                my_day_date,
                horizon,
                horizon_key,
                start_date,
                due_date,
                position: input.position.unwrap_or(existing.position),
                couch_doc_id: None,
                schema_name: None,
                schema_version: None,
                completed_at,
                expected_revision: input.revision,
            };
            save_validated_document(
                db,
                docs,
                "system",
                "task_payload",
                &doc_id,
                "task_payload",
                payload,
                move |doc| async move {
                    let row = UpdateTaskRow {
                        couch_doc_id: Some(doc.id),
                        schema_name: Some(doc.schema_name),
                        schema_version: Some(doc.schema_version),
                        ..patch
                    };
                    tasks_dal::update_task(db, &row).await?;
                    Ok(())
                },
            )
            .await?;
            tasks_dal::get_task(db, task_id)
                .await?
                .ok_or_else(|| AppError::not_found("Task was not found."))?
        } else {
            let patch = UpdateTaskRow {
                id: task_id.to_owned(),
                list_id,
                parent_task_id,
                title,
                status,
                priority: input.priority.unwrap_or(existing.priority),
                is_important: input.is_important.unwrap_or(existing.is_important),
                my_day_date,
                horizon,
                horizon_key,
                start_date,
                due_date,
                position: input.position.unwrap_or(existing.position),
                couch_doc_id: None,
                schema_name: None,
                schema_version: None,
                completed_at,
                expected_revision: input.revision,
            };
            tasks_dal::update_task(db, &patch).await?
        }
    } else {
        let patch = UpdateTaskRow {
            id: task_id.to_owned(),
            list_id,
            parent_task_id,
            title,
            status,
            priority: input.priority.unwrap_or(existing.priority),
            is_important: input.is_important.unwrap_or(existing.is_important),
            my_day_date,
            horizon,
            horizon_key,
            start_date,
            due_date,
            position: input.position.unwrap_or(existing.position),
            couch_doc_id: existing.couch_doc_id.clone(),
            schema_name: existing.schema_name.clone(),
            schema_version: existing.schema_version,
            completed_at,
            expected_revision: input.revision,
        };
        tasks_dal::update_task(db, &patch).await?
    };

    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;

    Ok(TaskDetail {
        summary,
        description,
        checklist,
    })
}

pub async fn delete_task(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<(), AppError> {
    let existing = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &existing.workspace_id, AccessAction::Write).await?;

    tasks_dal::delete_task(db, task_id).await?;
    if let Some(doc_id) = existing.couch_doc_id
        && let Err(err) = docs.delete_doc(&doc_id).await
    {
        logs::warning(
            "tasks",
            &format!("Failed to delete CouchDB doc {doc_id} for deleted task: {err}"),
        );
    }

    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(())
}

pub async fn list_tasks(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    params: ListTasksParams,
) -> Result<TaskPage, AppError> {
    if let Some(ws_id) = params.workspace_id.as_deref() {
        load_authorized_workspace(db, ctx, ws_id, AccessAction::Read).await?;
    }

    let view = SmartView::parse(params.view.as_deref()).ok_or_else(|| AppError::Validation {
        text: "Invalid view filter.".into(),
        details: Some(json!({ "field": "view" })),
    })?;

    if let Some(st) = params.status.as_deref() {
        validate_status(st)?;
    }
    if let Some(hz) = params.horizon.as_deref() {
        validate_horizon(hz)?;
    }

    let today = match params.date.as_deref() {
        Some(raw) => validate_iso_date("date", raw)?,
        None => ict_today_date(),
    };

    let limit = params.limit.unwrap_or(50).clamp(1, 100);
    let cursor_pair = params.cursor.as_deref().map(decode_cursor).transpose()?;

    let cache_key = build_list_cache_key(ctx, &params, view, &today, limit);
    if let Some(cache) = cache
        && let Some(cached) = cache.get(&cache_key).await
        && let Ok(page) = serde_json::from_str::<TaskPage>(&cached)
    {
        return Ok(page);
    }

    let (assignee_actor_type, assignee_actor_id) = match ctx.actor.actor_type {
        ActorType::Agent => ("agent", Some(ctx.actor.actor_id.as_str())),
        _ => ("human", ctx.user_uuid_id.as_deref()),
    };

    let scope = TaskQueryScope {
        workspace_id: params.workspace_id.as_deref(),
        caller_app_id: &ctx.caller_app_id,
        user_uuid_id: ctx.user_uuid_id.as_deref(),
        agent_workspace_id: ctx.agent_workspace_id.as_deref(),
        assignee_actor_type,
        assignee_actor_id,
        view,
        today: &today,
        list_id: params.list_id.as_deref(),
        parent_task_id: params.parent_task_id.as_deref(),
        status: params.status.as_deref(),
        horizon: params.horizon.as_deref(),
        horizon_key: params.horizon_key.as_deref(),
        cursor: cursor_pair,
        limit,
    };

    let (items, has_more) = tasks_dal::query_tasks(db, &scope).await?;
    let next_cursor = if has_more {
        items.last().map(|t| encode_cursor(&t.created_at, &t.id))
    } else {
        None
    };

    let suggestions = if view == SmartView::MyDay && params.include_suggestions {
        Some(tasks_dal::my_day_suggestions(db, &scope).await?)
    } else {
        None
    };

    let page = TaskPage {
        items,
        next_cursor,
        has_more,
        suggestions,
    };

    if let Some(cache) = cache
        && let Ok(serialized) = serde_json::to_string(&page)
    {
        cache
            .set(&cache_key, &serialized, TASK_LIST_CACHE_TTL_SECS)
            .await;
    }

    Ok(page)
}

fn build_list_cache_key(
    ctx: &RequestContext,
    params: &ListTasksParams,
    view: SmartView,
    today: &str,
    limit: usize,
) -> String {
    let prefix = if let Some(ws_id) = &params.workspace_id {
        format!("tasks:ws:{ws_id}:")
    } else if let Some(agent_ws) = &ctx.agent_workspace_id {
        format!("tasks:ws:{agent_ws}:")
    } else if ctx.caller_app_id != TASKS_APP_ID {
        format!("tasks:app:{}:", ctx.caller_app_id)
    } else {
        format!(
            "tasks:user:{}:",
            ctx.user_uuid_id.as_deref().unwrap_or("anon")
        )
    };

    let raw = format!(
        "v={}|d={}|sug={}|l={}|p={}|st={}|hz={}|hk={}|c={}|lim={}",
        view.as_str(),
        today,
        params.include_suggestions,
        params.list_id.as_deref().unwrap_or(""),
        params.parent_task_id.as_deref().unwrap_or(""),
        params.status.as_deref().unwrap_or(""),
        params.horizon.as_deref().unwrap_or(""),
        params.horizon_key.as_deref().unwrap_or(""),
        params.cursor.as_deref().unwrap_or(""),
        limit
    );
    let digest = Sha256::digest(raw.as_bytes());
    let mut hex_digest = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex_digest, "{b:02x}");
    }
    format!("{prefix}{hex_digest}")
}

pub async fn assign_task_actor(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    actor: Actor,
) -> Result<(), AppError> {
    let existing = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &existing.workspace_id, AccessAction::Write).await?;
    tasks_dal::add_task_assignee(db, task_id, &actor).await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(())
}

// --- FSM Attachments ---

pub async fn upload_attachment(
    db: &Db,
    media: &dyn MediaStore,
    ctx: &RequestContext,
    task_id: &str,
    filename: &str,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<Attachment, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    if bytes.is_empty() {
        return Err(AppError::Validation {
            text: "Attachment file must not be empty.".into(),
            details: Some(json!({ "field": "file" })),
        });
    }
    if bytes.len() > MAX_ATTACHMENT_BYTES {
        return Err(AppError::Validation {
            text: "Attachment exceeds maximum allowed size.".into(),
            details: Some(json!({ "max_bytes": MAX_ATTACHMENT_BYTES })),
        });
    }

    let safe_filename = std::path::Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("attachment.bin")
        .to_owned();
    let safe_content_type = if content_type.trim().is_empty() {
        "application/octet-stream"
    } else {
        content_type.trim()
    };

    let uploaded = media
        .upload(&ws.id, &safe_filename, safe_content_type, bytes)
        .await?;

    let att_id = Uuid::new_v4().hyphenated().to_string();
    let row = att_dal::NewAttachmentRow {
        id: att_id,
        workspace_id: ws.id,
        task_id: task.id,
        fsm_key: uploaded.key.clone(),
        filename: safe_filename,
        content_type: uploaded.content_type,
        size_bytes: uploaded.size_bytes as i64,
        actor: ctx.actor.clone(),
    };

    match att_dal::insert_attachment(db, &row).await {
        Ok(att) => Ok(att),
        Err(err) => {
            if let Err(cleanup_err) = media.delete(&uploaded.key).await {
                logs::warning(
                    "attachments",
                    &format!("Failed to delete orphan FSM blob: {cleanup_err}"),
                );
            }
            Err(err)
        }
    }
}

pub async fn list_attachments(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<Vec<Attachment>, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;
    att_dal::list_for_task(db, task_id).await
}

pub async fn download_attachment(
    db: &Db,
    media: &dyn MediaStore,
    ctx: &RequestContext,
    attachment_id: &str,
) -> Result<(Attachment, Vec<u8>, String), AppError> {
    let att = att_dal::get_attachment(db, attachment_id)
        .await?
        .ok_or_else(|| AppError::not_found("Attachment was not found."))?;
    load_authorized_workspace(db, ctx, &att.workspace_id, AccessAction::Read).await?;

    let (bytes, content_type) = media
        .download(&att.fsm_key)
        .await?
        .ok_or_else(|| AppError::not_found("Attachment blob was not found in storage."))?;

    Ok((att, bytes, content_type))
}

pub async fn delete_attachment(
    db: &Db,
    media: &dyn MediaStore,
    ctx: &RequestContext,
    attachment_id: &str,
) -> Result<(), AppError> {
    let att = att_dal::get_attachment(db, attachment_id)
        .await?
        .ok_or_else(|| AppError::not_found("Attachment was not found."))?;
    load_authorized_workspace(db, ctx, &att.workspace_id, AccessAction::Write).await?;

    att_dal::delete_attachment(db, &att.id).await?;
    if let Err(err) = media.delete(&att.fsm_key).await {
        logs::warning(
            "attachments",
            &format!("Failed to delete FSM blob on attachment removal: {err}"),
        );
    }
    Ok(())
}

pub struct UpdateTaskVisibilityInput {
    pub visibility: Option<String>,
    pub confirm_public: Option<bool>,
    pub public_include_description: Option<bool>,
    pub public_include_subtasks: Option<bool>,
}

fn sanitize_public_description(raw: &str) -> Option<String> {
    let mut cleaned = String::with_capacity(raw.len());
    let mut in_ignored_block = false;
    let lower = raw.to_ascii_lowercase();
    let mut idx = 0usize;

    while idx < raw.len() {
        let ch = raw[idx..].chars().next()?;
        if ch == '<' {
            let next_byte = raw.as_bytes().get(idx + 1).copied();
            let looks_like_tag =
                next_byte.is_some_and(|b| b.is_ascii_alphabetic() || b == b'/' || b == b'!');
            if looks_like_tag && let Some(rel_end) = raw[idx..].find('>') {
                let tag_end = idx + rel_end;
                let tag_lower = &lower[idx..=tag_end];
                if tag_lower.starts_with("<script") || tag_lower.starts_with("<style") {
                    in_ignored_block = true;
                } else if tag_lower.starts_with("</script") || tag_lower.starts_with("</style") {
                    in_ignored_block = false;
                }
                idx = tag_end + 1;
                continue;
            }
        }
        if !in_ignored_block && (!ch.is_control() || ch == '\n' || ch == '\t') {
            cleaned.push(ch);
        }
        idx += ch.len_utf8();
    }

    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

async fn build_public_task_view(
    db: &Db,
    docs: &dyn DocumentStore,
    meta: &tasks_dal::TaskVisibilityMeta,
    include_description: bool,
    include_subtasks: bool,
    share_id_fallback: &str,
) -> Result<PublicTaskView, AppError> {
    let tag_names = tasks_dal::list_task_tag_names(db, &meta.task.id).await?;
    let tags = (!tag_names.is_empty()).then_some(tag_names);

    let description = if include_description {
        if let Some(doc_id) = &meta.task.couch_doc_id {
            let doc = docs.get_doc(doc_id).await?;
            let (raw_desc, _) = extract_body_fields(doc.as_ref().map(|d| &d.payload));
            raw_desc.and_then(|d| sanitize_public_description(&d))
        } else {
            None
        }
    } else {
        None
    };

    let subtasks = if include_subtasks {
        Some(tasks_dal::list_public_subtasks(db, &meta.task.id).await?)
    } else {
        None
    };

    Ok(PublicTaskView {
        public_share_id: meta
            .public_share_id
            .clone()
            .unwrap_or_else(|| share_id_fallback.to_owned()),
        title: meta.task.title.clone(),
        status: meta.task.status.clone(),
        updated_at: meta.task.updated_at.clone(),
        due_date: meta.task.due_date.clone(),
        priority: Some(meta.task.priority),
        workflow_flag_name: meta.workflow_flag_name.clone(),
        tags,
        description,
        subtasks,
    })
}

pub async fn get_public_preview(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    task_id: &str,
    include_description: Option<bool>,
    include_subtasks: Option<bool>,
) -> Result<PublicTaskView, AppError> {
    let meta = tasks_dal::get_task_visibility_meta(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &meta.task.workspace_id, AccessAction::Read).await?;

    let inc_desc = include_description.unwrap_or(meta.public_include_description);
    let inc_sub = include_subtasks.unwrap_or(meta.public_include_subtasks);
    build_public_task_view(db, docs, &meta, inc_desc, inc_sub, "preview").await
}

pub async fn update_task_visibility(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    input: UpdateTaskVisibilityInput,
) -> Result<TaskVisibilityState, AppError> {
    let meta = tasks_dal::get_task_visibility_meta(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &meta.task.workspace_id, AccessAction::Write).await?;

    let target_visibility = match input.visibility {
        Some(v) => {
            let trimmed = v.trim();
            if trimmed != "private" && trimmed != "public" {
                return Err(AppError::Validation {
                    text: "Field 'visibility' must be 'private' or 'public'.".into(),
                    details: Some(json!({ "field": "visibility" })),
                });
            }
            trimmed.to_owned()
        }
        None => meta.task.visibility.clone(),
    };

    if target_visibility == "public" {
        if !meta.allow_public_task_sharing {
            return Err(AppError::ForbiddenCode {
                code: "public_sharing_disabled",
                text: "Public task sharing is disabled for this workspace.".into(),
                details: None,
            });
        }
        if input.confirm_public != Some(true) {
            return Err(AppError::Unprocessable {
                code: "public_confirmation_required",
                text: "Explicit confirm_public=true is required to publish a task.".into(),
                details: Some(json!({ "field": "confirm_public" })),
            });
        }

        let share_id = meta
            .public_share_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let inc_desc =
            input
                .public_include_description
                .unwrap_or(if meta.task.visibility == "public" {
                    meta.public_include_description
                } else {
                    false
                });
        let inc_sub =
            input
                .public_include_subtasks
                .unwrap_or(if meta.task.visibility == "public" {
                    meta.public_include_subtasks
                } else {
                    false
                });

        tasks_dal::set_task_visibility(db, task_id, "public", Some(&share_id), inc_desc, inc_sub)
            .await?;
        invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;

        let updated = tasks_dal::get_task_visibility_meta(db, task_id)
            .await?
            .ok_or_else(|| AppError::not_found("Task was not found."))?;
        let public_view =
            build_public_task_view(db, docs, &updated, inc_desc, inc_sub, &share_id).await?;

        return Ok(TaskVisibilityState {
            task_id: task_id.to_owned(),
            visibility: "public".to_owned(),
            public_share_id: Some(share_id),
            public_include_description: inc_desc,
            public_include_subtasks: inc_sub,
            public_view: Some(public_view),
        });
    }

    tasks_dal::set_task_visibility(db, task_id, "private", None, false, false).await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;

    Ok(TaskVisibilityState {
        task_id: task_id.to_owned(),
        visibility: "private".to_owned(),
        public_share_id: None,
        public_include_description: false,
        public_include_subtasks: false,
        public_view: None,
    })
}

pub async fn get_public_task(
    db: &Db,
    docs: &dyn DocumentStore,
    public_share_id: &str,
) -> Result<PublicTaskView, AppError> {
    let share_id = public_share_id.trim();
    if share_id.is_empty() {
        return Err(AppError::not_found("Public task was not found."));
    }
    let meta = tasks_dal::get_public_task_meta(db, share_id)
        .await?
        .ok_or_else(|| AppError::not_found("Public task was not found."))?;

    build_public_task_view(
        db,
        docs,
        &meta,
        meta.public_include_description,
        meta.public_include_subtasks,
        share_id,
    )
    .await
}
