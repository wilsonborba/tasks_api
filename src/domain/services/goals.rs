//! Separate optional Goals (`goals` + `goal_links`), cycle protection, CouchDB vision payloads, and rollup.

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{
    core::{error::AppError, utils::uuids_match},
    dal::{
        local::{
            db::Db,
            goals::{self as goals_dal, GoalRow, NewGoalRow, UpdateGoalRow},
            roles as roles_dal, schemas,
        },
        remote::couchdb::{DocumentStore, save_validated_document},
    },
    domain::{
        models::{
            auth::{ActorType, RequestContext, TASKS_APP_ID},
            planning::{GOAL_TARGET_TYPES, GoalDetail, GoalLink, GoalMilestone, GoalSummary},
        },
        services::{
            policy::AccessAction, tasks::validate_horizon, workspaces::load_authorized_workspace,
        },
    },
};

pub struct CreateGoalInput {
    pub workspace_id: Option<String>,
    pub parent_goal_id: Option<String>,
    pub user_role_id: Option<String>,
    pub title: String,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub target_value: Option<f64>,
    pub current_value: Option<f64>,
    pub unit: Option<String>,
    pub vision: Option<String>,
    pub success_criteria: Option<String>,
    pub milestones: Option<Vec<GoalMilestone>>,
}

pub struct UpdateGoalInput {
    pub parent_goal_id: Option<Option<String>>,
    pub user_role_id: Option<Option<String>>,
    pub title: Option<String>,
    pub horizon: Option<Option<String>>,
    pub horizon_key: Option<Option<String>>,
    pub target_value: Option<Option<f64>>,
    pub current_value: Option<Option<f64>>,
    pub unit: Option<Option<String>>,
    pub vision: Option<Option<String>>,
    pub success_criteria: Option<Option<String>>,
    pub milestones: Option<Vec<GoalMilestone>>,
}

