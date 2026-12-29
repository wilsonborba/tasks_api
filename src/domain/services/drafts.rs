//! Synchronized AI task proposal drafts (`ai_task_drafts`), capability gate, and apply/discard workflows.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{
    core::{error::AppError, settings::Settings, utils::uuids_match},
    dal::{
        local::{
            db::Db,
            drafts::{self as drafts_dal, NewDraftRow},
            goals as goals_dal, lists as lists_dal, roles as roles_dal, schemas,
            structured as structured_dal, tasks as tasks_dal, workspaces as ws_dal,
        },
        remote::{
            couchdb::{DocumentStore, save_validated_document},
            redis_cache::CacheStore,
        },
    },
    domain::{
        models::{
            auth::{ActorType, RequestContext, TASKS_APP_ID},
            drafts::{
                AiCatalogGoal, AiCatalogList, AiCatalogListGroup, AiCatalogParentTask,
                AiCatalogProject, AiCatalogRole, AiCatalogSnapshot, AiCatalogWorkspace,
                AiDraftDetail, AiDraftSummary, ApplyDraftResult, DRAFT_STATUSES, DraftTaskItem,
                ExternalResourceLink, SIMPLE_DRAFT_KIND,
            },
        },
        services::{
            policy::AccessAction,
            tasks::{self as tasks_svc, CreateTaskInput},
            workspaces::load_authorized_workspace,
        },
    },
};

pub struct CreateDraftInput {
    pub draft_kind: Option<String>,
    pub source_note_id: Option<String>,
    pub model_id: String,
    pub source_excerpt: Option<String>,
    pub items: Vec<DraftTaskItem>,
}

pub struct UpdateDraftInput {
    pub draft_kind: Option<String>,
    pub model_id: Option<String>,
    pub source_excerpt: Option<Option<String>>,
    pub items: Option<Vec<DraftTaskItem>>,
}

pub struct ApplyDraftInput {
    pub workspace_id: Option<String>,
    pub list_id: Option<String>,
    pub selected_indices: Option<Vec<usize>>,
}

fn require_draft_user(ctx: &RequestContext) -> Result<&str, AppError> {
    if ctx.actor.actor_type == ActorType::Agent {
        return Err(AppError::Forbidden(
            "Workspace agents cannot access user AI drafts.".into(),
        ));
    }
    ctx.user_uuid_id.as_deref().ok_or_else(|| {
        AppError::Unauthorized("A verified user identity is required for AI drafts.".into())
    })
}

fn authorize_draft_access(ctx: &RequestContext, draft: &AiDraftSummary) -> Result<(), AppError> {
    let user_uuid = require_draft_user(ctx)?;
    if !uuids_match(&draft.user_uuid_id, user_uuid) {
        return Err(AppError::Forbidden(
            "User does not own this AI draft.".into(),
        ));
    }
    if ctx.caller_app_id != TASKS_APP_ID && ctx.caller_app_id != draft.owner_app_id {
        return Err(AppError::Forbidden(
            "Calling app does not own this AI draft.".into(),
        ));
    }
    Ok(())
}

fn check_capability_gate(settings: &Settings, raw_kind: Option<&str>) -> Result<String, AppError> {
    let kind = raw_kind
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(SIMPLE_DRAFT_KIND);
    if kind != SIMPLE_DRAFT_KIND && !settings.allow_complex_ai_drafts {
        return Err(AppError::ForbiddenCode {
            code: "complex_draft_generation_disabled",
            text: "Complex AI draft generation is disabled; only simple_tasks drafts are enabled."
                .into(),
            details: Some(json!({ "draft_kind": kind })),
        });
    }
    Ok(kind.to_owned())
}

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

fn validate_items(items: &[DraftTaskItem]) -> Result<(), AppError> {
    if items.is_empty() {
        return Err(AppError::Validation {
            text: "Draft must contain at least one proposed task item.".into(),
            details: Some(json!({ "field": "items" })),
        });
    }
    for (idx, item) in items.iter().enumerate() {
        if item.title.trim().is_empty() {
            return Err(AppError::Validation {
                text: format!("Proposed task item {idx} must have a non-empty title."),
                details: Some(json!({ "field": format!("items[{idx}].title") })),
            });
        }
    }
    Ok(())
}

