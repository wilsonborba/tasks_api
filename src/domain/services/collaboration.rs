//! Collaboration services: `workspace_agents`, `task_assignees`, `task_links`, `comments`,
//! immutable `activity_log`, and `external_resource_links`.

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{
    core::error::AppError,
    dal::{
        local::{
            collaboration::{self as dal, NewCommentRow},
            db::Db,
            schemas, tasks as tasks_dal,
        },
        remote::{
            couchdb::{DocumentStore, save_validated_document},
            redis_cache::CacheStore,
        },
    },
    domain::{
        models::{
            auth::{Actor, ActorType, RequestContext},
            collaboration::{
                ActivityEntry, Comment, IssuedWorkspaceAgent, LabeledExternalLink, TASK_LINK_TYPES,
                TaskAssignee, TaskLink, WorkspaceAgent,
            },
            tasks::parse_actor_type,
            workspaces::parse_member_role,
        },
        services::{
            policy::AccessAction,
            tasks::invalidate_task_caches,
            workspaces::{load_authorized_workspace, require_admin_or_owner},
        },
    },
};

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

fn ensure_not_agent(ctx: &RequestContext) -> Result<(), AppError> {
    if ctx.actor.actor_type == ActorType::Agent {
        return Err(AppError::Forbidden(
            "Workspace agents cannot manage or escalate workspace agents.".into(),
        ));
    }
    Ok(())
}

fn validate_agent_id(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    let valid = !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid {
        return Err(AppError::Validation {
            text: "Field 'agent_id' must use 1 to 64 ASCII letters, digits, '-' or '_'.".into(),
            details: Some(json!({ "field": "agent_id" })),
        });
    }
    Ok(trimmed.to_owned())
}

pub async fn list_agents(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<WorkspaceAgent>, AppError> {
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    ensure_not_agent(ctx)?;
    require_admin_or_owner(&ws, ctx, role)?;
    dal::list_agents(db, workspace_id).await
}

pub async fn register_agent(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    agent_id: Option<String>,
    name: String,
    owner_user_uuid_id: Option<String>,
    member_role: String,
) -> Result<IssuedWorkspaceAgent, AppError> {
    ensure_not_agent(ctx)?;
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    let name = validate_non_empty("name", &name)?;
    let agent_id = match agent_id {
        Some(id) => validate_agent_id(&id)?,
        None => Uuid::new_v4().simple().to_string(),
    };
    let parsed_role =
        parse_member_role(member_role.trim()).ok_or_else(|| AppError::Validation {
            text: "Field 'member_role' must be owner, admin, member, or viewer.".into(),
            details: Some(json!({ "field": "member_role" })),
        })?;
    let owner_uuid = match owner_user_uuid_id.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => Uuid::parse_str(raw)
            .map_err(|_| AppError::Validation {
                text: "Field 'owner_user_uuid_id' must be a valid UUID.".into(),
                details: Some(json!({ "field": "owner_user_uuid_id" })),
            })?
            .hyphenated()
            .to_string(),
        _ => ctx
            .user_uuid_id
            .clone()
            .ok_or_else(|| AppError::Validation {
                text: "Field 'owner_user_uuid_id' is required for pure A2A agent registration."
                    .into(),
                details: Some(json!({ "field": "owner_user_uuid_id" })),
            })?,
    };

    let (plaintext_token, token_hash) = dal::generate_agent_token(&agent_id);
    let agent = dal::create_agent(
        db,
        &agent_id,
        workspace_id,
        &name,
        &owner_uuid,
        parsed_role.as_str(),
        &token_hash,
    )
    .await?;

    dal::record_activity(
        db,
        workspace_id,
        None,
        "agent_registered",
        &format!("Registered workspace agent {}", agent.agent_id),
        &ctx.actor,
    )
    .await?;

    Ok(IssuedWorkspaceAgent {
        agent,
        agent_token: plaintext_token,
    })
}

pub async fn rotate_agent_token(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    agent_id: &str,
) -> Result<IssuedWorkspaceAgent, AppError> {
    ensure_not_agent(ctx)?;
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    let (plaintext_token, token_hash) = dal::generate_agent_token(agent_id);
    let agent = dal::rotate_agent_token(db, workspace_id, agent_id, &token_hash)
        .await?
        .ok_or_else(|| AppError::not_found("Active workspace agent was not found."))?;

    dal::record_activity(
        db,
        workspace_id,
        None,
        "agent_rotated",
        &format!("Rotated token for workspace agent {agent_id}"),
        &ctx.actor,
    )
    .await?;

    Ok(IssuedWorkspaceAgent {
        agent,
        agent_token: plaintext_token,
    })
}