pub fn validate_horizon_filter(
    horizon: Option<String>,
    horizon_key: Option<String>,
) -> Result<(Option<String>, Option<String>), AppError> {
    let horizon = horizon.map(|h| validate_horizon(&h)).transpose()?;
    let horizon_key = horizon_key
        .map(|hk| validate_non_empty("horizon_key", &hk))
        .transpose()?;
    Ok((horizon, horizon_key))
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

fn validate_numeric_targets(
    target_value: Option<f64>,
    current_value: Option<f64>,
) -> Result<(), AppError> {
    if let Some(target) = target_value
        && (!target.is_finite() || target <= 0.0)
    {
        return Err(AppError::Validation {
            text: "Field 'target_value' must be greater than zero.".into(),
            details: Some(json!({ "field": "target_value" })),
        });
    }
    if let Some(current) = current_value
        && (!current.is_finite() || current < 0.0)
    {
        return Err(AppError::Validation {
            text: "Field 'current_value' must not be negative.".into(),
            details: Some(json!({ "field": "current_value" })),
        });
    }
    Ok(())
}

fn build_goal_payload(
    vision: Option<String>,
    success_criteria: Option<String>,
    milestones: Vec<GoalMilestone>,
) -> Option<Value> {
    let mut map = Map::new();
    if let Some(v) = vision {
        map.insert("vision".to_owned(), Value::String(v));
    }
    if let Some(sc) = success_criteria {
        map.insert("success_criteria".to_owned(), Value::String(sc));
    }
    if !milestones.is_empty() {
        map.insert("milestones".to_owned(), json!(milestones));
    }
    (!map.is_empty()).then_some(Value::Object(map))
}

fn extract_goal_body(
    payload: Option<&Value>,
) -> (Option<String>, Option<String>, Vec<GoalMilestone>) {
    let Some(obj) = payload.and_then(Value::as_object) else {
        return (None, None, Vec::new());
    };
    let vision = obj.get("vision").and_then(Value::as_str).map(str::to_owned);
    let success_criteria = obj
        .get("success_criteria")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let milestones = obj
        .get("milestones")
        .and_then(|v| serde_json::from_value::<Vec<GoalMilestone>>(v.clone()).ok())
        .unwrap_or_default();
    (vision, success_criteria, milestones)
}

async fn ensure_goal_payload_schema(db: &Db) -> Result<(), AppError> {
    if schemas::get_latest_published(db, "system", "goal_payload")
        .await?
        .is_none()
    {
        schemas::seed_system_schemas(db).await?;
    }
    Ok(())
}

async fn authorize_goal_access(
    db: &Db,
    ctx: &RequestContext,
    goal: &GoalRow,
    action: AccessAction,
) -> Result<(), AppError> {
    if let Some(ws_id) = goal.workspace_id.as_deref() {
        load_authorized_workspace(db, ctx, ws_id, action).await?;
        return Ok(());
    }

    if ctx.actor.actor_type == ActorType::Agent || ctx.caller_app_id != TASKS_APP_ID {
        return Err(AppError::Forbidden(
            "Personal goals are accessible only to their owning user in the tasks app.".into(),
        ));
    }
    let Some(user_uuid) = ctx.user_uuid_id.as_deref() else {
        return Err(AppError::Unauthorized(
            "A verified user identity is required to access personal goals.".into(),
        ));
    };
    if !uuids_match(&goal.owner_user_uuid_id, user_uuid) {
        return Err(AppError::Forbidden(
            "User does not own this personal goal.".into(),
        ));
    }
    Ok(())
}

fn visible_role_id(ctx: &RequestContext, goal: &GoalRow) -> Option<String> {
    if ctx.actor.actor_type == ActorType::Agent {
        return None;
    }
    if ctx
        .user_uuid_id
        .as_deref()
        .is_some_and(|u| uuids_match(u, &goal.owner_user_uuid_id))
    {
        goal.user_role_id.clone()
    } else {
        None
    }
}

pub(crate) async fn goal_summary_for_ctx(
    db: &Db,
    ctx: &RequestContext,
    row: &GoalRow,
) -> Result<GoalSummary, AppError> {
    let progress = goals_dal::compute_goal_progress(db, row).await?;
    Ok(GoalSummary {
        id: row.id.clone(),
        workspace_id: row.workspace_id.clone(),
        owner_user_uuid_id: row.owner_user_uuid_id.clone(),
        parent_goal_id: row.parent_goal_id.clone(),
        user_role_id: visible_role_id(ctx, row),
        title: row.title.clone(),
        horizon: row.horizon.clone(),
        horizon_key: row.horizon_key.clone(),
        target_value: row.target_value,
        current_value: row.current_value,
        unit: row.unit.clone(),
        visibility: row.visibility.clone(),
        has_body: row.couch_doc_id.is_some(),
        couch_doc_id: row.couch_doc_id.clone(),
        schema_name: row.schema_name.clone(),
        schema_version: row.schema_version,
        progress,
        created_at: row.created_at.clone(),
        updated_at: row.updated_at.clone(),
    })
}

async fn validate_owned_role(db: &Db, ctx: &RequestContext, role_id: &str) -> Result<(), AppError> {
    if ctx.actor.actor_type == ActorType::Agent {
        return Err(AppError::Forbidden(
            "Workspace agents cannot attach personal focus roles.".into(),
        ));
    }
    let user_uuid = ctx.user_uuid_id.as_deref().ok_or_else(|| {
        AppError::Unauthorized(
            "A verified user identity is required to attach a focus role.".into(),
        )
    })?;
    if roles_dal::get_role(db, user_uuid, role_id).await?.is_none() {
        return Err(AppError::not_found("Focus role was not found."));
    }
    Ok(())
}

pub async fn create_goal(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    input: CreateGoalInput,
) -> Result<GoalDetail, AppError> {
    let owner_user_uuid_id = if let Some(ws_id) = input.workspace_id.as_deref() {
        load_authorized_workspace(db, ctx, ws_id, AccessAction::Write).await?;
        ctx.user_uuid_id
            .clone()
            .or_else(|| ctx.actor.on_behalf_of_user_uuid_id.clone())
            .unwrap_or_else(|| ctx.actor.actor_id.clone())
    } else {
        if ctx.actor.actor_type == ActorType::Agent || ctx.caller_app_id != TASKS_APP_ID {
            return Err(AppError::Forbidden(
                "Personal goals require a human user identity in the tasks app.".into(),
            ));
        }
        ctx.user_uuid_id.clone().ok_or_else(|| {
            AppError::Unauthorized(
                "A verified user identity is required to create personal goals.".into(),
            )
        })?
    };

    if let Some(rid) = input.user_role_id.as_deref() {
        validate_owned_role(db, ctx, rid).await?;
    }

    if let Some(pid) = input.parent_goal_id.as_deref() {
        let parent = goals_dal::get_goal(db, pid)
            .await?
            .ok_or_else(|| AppError::Validation {
                text: "Parent goal was not found.".into(),
                details: Some(json!({ "field": "parent_goal_id" })),
            })?;
        authorize_goal_access(db, ctx, &parent, AccessAction::Read).await?;
        goals_dal::verify_no_goal_cycle(db, None, pid).await?;
    }

    let title = validate_non_empty("title", &input.title)?;
    let (horizon, horizon_key) = validate_horizon_filter(input.horizon, input.horizon_key)?;
    validate_numeric_targets(input.target_value, input.current_value)?;
    let unit = input
        .unit
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty());

    let milestones = input.milestones.unwrap_or_default();
    let payload_opt = build_goal_payload(
        input.vision.clone(),
        input.success_criteria.clone(),
        milestones.clone(),
    );

    let goal_id = Uuid::new_v4().hyphenated().to_string();
    let row = if let Some(payload) = payload_opt {
        ensure_goal_payload_schema(db).await?;
        let doc_id = format!("goal:{goal_id}:{}", Uuid::new_v4().simple());
        let new_row = NewGoalRow {
            id: goal_id.clone(),
            workspace_id: input.workspace_id,
            owner_user_uuid_id,
            parent_goal_id: input.parent_goal_id,
            user_role_id: input.user_role_id,
            title,
            horizon,
            horizon_key,
            target_value: input.target_value,
            current_value: input.current_value,
            unit,
            couch_doc_id: None,
            schema_name: None,
            schema_version: None,
        };
        save_validated_document(
            db,
            docs,
            "system",
            "goal_payload",
            &doc_id,
            "goal_payload",
            payload,
            move |doc| async move {
                let row = NewGoalRow {
                    couch_doc_id: Some(doc.id),
                    schema_name: Some(doc.schema_name),
                    schema_version: Some(doc.schema_version),
                    ..new_row
                };
                goals_dal::insert_goal(db, &row).await?;
                Ok(())
            },
        )
        .await?;
        goals_dal::get_goal(db, &goal_id)
            .await?
            .ok_or_else(|| AppError::Internal("Created goal could not be reloaded.".into()))?
    } else {
        let new_row = NewGoalRow {
            id: goal_id,
            workspace_id: input.workspace_id,
            owner_user_uuid_id,
            parent_goal_id: input.parent_goal_id,
            user_role_id: input.user_role_id,
            title,
            horizon,
            horizon_key,
            target_value: input.target_value,
            current_value: input.current_value,
            unit,
            couch_doc_id: None,
            schema_name: None,
            schema_version: None,
        };
        goals_dal::insert_goal(db, &new_row).await?
    };

    let summary = goal_summary_for_ctx(db, ctx, &row).await?;
    Ok(GoalDetail {
        summary,
        vision: input.vision,
        success_criteria: input.success_criteria,
        milestones,
    })
}