async fn ensure_ai_draft_schema_v3(db: &Db) -> Result<(), AppError> {
    if schemas::get(db, "system", "ai_draft_payload", 3)
        .await?
        .is_none()
    {
        schemas::seed_system_schemas(db).await?;
    }
    Ok(())
}

/// Build the read-only closed-catalog snapshot for one signed-in user (`GET /drafts/catalog`).
/// Never creates any container, role, or goal; only ensures the user's Personal workspace exists.
pub async fn get_ai_catalog(
    db: &Db,
    ctx: &RequestContext,
) -> Result<AiCatalogSnapshot, AppError> {
    let user_uuid = require_draft_user(ctx)?.to_owned();
    let _ = ws_dal::ensure_personal_workspace(db, &user_uuid).await?;

    let all_workspaces = ws_dal::list_for_user(db, &user_uuid).await?;
    let mut writable_workspaces = Vec::new();
    let mut ws_names: HashMap<String, String> = HashMap::new();
    let mut ws_ids: Vec<String> = Vec::new();

    for ws in all_workspaces {
        // Read-only catalog includes every workspace owned by or writable by this user.
        let is_owner = ws
            .owner_user_uuid_id
            .as_deref()
            .is_some_and(|o| uuids_match(o, &user_uuid));
        let member_role = ws_dal::get_member_role(db, &ws.id, &user_uuid).await?;
        let writable = is_owner
            || matches!(
                member_role,
                Some(
                    crate::domain::models::auth::WorkspaceMemberRole::Owner
                        | crate::domain::models::auth::WorkspaceMemberRole::Admin
                        | crate::domain::models::auth::WorkspaceMemberRole::Member
                )
            );
        if !writable {
            continue;
        }
        ws_names.insert(ws.id.clone(), ws.name.clone());
        ws_ids.push(ws.id.clone());
        writable_workspaces.push(AiCatalogWorkspace {
            id: ws.id,
            slug: ws.slug,
            name: ws.name,
            kind: ws.kind,
            owner_app_id: ws.owner_app_id,
            updated_at: ws.updated_at,
        });
    }

    let mut projects = Vec::new();
    let mut project_names: HashMap<String, String> = HashMap::new();
    let mut list_groups = Vec::new();
    let mut group_names: HashMap<String, String> = HashMap::new();
    let mut lists = Vec::new();
    let mut list_names: HashMap<String, String> = HashMap::new();

    for ws in &writable_workspaces {
        for p in structured_dal::list_projects(db, &ws.id).await? {
            project_names.insert(p.id.clone(), p.name.clone());
            projects.push(AiCatalogProject {
                id: p.id,
                workspace_id: ws.id.clone(),
                workspace_name: ws.name.clone(),
                name: p.name,
                key_prefix: p.key_prefix,
                updated_at: p.updated_at,
            });
        }
        for g in lists_dal::list_groups(db, &ws.id).await? {
            group_names.insert(g.id.clone(), g.name.clone());
            list_groups.push(AiCatalogListGroup {
                id: g.id,
                workspace_id: ws.id.clone(),
                workspace_name: ws.name.clone(),
                project_id: g.project_id,
                name: g.name,
                updated_at: g.updated_at,
            });
        }
        for l in lists_dal::list_lists(db, &ws.id).await? {
            list_names.insert(l.id.clone(), l.name.clone());
            let project_name = l
                .project_id
                .as_ref()
                .and_then(|pid| project_names.get(pid).cloned());
            let list_group_name = l
                .list_group_id
                .as_ref()
                .and_then(|gid| group_names.get(gid).cloned());
            lists.push(AiCatalogList {
                id: l.id,
                workspace_id: ws.id.clone(),
                workspace_name: ws.name.clone(),
                project_id: l.project_id,
                project_name,
                list_group_id: l.list_group_id,
                list_group_name,
                name: l.name,
                updated_at: l.updated_at,
            });
        }
    }

    let roles: Vec<AiCatalogRole> = roles_dal::list_roles(db, &user_uuid)
        .await?
        .into_iter()
        .map(|r| AiCatalogRole {
            id: r.id,
            name: r.name,
            description: r.description,
            created_at: r.created_at,
        })
        .collect();

    let goals: Vec<AiCatalogGoal> = goals_dal::list_goals_for_user(
        db,
        TASKS_APP_ID,
        Some(&user_uuid),
        None,
        None,
        None,
    )
    .await?
    .into_iter()
    .map(|g| AiCatalogGoal {
        id: g.id,
        workspace_id: g.workspace_id,
        user_role_id: g.user_role_id,
        title: g.title,
        horizon: g.horizon,
        horizon_key: g.horizon_key,
        updated_at: g.updated_at,
    })
    .collect();

    let empty_excl = BTreeSet::new();
    let (open_tasks, _) = tasks_dal::search_tasks_in_workspaces(
        db,
        &ws_ids,
        None,
        None,
        None,
        None,
        true,
        &empty_excl,
        0,
        50,
    )
    .await?;

    let parent_tasks: Vec<AiCatalogParentTask> = open_tasks
        .into_iter()
        .map(|(t, _)| AiCatalogParentTask {
            id: t.id,
            workspace_name: ws_names
                .get(&t.workspace_id)
                .cloned()
                .unwrap_or_else(|| "Workspace".to_owned()),
            workspace_id: t.workspace_id,
            project_name: t
                .project_id
                .as_ref()
                .and_then(|pid| project_names.get(pid).cloned()),
            project_id: t.project_id,
            list_name: t
                .list_id
                .as_ref()
                .and_then(|lid| list_names.get(lid).cloned()),
            list_id: t.list_id,
            title: t.title,
            status: t.status,
            due_date: t.due_date,
            updated_at: t.updated_at,
        })
        .collect();

    Ok(AiCatalogSnapshot {
        workspaces: writable_workspaces,
        projects,
        list_groups,
        lists,
        roles,
        goals,
        parent_tasks,
    })
}