pub async fn revoke_agent(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    agent_id: &str,
) -> Result<WorkspaceAgent, AppError> {
    ensure_not_agent(ctx)?;
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    let agent = dal::revoke_agent(db, workspace_id, agent_id)
        .await?
        .ok_or_else(|| AppError::not_found("Workspace agent was not found."))?;

    dal::record_activity(
        db,
        workspace_id,
        None,
        "agent_revoked",
        &format!("Revoked workspace agent {agent_id}"),
        &ctx.actor,
    )
    .await?;

    Ok(agent)
}

pub async fn list_assignees(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<Vec<TaskAssignee>, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;
    dal::list_assignees(db, task_id).await
}

pub async fn assign_actor(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    actor_type_raw: Option<String>,
    actor_id: String,
    on_behalf_of_user_uuid_id: Option<String>,
) -> Result<TaskAssignee, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    let actor_type_str = actor_type_raw.unwrap_or_else(|| "human".to_owned());
    let actor_type =
        parse_actor_type(actor_type_str.trim()).ok_or_else(|| AppError::Validation {
            text: "Field 'actor_type' must be human, agent, or app.".into(),
            details: Some(json!({ "field": "actor_type" })),
        })?;

    let clean_actor_id = match actor_type {
        ActorType::Human => Uuid::parse_str(actor_id.trim())
            .map_err(|_| AppError::Validation {
                text: "Field 'actor_id' must be a valid UUID for human assignees.".into(),
                details: Some(json!({ "field": "actor_id" })),
            })?
            .hyphenated()
            .to_string(),
        ActorType::Agent => {
            let aid = validate_non_empty("actor_id", &actor_id)?;
            let agent =
                dal::get_agent(db, &ws.id, &aid)
                    .await?
                    .ok_or_else(|| AppError::Validation {
                        text: "Agent is not registered in this workspace.".into(),
                        details: Some(json!({ "field": "actor_id" })),
                    })?;
            if agent.is_revoked {
                return Err(AppError::Validation {
                    text: "Cannot assign a revoked workspace agent.".into(),
                    details: Some(json!({ "field": "actor_id" })),
                });
            }
            aid
        }
        ActorType::App => validate_non_empty("actor_id", &actor_id)?,
    };

    let obo = on_behalf_of_user_uuid_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            Uuid::parse_str(raw)
                .map(|u| u.hyphenated().to_string())
                .map_err(|_| AppError::Validation {
                    text: "Field 'on_behalf_of_user_uuid_id' must be a valid UUID.".into(),
                    details: Some(json!({ "field": "on_behalf_of_user_uuid_id" })),
                })
        })
        .transpose()?;

    let assignee = Actor {
        actor_type,
        actor_id: clean_actor_id,
        on_behalf_of_user_uuid_id: obo,
    };
    tasks_dal::add_task_assignee(db, task_id, &assignee).await?;
    dal::record_activity(
        db,
        &ws.id,
        Some(task_id),
        "assignee_added",
        &format!("Assigned {}", assignee.attribution_key()),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;

    let all = dal::list_assignees(db, task_id).await?;
    all.into_iter()
        .find(|a| a.actor_type == assignee.actor_type && a.actor_id == assignee.actor_id)
        .ok_or_else(|| AppError::Internal("Created assignee could not be reloaded.".into()))
}

pub async fn unassign_actor(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    actor_type_raw: &str,
    actor_id: &str,
) -> Result<(), AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;
    if !dal::remove_assignee(db, task_id, actor_type_raw.trim(), actor_id.trim()).await? {
        return Err(AppError::not_found("Task assignee was not found."));
    }
    dal::record_activity(
        db,
        &ws.id,
        Some(task_id),
        "assignee_removed",
        &format!(
            "Removed assignee {}:{}",
            actor_type_raw.trim(),
            actor_id.trim()
        ),
        &ctx.actor,
    )
    .await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(())
}

pub async fn list_task_links(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<Vec<TaskLink>, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;
    dal::list_task_links(db, task_id).await
}

