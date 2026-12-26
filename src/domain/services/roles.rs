//! Private personal focus roles (`user_roles`), bindings, 4-level inheritance, and horizon planning views.

use std::collections::{BTreeMap, HashMap};

use serde_json::json;

use crate::{
    core::error::AppError,
    dal::local::{db::Db, goals as goals_dal, roles as roles_dal, tasks as tasks_dal},
    domain::{
        models::{
            auth::{ActorType, RequestContext},
            planning::{ROLE_TARGET_TYPES, RolePlanningBucket, UserRole, UserRoleBinding},
            tasks::{SmartView, TaskSummary},
        },
        services::{
            goals::{goal_summary_for_ctx, validate_horizon_filter},
            policy::AccessAction,
            workspaces::load_authorized_workspace,
        },
    },
};

pub struct UpdateRoleInput {
    pub name: Option<String>,
    pub description: Option<Option<String>>,
}

fn require_human_user(ctx: &RequestContext) -> Result<&str, AppError> {
    if ctx.actor.actor_type == ActorType::Agent {
        return Err(AppError::Forbidden(
            "Workspace agents cannot access private personal focus roles.".into(),
        ));
    }
    ctx.user_uuid_id.as_deref().ok_or_else(|| {
        AppError::Unauthorized("A verified user identity is required for focus roles.".into())
    })
}