fn build_draft_payload(
    draft_kind: &str,
    model_id: &str,
    source_excerpt: Option<&str>,
    items: &[DraftTaskItem],
) -> Value {
    let mut map = Map::new();
    map.insert(
        "draft_kind".to_owned(),
        Value::String(draft_kind.to_owned()),
    );
    map.insert("model_id".to_owned(), Value::String(model_id.to_owned()));
    if let Some(excerpt) = source_excerpt {
        map.insert(
            "source_excerpt".to_owned(),
            Value::String(excerpt.to_owned()),
        );
    }
    map.insert("items".to_owned(), json!(items));
    Value::Object(map)
}

fn extract_draft_payload(
    payload: Option<&Value>,
) -> (String, String, Option<String>, Vec<DraftTaskItem>) {
    let Some(obj) = payload.and_then(Value::as_object) else {
        return (
            SIMPLE_DRAFT_KIND.to_owned(),
            String::new(),
            None,
            Vec::new(),
        );
    };
    let draft_kind = obj
        .get("draft_kind")
        .and_then(Value::as_str)
        .unwrap_or(SIMPLE_DRAFT_KIND)
        .to_owned();
    let model_id = obj
        .get("model_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let source_excerpt = obj
        .get("source_excerpt")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let items = obj
        .get("items")
        .and_then(|v| serde_json::from_value::<Vec<DraftTaskItem>>(v.clone()).ok())
        .unwrap_or_default();
    (draft_kind, model_id, source_excerpt, items)
}

fn next_expiry_iso(ttl_days: u64) -> String {
    let days = (ttl_days.max(1)) as i64;
    (Utc::now() + Duration::days(days)).to_rfc3339()
}

pub async fn create_draft(
    db: &Db,
    docs: &dyn DocumentStore,
    settings: &Settings,
    ctx: &RequestContext,
    input: CreateDraftInput,
) -> Result<AiDraftDetail, AppError> {
    let user_uuid = require_draft_user(ctx)?.to_owned();
    let draft_kind = check_capability_gate(settings, input.draft_kind.as_deref())?;
    let model_id = validate_non_empty("model_id", &input.model_id)?;
    validate_items(&input.items)?;

    let source_note_id = input
        .source_note_id
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let source_excerpt = input
        .source_excerpt
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    ensure_ai_draft_schema_v3(db).await?;
    let draft_id = Uuid::new_v4().hyphenated().to_string();
    let doc_id = format!("draft:{draft_id}:{}", Uuid::new_v4().simple());
    let expires_at = next_expiry_iso(settings.draft_ttl_days);
    let payload = build_draft_payload(
        &draft_kind,
        &model_id,
        source_excerpt.as_deref(),
        &input.items,
    );

    let owner_app_id = ctx.caller_app_id.clone();
    let new_row = NewDraftRow {
        id: draft_id.clone(),
        owner_app_id,
        user_uuid_id: user_uuid,
        source_note_id,
        couch_doc_id: doc_id.clone(),
        schema_name: String::new(),
        schema_version: 3,
        expires_at,
    };

    save_validated_document(
        db,
        docs,
        "system",
        "ai_draft_payload",
        &doc_id,
        "ai_draft_payload",
        payload,
        move |doc| async move {
            let row = NewDraftRow {
                couch_doc_id: doc.id,
                schema_name: doc.schema_name,
                schema_version: doc.schema_version,
                ..new_row
            };
            drafts_dal::insert_draft(db, &row).await?;
            Ok(())
        },
    )
    .await?;

    let summary = drafts_dal::get_draft(db, &draft_id)
        .await?
        .ok_or_else(|| AppError::Internal("Created AI draft could not be reloaded.".into()))?;

    Ok(AiDraftDetail {
        summary,
        draft_kind,
        model_id,
        source_excerpt,
        items: input.items,
    })
}

pub async fn list_drafts(
    db: &Db,
    ctx: &RequestContext,
    status: Option<String>,
) -> Result<Vec<AiDraftSummary>, AppError> {
    let user_uuid = require_draft_user(ctx)?;
    let status = match status {
        Some(raw) => {
            let trimmed = raw.trim();
            if !DRAFT_STATUSES.contains(&trimmed) {
                return Err(AppError::Validation {
                    text: format!(
                        "Field 'status' must be one of: {}.",
                        DRAFT_STATUSES.join(", ")
                    ),
                    details: Some(json!({ "field": "status" })),
                });
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    let app_filter = (ctx.caller_app_id != TASKS_APP_ID).then_some(ctx.caller_app_id.as_str());
    drafts_dal::list_drafts_for_user(db, user_uuid, app_filter, status.as_deref()).await
}

pub async fn get_draft_detail(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    draft_id: &str,
) -> Result<AiDraftDetail, AppError> {
    let summary = drafts_dal::get_draft(db, draft_id)
        .await?
        .ok_or_else(|| AppError::not_found("AI draft was not found."))?;
    authorize_draft_access(ctx, &summary)?;

    let doc = docs.get_doc(&summary.couch_doc_id).await?;
    let (draft_kind, model_id, source_excerpt, items) =
        extract_draft_payload(doc.as_ref().map(|d| &d.payload));

    Ok(AiDraftDetail {
        summary,
        draft_kind,
        model_id,
        source_excerpt,
        items,
    })
}

pub async fn update_draft(
    db: &Db,
    docs: &dyn DocumentStore,
    settings: &Settings,
    ctx: &RequestContext,
    draft_id: &str,
    input: UpdateDraftInput,
) -> Result<AiDraftDetail, AppError> {
    let existing = drafts_dal::get_draft(db, draft_id)
        .await?
        .ok_or_else(|| AppError::not_found("AI draft was not found."))?;
    authorize_draft_access(ctx, &existing)?;

    if existing.status != "pending_review" {
        return Err(AppError::Conflict {
            code: "draft_not_pending",
            text: format!("AI draft cannot be edited in status '{}'.", existing.status),
            details: Some(json!({ "status": existing.status })),
        });
    }

    let doc = docs.get_doc(&existing.couch_doc_id).await?;
    let (cur_kind, cur_model_id, cur_excerpt, cur_items) =
        extract_draft_payload(doc.as_ref().map(|d| &d.payload));

    let draft_kind = match input.draft_kind.as_deref() {
        Some(k) => check_capability_gate(settings, Some(k))?,
        None => check_capability_gate(settings, Some(&cur_kind))?,
    };
    let model_id = match input.model_id {
        Some(m) => validate_non_empty("model_id", &m)?,
        None => cur_model_id,
    };
    let source_excerpt = match input.source_excerpt {
        Some(Some(s)) => Some(s.trim().to_owned()).filter(|x| !x.is_empty()),
        Some(None) => None,
        None => cur_excerpt,
    };
    let items = input.items.unwrap_or(cur_items);
    validate_items(&items)?;

    ensure_ai_draft_schema_v3(db).await?;
    let new_doc_id = format!("draft:{draft_id}:{}", Uuid::new_v4().simple());
    let new_expires_at = next_expiry_iso(settings.draft_ttl_days);
    let payload = build_draft_payload(&draft_kind, &model_id, source_excerpt.as_deref(), &items);

    let old_doc_id = existing.couch_doc_id.clone();
    let exp_clone = new_expires_at.clone();
    save_validated_document(
        db,
        docs,
        "system",
        "ai_draft_payload",
        &new_doc_id,
        "ai_draft_payload",
        payload,
        move |stored| async move {
            let updated = drafts_dal::update_pending_draft_doc(
                db,
                draft_id,
                &stored.id,
                &stored.schema_name,
                stored.schema_version,
                &exp_clone,
            )
            .await?;
            if !updated {
                return Err(AppError::Conflict {
                    code: "draft_not_pending",
                    text: "AI draft is no longer pending_review.".into(),
                    details: None,
                });
            }
            Ok(())
        },
    )
    .await?;

    let _ = docs.delete_doc(&old_doc_id).await;

    let summary = drafts_dal::get_draft(db, draft_id)
        .await?
        .ok_or_else(|| AppError::not_found("AI draft was not found."))?;

    Ok(AiDraftDetail {
        summary,
        draft_kind,
        model_id,
        source_excerpt,
        items,
    })
}

async fn resolve_target_workspace_id(
    db: &Db,
    ctx: &RequestContext,
    draft: &AiDraftSummary,
    requested_workspace_id: Option<String>,
) -> Result<String, AppError> {
    if let Some(ws_id) = requested_workspace_id {
        load_authorized_workspace(db, ctx, &ws_id, AccessAction::Write).await?;
        return Ok(ws_id);
    }

    if draft.owner_app_id != TASKS_APP_ID {
        let app_workspaces = ws_dal::list_for_app(db, &draft.owner_app_id).await?;
        for ws in app_workspaces {
            if load_authorized_workspace(db, ctx, &ws.id, AccessAction::Write)
                .await
                .is_ok()
            {
                return Ok(ws.id);
            }
        }
        if ctx.caller_app_id != TASKS_APP_ID {
            return Err(AppError::Validation {
                text: "No writable app workspace found; provide workspace_id.".into(),
                details: Some(json!({ "field": "workspace_id" })),
            });
        }
    }

    let user_uuid = require_draft_user(ctx)?;
    let personal = ws_dal::ensure_personal_workspace(db, user_uuid).await?;
    Ok(personal.id)
}

pub async fn apply_draft(
    db: &Db,
    docs: &dyn DocumentStore,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    draft_id: &str,
    input: ApplyDraftInput,
) -> Result<ApplyDraftResult, AppError> {
    let draft = drafts_dal::get_draft(db, draft_id)
        .await?
        .ok_or_else(|| AppError::not_found("AI draft was not found."))?;
    authorize_draft_access(ctx, &draft)?;

    if draft.status != "pending_review" {
        return Err(AppError::Conflict {
            code: "draft_already_resolved",
            text: format!("AI draft cannot be applied in status '{}'.", draft.status),
            details: Some(json!({ "status": draft.status })),
        });
    }

    if let Ok(exp) = DateTime::parse_from_rfc3339(&draft.expires_at)
        && exp <= Utc::now()
    {
        if drafts_dal::transition_draft_status(db, draft_id, "pending_review", "expired").await? {
            let _ = docs.delete_doc(&draft.couch_doc_id).await;
        }
        return Err(AppError::Conflict {
            code: "draft_expired",
            text: "AI draft has expired and cannot be applied.".into(),
            details: None,
        });
    }

    let doc = docs
        .get_doc(&draft.couch_doc_id)
        .await?
        .ok_or_else(|| AppError::Internal("AI draft CouchDB payload is missing.".into()))?;
    let (_, _, _, items) = extract_draft_payload(Some(&doc.payload));
    if items.is_empty() {
        return Err(AppError::Validation {
            text: "AI draft has no items to apply.".into(),
            details: None,
        });
    }

    let chosen_indices: Vec<usize> = match input.selected_indices {
        Some(indices) => {
            if indices.is_empty() {
                return Err(AppError::Validation {
                    text: "Field 'selected_indices' must not be empty.".into(),
                    details: Some(json!({ "field": "selected_indices" })),
                });
            }
            let mut seen = BTreeSet::new();
            let mut unique = Vec::with_capacity(indices.len());
            for idx in indices {
                if idx >= items.len() {
                    return Err(AppError::Validation {
                        text: format!("Draft item index {idx} is out of bounds."),
                        details: Some(json!({ "field": "selected_indices", "index": idx })),
                    });
                }
                if seen.insert(idx) {
                    unique.push(idx);
                }
            }
            unique
        }
        None => (0..items.len()).collect(),
    };

    let default_ws_id = resolve_target_workspace_id(db, ctx, &draft, input.workspace_id).await?;
    let acting_user_uuid = require_draft_user(ctx)?.to_owned();

    // Closed-world pre-check: resolve and verify every item's container & parent before writing.
    struct ResolvedApplyItem {
        item: DraftTaskItem,
        workspace_id: String,
        project_id: Option<String>,
        list_id: Option<String>,
        parent_task_id: Option<String>,
        valid_role_id: Option<String>,
        valid_goal_ids: Vec<String>,
    }

    let mut resolved_items = Vec::with_capacity(chosen_indices.len());
    for idx in chosen_indices {
        let item = items[idx].clone();
        let mut item_ws_id = match item
            .target_workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(ws_id) => {
                if load_authorized_workspace(db, ctx, ws_id, AccessAction::Write)
                    .await
                    .is_ok()
                {
                    ws_id.to_owned()
                } else {
                    default_ws_id.clone()
                }
            }
            None => default_ws_id.clone(),
        };

        let mut item_project_id = item
            .target_project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let mut item_list_id = item
            .target_list_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| input.list_id.clone());
        let mut item_parent_id: Option<String> = None;

        if let Some(pid) = item
            .target_parent_task_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(parent) = tasks_dal::get_task(db, pid).await?
            && load_authorized_workspace(db, ctx, &parent.workspace_id, AccessAction::Write)
                .await
                .is_ok()
        {
            item_ws_id = parent.workspace_id;
            item_project_id = parent.project_id;
            item_list_id = parent.list_id;
            item_parent_id = Some(parent.id);
        } else {
            if let Some(ref lid) = item_list_id {
                if let Some(list) = lists_dal::get_list(db, &item_ws_id, lid).await? {
                    if item_project_id.is_none() {
                        item_project_id = list.project_id;
                    }
                } else {
                    item_list_id = None;
                }
            }
            if let Some(ref pid) = item_project_id
                && structured_dal::get_project(db, &item_ws_id, pid)
                    .await?
                    .is_none()
            {
                item_project_id = None;
            }
        }

        let mut valid_role_id = None;
        for rid in &item.role_ids {
            let trimmed = rid.trim();
            if !trimmed.is_empty()
                && roles_dal::get_role(db, &acting_user_uuid, trimmed)
                    .await?
                    .is_some()
            {
                valid_role_id = Some(trimmed.to_owned());
                break;
            }
        }

        let mut valid_goal_ids = Vec::new();
        let mut seen_goals = BTreeSet::new();
        for gid in &item.goal_ids {
            let trimmed = gid.trim();
            if trimmed.is_empty() || !seen_goals.insert(trimmed.to_owned()) {
                continue;
            }
            if let Some(goal) = goals_dal::get_goal(db, trimmed).await? {
                let allowed = match goal.workspace_id.as_deref() {
                    Some(gws) => {
                        load_authorized_workspace(db, ctx, gws, AccessAction::Write)
                            .await
                            .is_ok()
                    }
                    None => uuids_match(&goal.owner_user_uuid_id, &acting_user_uuid),
                };
                if allowed {
                    valid_goal_ids.push(goal.id);
                }
            }
        }

        resolved_items.push(ResolvedApplyItem {
            item,
            workspace_id: item_ws_id,
            project_id: item_project_id,
            list_id: item_list_id,
            parent_task_id: item_parent_id,
            valid_role_id,
            valid_goal_ids,
        });
    }

    // Claim the draft atomically before creating tasks so concurrent /apply calls return 409.
    if !drafts_dal::transition_draft_status(db, draft_id, "pending_review", "applied").await? {
        return Err(AppError::Conflict {
            code: "draft_already_resolved",
            text: "AI draft was already applied or discarded.".into(),
            details: None,
        });
    }

    let mut created_tasks = Vec::with_capacity(resolved_items.len());
    let mut external_links: Vec<ExternalResourceLink> = Vec::new();

    for resolved in resolved_items {
        let item = resolved.item;
        let subtasks = item.subtasks;
        let created = match tasks_svc::create_task(
            db,
            docs,
            cache,
            ctx,
            &resolved.workspace_id,
            CreateTaskInput {
                title: item.title,
                project_id: resolved.project_id.clone(),
                list_id: resolved.list_id.clone(),
                parent_task_id: resolved.parent_task_id.clone(),
                task_kind: None,
                status: None,
                workflow_flag_id: None,
                priority: item.priority,
                is_important: item.is_important,
                my_day_date: None,
                horizon: None,
                horizon_key: None,
                start_date: item.suggested_start_date,
                due_date: item.suggested_due_date,
                position: None,
                description: item.description,
                checklist: None,
                custom_fields: None,
            },
        )
        .await
        {
            Ok(task) => task,
            Err(err) => {
                if created_tasks.is_empty() {
                    let _ = drafts_dal::transition_draft_status(
                        db,
                        draft_id,
                        "applied",
                        "pending_review",
                    )
                    .await;
                }
                return Err(err);
            }
        };

        if let Some(ref role_id) = resolved.valid_role_id {
            let _ = roles_dal::upsert_binding(
                db,
                &acting_user_uuid,
                "task",
                &created.summary.id,
                role_id,
            )
            .await;
        }
        for goal_id in &resolved.valid_goal_ids {
            let _ = goals_dal::add_goal_link(db, goal_id, "task", &created.summary.id).await;
        }
        if let Some(note_id) = draft.source_note_id.as_deref() {
            let link = drafts_dal::insert_external_resource_link(
                db,
                &created.summary.id,
                &draft.owner_app_id,
                "note",
                note_id,
            )
            .await?;
            external_links.push(link);
        }

        // Create 1-level child subtasks inheriting parent container.
        let parent_id = created.summary.id.clone();
        let parent_ws = created.summary.workspace_id.clone();
        let parent_proj = created.summary.project_id.clone();
        let parent_list = created.summary.list_id.clone();
        created_tasks.push(created);

        for sub in subtasks.into_iter().take(25) {
            let sub_title = sub.title.trim().to_owned();
            if sub_title.is_empty() {
                continue;
            }
            if let Ok(sub_created) = tasks_svc::create_task(
                db,
                docs,
                cache,
                ctx,
                &parent_ws,
                CreateTaskInput {
                    title: sub_title,
                    project_id: parent_proj.clone(),
                    list_id: parent_list.clone(),
                    parent_task_id: Some(parent_id.clone()),
                    task_kind: None,
                    status: None,
                    workflow_flag_id: None,
                    priority: sub.priority,
                    is_important: None,
                    my_day_date: None,
                    horizon: None,
                    horizon_key: None,
                    start_date: None,
                    due_date: sub.suggested_due_date,
                    position: None,
                    description: sub.description,
                    checklist: None,
                    custom_fields: None,
                },
            )
            .await
            {
                if let Some(ref role_id) = resolved.valid_role_id {
                    let _ = roles_dal::upsert_binding(
                        db,
                        &acting_user_uuid,
                        "task",
                        &sub_created.summary.id,
                        role_id,
                    )
                    .await;
                }
                created_tasks.push(sub_created);
            }
        }
    }

    let updated = drafts_dal::get_draft(db, draft_id)
        .await?
        .ok_or_else(|| AppError::not_found("AI draft was not found."))?;

    Ok(ApplyDraftResult {
        draft: updated,
        created_tasks,
        external_links,
    })
}

pub async fn discard_draft(
    db: &Db,
    ctx: &RequestContext,
    draft_id: &str,
) -> Result<AiDraftSummary, AppError> {
    let draft = drafts_dal::get_draft(db, draft_id)
        .await?
        .ok_or_else(|| AppError::not_found("AI draft was not found."))?;
    authorize_draft_access(ctx, &draft)?;

    if draft.status != "pending_review" {
        return Err(AppError::Conflict {
            code: "draft_already_resolved",
            text: format!("AI draft cannot be discarded in status '{}'.", draft.status),
            details: Some(json!({ "status": draft.status })),
        });
    }

    if !drafts_dal::transition_draft_status(db, draft_id, "pending_review", "discarded").await? {
        return Err(AppError::Conflict {
            code: "draft_already_resolved",
            text: "AI draft was already applied or discarded.".into(),
            details: None,
        });
    }

    drafts_dal::get_draft(db, draft_id)
        .await?
        .ok_or_else(|| AppError::not_found("AI draft was not found."))
}

pub struct SearchTasksParams {
    pub q: Option<String>,
    pub workspace_id: Option<String>,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub status: Option<String>,
    pub open_only: bool,
    pub exclude_task_id: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<usize>,
}

/// Paginated on-demand task search (`GET /tasks/search`) for the Parent Task Picker.
pub async fn search_tasks(
    db: &Db,
    ctx: &RequestContext,
    params: SearchTasksParams,
) -> Result<crate::domain::models::drafts::TaskSearchPage, AppError> {
    let user_uuid = require_draft_user(ctx)?.to_owned();
    let _ = ws_dal::ensure_personal_workspace(db, &user_uuid).await?;

    let mut ws_ids = Vec::new();
    let mut ws_names: HashMap<String, String> = HashMap::new();
    if let Some(ws_id) = params
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let (ws, _) = load_authorized_workspace(db, ctx, ws_id, AccessAction::Read).await?;
        ws_names.insert(ws.id.clone(), ws.name);
        ws_ids.push(ws.id);
    } else {
        for ws in ws_dal::list_for_user(db, &user_uuid).await? {
            if load_authorized_workspace(db, ctx, &ws.id, AccessAction::Read)
                .await
                .is_ok()
            {
                ws_names.insert(ws.id.clone(), ws.name);
                ws_ids.push(ws.id);
            }
        }
    }

    let mut project_names: HashMap<String, String> = HashMap::new();
    let mut list_names: HashMap<String, String> = HashMap::new();
    for ws_id in &ws_ids {
        for p in structured_dal::list_projects(db, ws_id).await? {
            project_names.insert(p.id, p.name);
        }
        for l in lists_dal::list_lists(db, ws_id).await? {
            list_names.insert(l.id, l.name);
        }
    }

    let exclude_ids = match params
        .exclude_task_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(root_id) => tasks_dal::collect_subtree_ids(db, root_id).await?,
        None => BTreeSet::new(),
    };

    let offset: usize = params
        .cursor
        .as_deref()
        .and_then(|c| c.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let limit = params.limit.unwrap_or(25).clamp(1, 50);

    let (rows, has_more) = tasks_dal::search_tasks_in_workspaces(
        db,
        &ws_ids,
        params.q.as_deref(),
        params.project_id.as_deref(),
        params.list_id.as_deref(),
        params.status.as_deref(),
        params.open_only,
        &exclude_ids,
        offset,
        limit,
    )
    .await?;

    let items = rows
        .into_iter()
        .map(|(t, subtask_count)| crate::domain::models::drafts::TaskSearchItem {
            id: t.id,
            workspace_name: ws_names
                .get(&t.workspace_id)
                .cloned()
                .unwrap_or_else(|| "Workspace".to_owned()),
            workspace_id: t.workspace_id,
            project_name: t
                .project_id
                .as_ref()
                .and_then(|pid| project_names.get(pid).cloned()),
            project_id: t.project_id,
            list_name: t
                .list_id
                .as_ref()
                .and_then(|lid| list_names.get(lid).cloned()),
            list_id: t.list_id,
            parent_task_id: t.parent_task_id,
            title: t.title,
            status: t.status,
            due_date: t.due_date,
            subtask_count,
        })
        .collect();

    let next_cursor = if has_more {
        Some((offset + limit).to_string())
    } else {
        None
    };

    Ok(crate::domain::models::drafts::TaskSearchPage {
        items,
        next_cursor,
        has_more,
    })
}