pub async fn list_goals(
    db: &Db,
    ctx: &RequestContext,
    horizon: Option<String>,
    horizon_key: Option<String>,
    workspace_id: Option<String>,
) -> Result<Vec<GoalSummary>, AppError> {
    if ctx.caller_app_id == TASKS_APP_ID
        && ctx.actor.actor_type != ActorType::Agent
        && ctx.user_uuid_id.is_none()
    {
        return Err(AppError::Unauthorized(
            "A verified user identity is required to list goals.".into(),
        ));
    }
    if let Some(ws_id) = workspace_id.as_deref() {
        load_authorized_workspace(db, ctx, ws_id, AccessAction::Read).await?;
    }

    let (horizon, horizon_key) = validate_horizon_filter(horizon, horizon_key)?;
    let rows = goals_dal::list_goals_for_user(
        db,
        &ctx.caller_app_id,
        ctx.user_uuid_id.as_deref(),
        ctx.agent_workspace_id.as_deref(),
        horizon.as_deref(),
        horizon_key.as_deref(),
    )
    .await?;

    let mut out = Vec::new();
    for row in rows {
        if let Some(filter_ws) = workspace_id.as_deref()
            && row.workspace_id.as_deref() != Some(filter_ws)
        {
            continue;
        }
        out.push(goal_summary_for_ctx(db, ctx, &row).await?);
    }
    Ok(out)
}

pub async fn get_goal_detail(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    goal_id: &str,
) -> Result<GoalDetail, AppError> {
    let row = goals_dal::get_goal(db, goal_id)
        .await?
        .ok_or_else(|| AppError::not_found("Goal was not found."))?;
    authorize_goal_access(db, ctx, &row, AccessAction::Read).await?;

    let (vision, success_criteria, milestones) = if let Some(doc_id) = &row.couch_doc_id {
        let doc = docs.get_doc(doc_id).await?;
        extract_goal_body(doc.as_ref().map(|d| &d.payload))
    } else {
        (None, None, Vec::new())
    };

    let summary = goal_summary_for_ctx(db, ctx, &row).await?;
    Ok(GoalDetail {
        summary,
        vision,
        success_criteria,
        milestones,
    })
}