fn validate_role_name(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation {
            text: "Field 'name' must not be empty.".into(),
            details: Some(json!({ "field": "name" })),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_target_type(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if !ROLE_TARGET_TYPES.contains(&trimmed) {
        return Err(AppError::Validation {
            text: format!(
                "Field 'target_type' must be one of: {}.",
                ROLE_TARGET_TYPES.join(", ")
            ),
            details: Some(json!({ "field": "target_type" })),
        });
    }
    Ok(trimmed.to_owned())
}

pub async fn list_roles(db: &Db, ctx: &RequestContext) -> Result<Vec<UserRole>, AppError> {
    let user_uuid = require_human_user(ctx)?;
    roles_dal::list_roles(db, user_uuid).await
}

pub async fn create_role(
    db: &Db,
    ctx: &RequestContext,
    name: String,
    description: Option<String>,
) -> Result<UserRole, AppError> {
    let user_uuid = require_human_user(ctx)?;
    let name = validate_role_name(&name)?;
    let desc = description
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty());
    roles_dal::create_role(db, user_uuid, &name, desc).await
}

pub async fn update_role(
    db: &Db,
    ctx: &RequestContext,
    role_id: &str,
    input: UpdateRoleInput,
) -> Result<UserRole, AppError> {
    let user_uuid = require_human_user(ctx)?;
    let existing = roles_dal::get_role(db, user_uuid, role_id)
        .await?
        .ok_or_else(|| AppError::not_found("Focus role was not found."))?;
    let name = match input.name {
        Some(n) => validate_role_name(&n)?,
        None => existing.name,
    };
    let description = match input.description {
        Some(Some(d)) => Some(d.trim().to_owned()).filter(|s| !s.is_empty()),
        Some(None) => None,
        None => existing.description,
    };
    roles_dal::update_role(db, user_uuid, role_id, &name, description)
        .await?
        .ok_or_else(|| AppError::not_found("Focus role was not found."))
}

pub async fn delete_role(db: &Db, ctx: &RequestContext, role_id: &str) -> Result<(), AppError> {
    let user_uuid = require_human_user(ctx)?;
    if !roles_dal::delete_role(db, user_uuid, role_id).await? {
        return Err(AppError::not_found("Focus role was not found."));
    }
    Ok(())
}

pub async fn list_bindings(
    db: &Db,
    ctx: &RequestContext,
) -> Result<Vec<UserRoleBinding>, AppError> {
    let user_uuid = require_human_user(ctx)?;
    roles_dal::list_bindings(db, user_uuid).await
}

pub async fn set_binding(
    db: &Db,
    ctx: &RequestContext,
    target_type: String,
    target_id: String,
    user_role_id: String,
) -> Result<UserRoleBinding, AppError> {
    let user_uuid = require_human_user(ctx)?;
    let target_type = validate_target_type(&target_type)?;
    let target_id = target_id.trim().to_owned();
    if target_id.is_empty() {
        return Err(AppError::Validation {
            text: "Field 'target_id' must not be empty.".into(),
            details: Some(json!({ "field": "target_id" })),
        });
    }

    if roles_dal::get_role(db, user_uuid, &user_role_id)
        .await?
        .is_none()
    {
        return Err(AppError::not_found("Focus role was not found."));
    }

    let ws_id = roles_dal::target_workspace_id(db, &target_type, &target_id)
        .await?
        .ok_or_else(|| AppError::not_found("Target resource was not found."))?;
    load_authorized_workspace(db, ctx, &ws_id, AccessAction::Read).await?;

    roles_dal::upsert_binding(db, user_uuid, &target_type, &target_id, &user_role_id).await
}

pub async fn remove_binding(
    db: &Db,
    ctx: &RequestContext,
    target_type: String,
    target_id: String,
) -> Result<(), AppError> {
    let user_uuid = require_human_user(ctx)?;
    let target_type = validate_target_type(&target_type)?;
    if !roles_dal::delete_binding(db, user_uuid, &target_type, &target_id).await? {
        return Err(AppError::not_found("Role binding was not found."));
    }
    Ok(())
}

/// Resolve effective personal focus role using 4-level precedence:
/// Task > List > Project > Workspace.
pub fn resolve_effective_role(
    roles_by_id: &HashMap<String, UserRole>,
    bindings: &HashMap<(String, String), String>,
    task: &TaskSummary,
) -> Option<UserRole> {
    let mut candidates: Vec<(&str, &str)> = Vec::with_capacity(4);
    candidates.push(("task", &task.id));
    if let Some(lid) = task.list_id.as_deref() {
        candidates.push(("list", lid));
    }
    if let Some(pid) = task.project_id.as_deref() {
        candidates.push(("project", pid));
    }
    candidates.push(("workspace", &task.workspace_id));

    for (t_type, t_id) in candidates {
        if let Some(role_id) = bindings.get(&(t_type.to_owned(), t_id.to_owned()))
            && let Some(role) = roles_by_id.get(role_id)
        {
            return Some(role.clone());
        }
    }
    None
}

/// List caller's permitted tasks and goals filtered by optional horizon + horizon_key and grouped by effective role.
pub async fn planning_by_role(
    db: &Db,
    ctx: &RequestContext,
    horizon: Option<String>,
    horizon_key: Option<String>,
) -> Result<Vec<RolePlanningBucket>, AppError> {
    let user_uuid = require_human_user(ctx)?;
    let (horizon, horizon_key) = validate_horizon_filter(horizon, horizon_key)?;

    let roles = roles_dal::list_roles(db, user_uuid).await?;
    let roles_by_id: HashMap<String, UserRole> =
        roles.iter().cloned().map(|r| (r.id.clone(), r)).collect();
    let bindings = roles_dal::bindings_map(db, user_uuid).await?;

    let scope = tasks_dal::TaskQueryScope {
        workspace_id: None,
        caller_app_id: &ctx.caller_app_id,
        user_uuid_id: ctx.user_uuid_id.as_deref(),
        agent_workspace_id: None,
        view: SmartView::All,
        today: "",
        assignee_actor_type: ctx.actor.actor_type.as_str(),
        assignee_actor_id: Some(user_uuid),
        project_id: None,
        list_id: None,
        parent_task_id: None,
        task_kind: None,
        status: None,
        workflow_flag_id: None,
        tag_id: None,
        horizon: horizon.as_deref(),
        horizon_key: horizon_key.as_deref(),
        cursor: None,
        limit: 500,
    };
    let (tasks, _) = tasks_dal::query_tasks(db, &scope).await?;
    let goal_rows = goals_dal::list_goals_for_user(
        db,
        &ctx.caller_app_id,
        ctx.user_uuid_id.as_deref(),
        None,
        horizon.as_deref(),
        horizon_key.as_deref(),
    )
    .await?;

    let mut buckets: BTreeMap<String, RolePlanningBucket> = BTreeMap::new();
    for role in &roles {
        buckets.insert(
            role.id.clone(),
            RolePlanningBucket {
                role_key: role.id.clone(),
                user_role: Some(role.clone()),
                tasks: Vec::new(),
                goals: Vec::new(),
            },
        );
    }

    for task in tasks {
        let effective = resolve_effective_role(&roles_by_id, &bindings, &task);
        let key = effective
            .as_ref()
            .map_or_else(|| "unassigned".to_owned(), |r| r.id.clone());
        buckets
            .entry(key.clone())
            .or_insert_with(|| RolePlanningBucket {
                role_key: key,
                user_role: effective,
                tasks: Vec::new(),
                goals: Vec::new(),
            })
            .tasks
            .push(task);
    }

    for row in goal_rows {
        let summary = goal_summary_for_ctx(db, ctx, &row).await?;
        let effective = if let Some(rid) = summary.user_role_id.as_deref() {
            roles_by_id.get(rid).cloned()
        } else if let Some(ws_id) = row.workspace_id.as_deref() {
            bindings
                .get(&("workspace".to_owned(), ws_id.to_owned()))
                .and_then(|rid| roles_by_id.get(rid).cloned())
        } else {
            None
        };
        let key = effective
            .as_ref()
            .map_or_else(|| "unassigned".to_owned(), |r| r.id.clone());
        buckets
            .entry(key.clone())
            .or_insert_with(|| RolePlanningBucket {
                role_key: key,
                user_role: effective,
                tasks: Vec::new(),
                goals: Vec::new(),
            })
            .goals
            .push(summary);
    }

    let mut result = Vec::new();
    for role in roles {
        if let Some(bucket) = buckets.remove(&role.id) {
            result.push(bucket);
        }
    }
    if let Some(unassigned) = buckets.remove("unassigned") {
        result.push(unassigned);
    }
    Ok(result)
}