pub async fn add_task_link(
    db: &Db,
    ctx: &RequestContext,
    source_task_id: &str,
    target_task_id: String,
    link_type: String,
) -> Result<TaskLink, AppError> {
    let source = tasks_dal::get_task(db, source_task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &source.workspace_id, AccessAction::Write).await?;

    let target_task_id = validate_non_empty("target_task_id", &target_task_id)?;
    let link_type = link_type.trim().to_owned();
    if !TASK_LINK_TYPES.contains(&link_type.as_str()) {
        return Err(AppError::Validation {
            text: format!(
                "Field 'link_type' must be one of: {}.",
                TASK_LINK_TYPES.join(", ")
            ),
            details: Some(json!({ "field": "link_type" })),
        });
    }
    if target_task_id == source_task_id {
        return Err(AppError::Unprocessable {
            code: "self_link_not_allowed",
            text: "A task cannot link to itself.".into(),
            details: Some(json!({ "task_id": source_task_id })),
        });
    }

    let target = tasks_dal::get_task(db, &target_task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Target task was not found."))?;
    if target.workspace_id != source.workspace_id {
        return Err(AppError::Validation {
            text: "Linked tasks must belong to the same workspace.".into(),
            details: Some(json!({ "field": "target_task_id" })),
        });
    }

    let link = dal::add_task_link(db, source_task_id, &target_task_id, &link_type).await?;
    dal::record_activity(
        db,
        &source.workspace_id,
        Some(source_task_id),
        "link_added",
        &format!("Added '{link_type}' link to task {target_task_id}"),
        &ctx.actor,
    )
    .await?;
    Ok(link)
}

pub async fn remove_task_link(
    db: &Db,
    ctx: &RequestContext,
    source_task_id: &str,
    link_type: &str,
    target_task_id: &str,
) -> Result<(), AppError> {
    let source = tasks_dal::get_task(db, source_task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &source.workspace_id, AccessAction::Write).await?;
    if !dal::remove_task_link(db, source_task_id, target_task_id, link_type).await? {
        return Err(AppError::not_found("Task dependency link was not found."));
    }
    dal::record_activity(
        db,
        &source.workspace_id,
        Some(source_task_id),
        "link_removed",
        &format!("Removed '{link_type}' link to task {target_task_id}"),
        &ctx.actor,
    )
    .await?;
    Ok(())
}

async fn ensure_comment_payload_schema(db: &Db) -> Result<(), AppError> {
    if schemas::get_latest_published(db, "system", "comment_payload")
        .await?
        .is_none()
    {
        schemas::seed_system_schemas(db).await?;
    }
    Ok(())
}

fn build_comment_payload(body: &str, mentions: &[String]) -> Value {
    let mut map = Map::new();
    map.insert("body".to_owned(), Value::String(body.to_owned()));
    if !mentions.is_empty() {
        map.insert("mentions".to_owned(), json!(mentions));
    }
    Value::Object(map)
}

fn extract_comment_payload(payload: Option<&Value>) -> (String, Vec<String>) {
    let Some(obj) = payload.and_then(Value::as_object) else {
        return (String::new(), Vec::new());
    };
    let body = obj
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mentions = obj
        .get("mentions")
        .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
        .unwrap_or_default();
    (body, mentions)
}

fn hydrate_comment(
    row: dal::CommentRow,
    body: String,
    mentions: Vec<String>,
) -> Result<Comment, AppError> {
    let actor_type = parse_actor_type(&row.actor_type).ok_or_else(|| {
        AppError::Internal(format!("Invalid actor_type in comment: {}", row.actor_type))
    })?;
    Ok(Comment {
        id: row.id,
        workspace_id: row.workspace_id,
        task_id: row.task_id,
        actor_type,
        actor_id: row.actor_id,
        on_behalf_of_user_uuid_id: row.on_behalf_of_user_uuid_id,
        body,
        mentions,
        schema_name: row.schema_name,
        schema_version: row.schema_version,
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

pub async fn list_comments(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<Vec<Comment>, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;

    let rows = dal::list_comments(db, task_id).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let doc = docs.get_doc(&row.couch_doc_id).await?;
        let (body, mentions) = extract_comment_payload(doc.as_ref().map(|d| &d.payload));
        out.push(hydrate_comment(row, body, mentions)?);
    }
    Ok(out)
}

pub async fn add_comment(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    task_id: &str,
    body: String,
    mentions: Option<Vec<String>>,
) -> Result<Comment, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    let body = validate_non_empty("body", &body)?;
    let mentions = mentions.unwrap_or_default();
    ensure_comment_payload_schema(db).await?;

    let comment_id = Uuid::new_v4().hyphenated().to_string();
    let comment_id_copy = comment_id.clone();
    let doc_id = format!("comment:{comment_id}:r1");
    let payload = build_comment_payload(&body, &mentions);
    let actor = ctx.actor.clone();
    let ws_id = task.workspace_id.clone();

    save_validated_document(
        db,
        docs,
        "system",
        "comment_payload",
        &doc_id,
        "comment_payload",
        payload,
        move |stored| async move {
            let new_row = NewCommentRow {
                id: comment_id,
                workspace_id: ws_id,
                task_id: task_id.to_owned(),
                actor,
                couch_doc_id: stored.id,
                schema_name: stored.schema_name,
                schema_version: stored.schema_version,
            };
            dal::insert_comment(db, &new_row).await?;
            Ok(())
        },
    )
    .await?;

    let created = dal::get_comment(db, &comment_id_copy)
        .await?
        .ok_or_else(|| AppError::Internal("Created comment could not be reloaded.".into()))?;

    dal::record_activity(
        db,
        &task.workspace_id,
        Some(task_id),
        "comment_added",
        &format!("Added comment {}", created.id),
        &ctx.actor,
    )
    .await?;

    hydrate_comment(created, body, mentions)
}

pub async fn update_comment(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    comment_id: &str,
    body: String,
    mentions: Option<Vec<String>>,
) -> Result<Comment, AppError> {
    let existing = dal::get_comment(db, comment_id)
        .await?
        .ok_or_else(|| AppError::not_found("Comment was not found."))?;
    load_authorized_workspace(db, ctx, &existing.workspace_id, AccessAction::Write).await?;

    let body = validate_non_empty("body", &body)?;
    let mentions = match mentions {
        Some(m) => m,
        None => {
            let prev_doc = docs.get_doc(&existing.couch_doc_id).await?;
            extract_comment_payload(prev_doc.as_ref().map(|d| &d.payload)).1
        }
    };

    ensure_comment_payload_schema(db).await?;
    let new_doc_id = format!("comment:{comment_id}:{}", Uuid::new_v4().simple());
    let payload = build_comment_payload(&body, &mentions);
    let old_doc_id = existing.couch_doc_id.clone();

    save_validated_document(
        db,
        docs,
        "system",
        "comment_payload",
        &new_doc_id,
        "comment_payload",
        payload,
        move |stored| async move {
            let updated = dal::update_comment_doc(
                db,
                comment_id,
                &stored.id,
                &stored.schema_name,
                stored.schema_version,
            )
            .await?;
            if updated.is_none() {
                return Err(AppError::not_found("Comment was not found."));
            }
            Ok(())
        },
    )
    .await?;

    let _ = docs.delete_doc(&old_doc_id).await;
    let updated = dal::get_comment(db, comment_id)
        .await?
        .ok_or_else(|| AppError::not_found("Comment was not found."))?;

    dal::record_activity(
        db,
        &updated.workspace_id,
        Some(&updated.task_id),
        "comment_updated",
        &format!("Updated comment {comment_id}"),
        &ctx.actor,
    )
    .await?;

    hydrate_comment(updated, body, mentions)
}

pub async fn delete_comment(
    db: &Db,
    docs: &dyn DocumentStore,
    ctx: &RequestContext,
    comment_id: &str,
) -> Result<(), AppError> {
    let existing = dal::get_comment(db, comment_id)
        .await?
        .ok_or_else(|| AppError::not_found("Comment was not found."))?;
    load_authorized_workspace(db, ctx, &existing.workspace_id, AccessAction::Write).await?;

    if !dal::delete_comment(db, comment_id).await? {
        return Err(AppError::not_found("Comment was not found."));
    }
    let _ = docs.delete_doc(&existing.couch_doc_id).await;
    dal::record_activity(
        db,
        &existing.workspace_id,
        Some(&existing.task_id),
        "comment_deleted",
        &format!("Deleted comment {comment_id}"),
        &ctx.actor,
    )
    .await?;
    Ok(())
}

pub async fn list_task_activity(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<Vec<ActivityEntry>, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;
    dal::list_task_activity(db, task_id).await
}

pub async fn list_workspace_activity(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<ActivityEntry>, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    dal::list_workspace_activity(db, workspace_id).await
}

pub async fn list_external_links(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<Vec<LabeledExternalLink>, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;
    dal::list_external_links(db, task_id).await
}

pub async fn add_external_link(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
    source_app: String,
    resource_type: String,
    resource_id: String,
    label: Option<String>,
) -> Result<LabeledExternalLink, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    let source_app = validate_non_empty("source_app", &source_app)?;
    let resource_type = validate_non_empty("resource_type", &resource_type)?;
    let resource_id = validate_non_empty("resource_id", &resource_id)?;
    let label = label.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());

    let link = dal::create_external_link(
        db,
        task_id,
        &source_app,
        &resource_type,
        &resource_id,
        label,
    )
    .await?;

    dal::record_activity(
        db,
        &task.workspace_id,
        Some(task_id),
        "external_link_added",
        &format!("Linked {source_app}:{resource_type}:{resource_id}"),
        &ctx.actor,
    )
    .await?;

    Ok(link)
}

pub async fn delete_external_link(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
    link_id: &str,
) -> Result<(), AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    if !dal::delete_external_link(db, task_id, link_id).await? {
        return Err(AppError::not_found("External resource link was not found."));
    }
    dal::record_activity(
        db,
        &task.workspace_id,
        Some(task_id),
        "external_link_removed",
        &format!("Removed external resource link {link_id}"),
        &ctx.actor,
    )
    .await?;
    Ok(())
}