pub async fn update_goal(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    goal_id: &str,
    input: UpdateGoalInput,
) -> Result<GoalDetail, AppError> {
    let existing = goals_dal::get_goal(db, goal_id)
        .await?
        .ok_or_else(|| AppError::not_found("Goal was not found."))?;
    authorize_goal_access(db, ctx, &existing, AccessAction::Write).await?;

    let user_role_id = match input.user_role_id {
        Some(role_patch) => {
            if !ctx
                .user_uuid_id
                .as_deref()
                .is_some_and(|u| uuids_match(u, &existing.owner_user_uuid_id))
            {
                return Err(AppError::Forbidden(
                    "Only the goal owner may change its private focus role.".into(),
                ));
            }
            if let Some(rid) = role_patch.as_deref() {
                validate_owned_role(db, ctx, rid).await?;
            }
            role_patch
        }
        None => existing.user_role_id.clone(),
    };

    let parent_goal_id = match input.parent_goal_id {
        Some(Some(pid)) => {
            let parent =
                goals_dal::get_goal(db, &pid)
                    .await?
                    .ok_or_else(|| AppError::Validation {
                        text: "Parent goal was not found.".into(),
                        details: Some(json!({ "field": "parent_goal_id" })),
                    })?;
            authorize_goal_access(db, ctx, &parent, AccessAction::Read).await?;
            goals_dal::verify_no_goal_cycle(db, Some(goal_id), &pid).await?;
            Some(pid)
        }
        Some(None) => None,
        None => existing.parent_goal_id.clone(),
    };

    let title = match input.title {
        Some(t) => validate_non_empty("title", &t)?,
        None => existing.title.clone(),
    };
    let horizon = match input.horizon {
        Some(Some(h)) => Some(validate_horizon(&h)?),
        Some(None) => None,
        None => existing.horizon.clone(),
    };
    let horizon_key = match input.horizon_key {
        Some(Some(hk)) => Some(validate_non_empty("horizon_key", &hk)?),
        Some(None) => None,
        None => existing.horizon_key.clone(),
    };
    let target_value = match input.target_value {
        Some(v) => v,
        None => existing.target_value,
    };
    let current_value = match input.current_value {
        Some(v) => v,
        None => existing.current_value,
    };
    validate_numeric_targets(target_value, current_value)?;
    let unit = match input.unit {
        Some(Some(u)) => Some(u.trim().to_owned()).filter(|s| !s.is_empty()),
        Some(None) => None,
        None => existing.unit.clone(),
    };

    let body_changed =
        input.vision.is_some() || input.success_criteria.is_some() || input.milestones.is_some();
    let (mut vision, mut success_criteria, mut milestones) =
        if let Some(doc_id) = &existing.couch_doc_id {
            let doc = docs.get_doc(doc_id).await?;
            extract_goal_body(doc.as_ref().map(|d| &d.payload))
        } else {
            (None, None, Vec::new())
        };
    if let Some(v) = input.vision {
        vision = v;
    }
    if let Some(sc) = input.success_criteria {
        success_criteria = sc;
    }
    if let Some(ms) = input.milestones {
        milestones = ms;
    }

    let old_doc_id = existing.couch_doc_id.clone();
    let updated = if body_changed {
        if let Some(payload) =
            build_goal_payload(vision.clone(), success_criteria.clone(), milestones.clone())
        {
            ensure_goal_payload_schema(db).await?;
            let doc_id = format!("goal:{goal_id}:{}", Uuid::new_v4().simple());
            let patch = UpdateGoalRow {
                id: goal_id.to_owned(),
                parent_goal_id,
                user_role_id,
                title,
                horizon,
                horizon_key,
                target_value,
                current_value,
                unit,
                couch_doc_id: None,
                schema_name: None,
                schema_version: None,
            };
            save_validated_document(
                db,
                docs,
                "system",
                "goal_payload",
                &doc_id,
                "goal_payload",
                payload,
                move |doc| async move {
                    let row = UpdateGoalRow {
                        couch_doc_id: Some(doc.id),
                        schema_name: Some(doc.schema_name),
                        schema_version: Some(doc.schema_version),
                        ..patch
                    };
                    goals_dal::update_goal(db, &row).await?;
                    Ok(())
                },
            )
            .await?;
            if let Some(prev) = old_doc_id
                && prev != doc_id
            {
                let _ = docs.delete_doc(&prev).await;
            }
            goals_dal::get_goal(db, goal_id)
                .await?
                .ok_or_else(|| AppError::not_found("Goal was not found."))?
        } else {
            let patch = UpdateGoalRow {
                id: goal_id.to_owned(),
                parent_goal_id,
                user_role_id,
                title,
                horizon,
                horizon_key,
                target_value,
                current_value,
                unit,
                couch_doc_id: None,
                schema_name: None,
                schema_version: None,
            };
            let row = goals_dal::update_goal(db, &patch).await?;
            if let Some(prev) = old_doc_id {
                let _ = docs.delete_doc(&prev).await;
            }
            row
        }
    } else {
        let patch = UpdateGoalRow {
            id: goal_id.to_owned(),
            parent_goal_id,
            user_role_id,
            title,
            horizon,
            horizon_key,
            target_value,
            current_value,
            unit,
            couch_doc_id: existing.couch_doc_id,
            schema_name: existing.schema_name,
            schema_version: existing.schema_version,
        };
        goals_dal::update_goal(db, &patch).await?
    };

    let summary = goal_summary_for_ctx(db, ctx, &updated).await?;
    Ok(GoalDetail {
        summary,
        vision,
        success_criteria,
        milestones,
    })
}

pub async fn delete_goal(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    goal_id: &str,
) -> Result<(), AppError> {
    let existing = goals_dal::get_goal(db, goal_id)
        .await?
        .ok_or_else(|| AppError::not_found("Goal was not found."))?;
    authorize_goal_access(db, ctx, &existing, AccessAction::Write).await?;

    if !goals_dal::delete_goal(db, goal_id).await? {
        return Err(AppError::not_found("Goal was not found."));
    }
    if let Some(doc_id) = existing.couch_doc_id {
        let _ = docs.delete_doc(&doc_id).await;
    }
    Ok(())
}

fn validate_goal_target_type(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if !GOAL_TARGET_TYPES.contains(&trimmed) {
        return Err(AppError::Validation {
            text: format!(
                "Field 'target_type' must be one of: {}.",
                GOAL_TARGET_TYPES.join(", ")
            ),
            details: Some(json!({ "field": "target_type" })),
        });
    }
    Ok(trimmed.to_owned())
}

pub async fn add_goal_link(
    db: &Db,
    ctx: &RequestContext,
    goal_id: &str,
    target_type: String,
    target_id: String,
) -> Result<GoalLink, AppError> {
    let goal = goals_dal::get_goal(db, goal_id)
        .await?
        .ok_or_else(|| AppError::not_found("Goal was not found."))?;
    authorize_goal_access(db, ctx, &goal, AccessAction::Write).await?;

    let target_type = validate_goal_target_type(&target_type)?;
    let target_id = validate_non_empty("target_id", &target_id)?;

    let target_ws_id = roles_dal::target_workspace_id(db, &target_type, &target_id)
        .await?
        .ok_or_else(|| AppError::not_found("Target resource was not found."))?;
    load_authorized_workspace(db, ctx, &target_ws_id, AccessAction::Read).await?;

    goals_dal::add_goal_link(db, goal_id, &target_type, &target_id).await
}

pub async fn list_goal_links(
    db: &Db,
    ctx: &RequestContext,
    goal_id: &str,
) -> Result<Vec<GoalLink>, AppError> {
    let goal = goals_dal::get_goal(db, goal_id)
        .await?
        .ok_or_else(|| AppError::not_found("Goal was not found."))?;
    authorize_goal_access(db, ctx, &goal, AccessAction::Read).await?;
    goals_dal::list_goal_links(db, goal_id).await
}

pub async fn remove_goal_link(
    db: &Db,
    ctx: &RequestContext,
    goal_id: &str,
    target_type: String,
    target_id: String,
) -> Result<(), AppError> {
    let goal = goals_dal::get_goal(db, goal_id)
        .await?
        .ok_or_else(|| AppError::not_found("Goal was not found."))?;
    authorize_goal_access(db, ctx, &goal, AccessAction::Write).await?;

    let target_type = validate_goal_target_type(&target_type)?;
    if !goals_dal::remove_goal_link(db, goal_id, &target_type, &target_id).await? {
        return Err(AppError::not_found("Goal link was not found."));
    }
    Ok(())
}
