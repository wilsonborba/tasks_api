//! PostgreSQL and SQLite repositories for `workspace_agents`, `task_assignees`, `task_links`,
//! `comments`, `activity_log`, and `external_resource_links`, plus DB-backed `AgentAuthenticator`.

use std::sync::Arc;

use sha2::{Digest, Sha256};
use sqlx::{Row, any::AnyRow};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::{
    core::error::AppError,
    dal::local::db::{Db, opt, opt_col},
    domain::models::{
        auth::{Actor, AgentAuthFuture, AgentAuthenticator, AuthenticatedAgent},
        collaboration::{
            ActivityEntry, LabeledExternalLink, TaskAssignee, TaskLink, WorkspaceAgent,
        },
        tasks::parse_actor_type,
        workspaces::parse_member_role,
    },
};

fn sha256_hex(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn generate_agent_token(agent_id: &str) -> (String, String) {
    let salt = Uuid::new_v4().simple().to_string();
    let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let plaintext = format!("agt_{agent_id}.{secret}");
    let digest = sha256_hex(&format!("{salt}:{plaintext}"));
    let stored_hash = format!("{salt}${digest}");
    (plaintext, stored_hash)
}

fn verify_agent_token(stored_hash: &str, presented: &str) -> bool {
    let Some((salt, expected_hex)) = stored_hash.split_once('$') else {
        return false;
    };
    let actual_hex = sha256_hex(&format!("{salt}:{presented}"));
    if expected_hex.len() != actual_hex.len() {
        return false;
    }
    bool::from(expected_hex.as_bytes().ct_eq(actual_hex.as_bytes()))
}

/// Real DB-backed agent token authenticator querying `workspace_agents`.
#[derive(Clone)]
pub struct DbAgentAuthenticator {
    db: Arc<Db>,
}

impl DbAgentAuthenticator {
    pub fn new(db: Arc<Db>) -> Self {
        Self { db }
    }
}

impl AgentAuthenticator for DbAgentAuthenticator {
    fn authenticate(&self, token: &str) -> AgentAuthFuture<'_> {
        let token = token.to_owned();
        Box::pin(async move {
            let Some(rest) = token.strip_prefix("agt_") else {
                return Ok(None);
            };
            let Some((agent_id, secret)) = rest.split_once('.') else {
                return Ok(None);
            };
            if agent_id.is_empty() || secret.is_empty() {
                return Ok(None);
            }

            let sql = format!(
                "SELECT agent_id, workspace_id, member_role, token_hash, {} AS revoked_at \
                 FROM workspace_agents WHERE agent_id = $1",
                self.db.opt_text("revoked_at"),
            );
            let row = sqlx::query(&sql)
                .bind(agent_id)
                .fetch_optional(&self.db.pool)
                .await?;
            let Some(row) = row else {
                return Ok(None);
            };
            if opt_col(&row, "revoked_at")?.is_some() {
                return Ok(None);
            }
            let stored_hash: String = row.try_get("token_hash")?;
            if !verify_agent_token(&stored_hash, &token) {
                return Ok(None);
            }
            let role_raw: String = row.try_get("member_role")?;
            let member_role = parse_member_role(&role_raw).ok_or_else(|| {
                AppError::Internal(format!("Unknown agent member_role in DB: {role_raw}"))
            })?;
            Ok(Some(AuthenticatedAgent {
                agent_id: row.try_get("agent_id")?,
                workspace_id: row.try_get("workspace_id")?,
                member_role,
            }))
        })
    }
}

fn agent_select(db: &Db) -> String {
    format!(
        "SELECT agent_id, workspace_id, name, owner_user_uuid_id, member_role, \
         {} AS revoked_at, {} AS created_at FROM workspace_agents",
        db.opt_text("revoked_at"),
        db.text("created_at"),
    )
}

fn agent_from_row(row: &AnyRow) -> Result<WorkspaceAgent, AppError> {
    let role_raw: String = row.try_get("member_role")?;
    let member_role = parse_member_role(&role_raw)
        .ok_or_else(|| AppError::Internal(format!("Unknown agent role in DB: {role_raw}")))?;
    let revoked_at = opt_col(row, "revoked_at")?;
    Ok(WorkspaceAgent {
        agent_id: row.try_get("agent_id")?,
        workspace_id: row.try_get("workspace_id")?,
        name: row.try_get("name")?,
        owner_user_uuid_id: row.try_get("owner_user_uuid_id")?,
        member_role,
        is_revoked: revoked_at.is_some(),
        revoked_at,
        created_at: row.try_get("created_at")?,
    })
}

pub async fn list_agents(db: &Db, workspace_id: &str) -> Result<Vec<WorkspaceAgent>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 ORDER BY created_at, agent_id",
        agent_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(agent_from_row).collect()
}

pub async fn get_agent(
    db: &Db,
    workspace_id: &str,
    agent_id: &str,
) -> Result<Option<WorkspaceAgent>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 AND agent_id = $2",
        agent_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(agent_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(agent_from_row).transpose()
}

pub async fn create_agent(
    db: &Db,
    agent_id: &str,
    workspace_id: &str,
    name: &str,
    owner_user_uuid_id: &str,
    member_role: &str,
    token_hash: &str,
) -> Result<WorkspaceAgent, AppError> {
    let dup = sqlx::query("SELECT agent_id FROM workspace_agents WHERE agent_id = $1")
        .bind(agent_id)
        .fetch_optional(&db.pool)
        .await?;
    if dup.is_some() {
        return Err(AppError::Conflict {
            code: "agent_already_exists",
            text: "An agent with this agent_id already exists.".into(),
            details: Some(serde_json::json!({ "agent_id": agent_id })),
        });
    }

    sqlx::query(
        "INSERT INTO workspace_agents (agent_id, workspace_id, name, owner_user_uuid_id, member_role, token_hash) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(agent_id)
    .bind(workspace_id)
    .bind(name)
    .bind(owner_user_uuid_id)
    .bind(member_role)
    .bind(token_hash)
    .execute(&db.pool)
    .await?;

    get_agent(db, workspace_id, agent_id)
        .await?
        .ok_or_else(|| AppError::Internal("Created workspace agent could not be reloaded.".into()))
}

pub async fn rotate_agent_token(
    db: &Db,
    workspace_id: &str,
    agent_id: &str,
    new_token_hash: &str,
) -> Result<Option<WorkspaceAgent>, AppError> {
    let done = sqlx::query(
        "UPDATE workspace_agents SET token_hash = $1 \
         WHERE workspace_id = $2 AND agent_id = $3 AND revoked_at IS NULL",
    )
    .bind(new_token_hash)
    .bind(workspace_id)
    .bind(agent_id)
    .execute(&db.pool)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_agent(db, workspace_id, agent_id).await
}

pub async fn revoke_agent(
    db: &Db,
    workspace_id: &str,
    agent_id: &str,
) -> Result<Option<WorkspaceAgent>, AppError> {
    let sql = format!(
        "UPDATE workspace_agents SET revoked_at = {} WHERE workspace_id = $1 AND agent_id = $2",
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(agent_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_agent(db, workspace_id, agent_id).await
}

pub async fn list_assignees(db: &Db, task_id: &str) -> Result<Vec<TaskAssignee>, AppError> {
    let sql = format!(
        "SELECT task_id, actor_type, actor_id, {} AS on_behalf_of_user_uuid_id, \
         {} AS assigned_at FROM task_assignees WHERE task_id = $1 ORDER BY assigned_at, actor_type, actor_id",
        db.opt_text("on_behalf_of_user_uuid_id"),
        db.text("assigned_at"),
    );
    let rows = sqlx::query(&sql).bind(task_id).fetch_all(&db.pool).await?;
    rows.iter()
        .map(|r| {
            let at_raw: String = r.try_get("actor_type")?;
            let actor_type = parse_actor_type(&at_raw)
                .ok_or_else(|| AppError::Internal(format!("Invalid actor_type: {at_raw}")))?;
            Ok(TaskAssignee {
                task_id: r.try_get("task_id")?,
                actor_type,
                actor_id: r.try_get("actor_id")?,
                on_behalf_of_user_uuid_id: opt_col(r, "on_behalf_of_user_uuid_id")?,
                assigned_at: r.try_get("assigned_at")?,
            })
        })
        .collect()
}

pub async fn remove_assignee(
    db: &Db,
    task_id: &str,
    actor_type: &str,
    actor_id: &str,
) -> Result<bool, AppError> {
    let done = sqlx::query(
        "DELETE FROM task_assignees WHERE task_id = $1 AND actor_type = $2 AND actor_id = $3",
    )
    .bind(task_id)
    .bind(actor_type)
    .bind(actor_id)
    .execute(&db.pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn list_task_links(db: &Db, task_id: &str) -> Result<Vec<TaskLink>, AppError> {
    let sql = format!(
        "SELECT source_task_id, target_task_id, link_type, {} AS created_at \
         FROM task_links WHERE source_task_id = $1 OR target_task_id = $1 \
         ORDER BY created_at, source_task_id, target_task_id, link_type",
        db.text("created_at"),
    );
    let rows = sqlx::query(&sql).bind(task_id).fetch_all(&db.pool).await?;
    rows.iter()
        .map(|r| {
            Ok(TaskLink {
                source_task_id: r.try_get("source_task_id")?,
                target_task_id: r.try_get("target_task_id")?,
                link_type: r.try_get("link_type")?,
                created_at: r.try_get("created_at")?,
            })
        })
        .collect()
}

pub async fn add_task_link(
    db: &Db,
    source_task_id: &str,
    target_task_id: &str,
    link_type: &str,
) -> Result<TaskLink, AppError> {
    let dup = sqlx::query(
        "SELECT 1 FROM task_links WHERE source_task_id = $1 AND target_task_id = $2 AND link_type = $3",
    )
    .bind(source_task_id)
    .bind(target_task_id)
    .bind(link_type)
    .fetch_optional(&db.pool)
    .await?;
    if dup.is_some() {
        return Err(AppError::Conflict {
            code: "task_link_exists",
            text: "This task dependency link already exists.".into(),
            details: None,
        });
    }

    sqlx::query(
        "INSERT INTO task_links (source_task_id, target_task_id, link_type) VALUES ($1, $2, $3)",
    )
    .bind(source_task_id)
    .bind(target_task_id)
    .bind(link_type)
    .execute(&db.pool)
    .await?;

    let sql = format!(
        "SELECT source_task_id, target_task_id, link_type, {} AS created_at \
         FROM task_links WHERE source_task_id = $1 AND target_task_id = $2 AND link_type = $3",
        db.text("created_at"),
    );
    let r = sqlx::query(&sql)
        .bind(source_task_id)
        .bind(target_task_id)
        .bind(link_type)
        .fetch_one(&db.pool)
        .await?;
    Ok(TaskLink {
        source_task_id: r.try_get("source_task_id")?,
        target_task_id: r.try_get("target_task_id")?,
        link_type: r.try_get("link_type")?,
        created_at: r.try_get("created_at")?,
    })
}

pub async fn remove_task_link(
    db: &Db,
    source_task_id: &str,
    target_task_id: &str,
    link_type: &str,
) -> Result<bool, AppError> {
    let done = sqlx::query(
        "DELETE FROM task_links WHERE source_task_id = $1 AND target_task_id = $2 AND link_type = $3",
    )
    .bind(source_task_id)
    .bind(target_task_id)
    .bind(link_type)
    .execute(&db.pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

#[derive(Debug, Clone)]
pub struct CommentRow {
    pub id: String,
    pub workspace_id: String,
    pub task_id: String,
    pub actor_type: String,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
    pub couch_doc_id: String,
    pub schema_name: String,
    pub schema_version: i64,
    pub created_at: String,
    pub updated_at: String,
}

fn comment_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, task_id, actor_type, actor_id, \
         {} AS on_behalf_of_user_uuid_id, couch_doc_id, schema_name, \
         CAST(schema_version AS BIGINT) AS schema_version, \
         {} AS created_at, {} AS updated_at FROM comments",
        db.opt_text("on_behalf_of_user_uuid_id"),
        db.text("created_at"),
        db.text("updated_at"),
    )
}

fn comment_from_row(row: &AnyRow) -> Result<CommentRow, AppError> {
    Ok(CommentRow {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        task_id: row.try_get("task_id")?,
        actor_type: row.try_get("actor_type")?,
        actor_id: row.try_get("actor_id")?,
        on_behalf_of_user_uuid_id: opt_col(row, "on_behalf_of_user_uuid_id")?,
        couch_doc_id: row.try_get("couch_doc_id")?,
        schema_name: row.try_get("schema_name")?,
        schema_version: row.try_get("schema_version")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub struct NewCommentRow {
    pub id: String,
    pub workspace_id: String,
    pub task_id: String,
    pub actor: Actor,
    pub couch_doc_id: String,
    pub schema_name: String,
    pub schema_version: i64,
}

pub async fn insert_comment(db: &Db, row: &NewCommentRow) -> Result<CommentRow, AppError> {
    let sql = format!(
        "INSERT INTO comments (id, workspace_id, task_id, actor_type, actor_id, \
         on_behalf_of_user_uuid_id, couch_doc_id, schema_name, schema_version) \
         VALUES ($1, $2, $3, $4, $5, {}, $7, $8, $9)",
        db.opt_in(6),
    );
    sqlx::query(&sql)
        .bind(&row.id)
        .bind(&row.workspace_id)
        .bind(&row.task_id)
        .bind(row.actor.actor_type.as_str())
        .bind(&row.actor.actor_id)
        .bind(opt(&row.actor.on_behalf_of_user_uuid_id))
        .bind(&row.couch_doc_id)
        .bind(&row.schema_name)
        .bind(row.schema_version)
        .execute(&db.pool)
        .await?;

    get_comment(db, &row.id)
        .await?
        .ok_or_else(|| AppError::Internal("Created comment could not be reloaded.".into()))
}

pub async fn get_comment(db: &Db, comment_id: &str) -> Result<Option<CommentRow>, AppError> {
    let sql = format!("{} WHERE id = $1", comment_select(db));
    let row = sqlx::query(&sql)
        .bind(comment_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(comment_from_row).transpose()
}

pub async fn list_comments(db: &Db, task_id: &str) -> Result<Vec<CommentRow>, AppError> {
    let sql = format!(
        "{} WHERE task_id = $1 ORDER BY created_at ASC, id ASC",
        comment_select(db)
    );
    let rows = sqlx::query(&sql).bind(task_id).fetch_all(&db.pool).await?;
    rows.iter().map(comment_from_row).collect()
}

pub async fn update_comment_doc(
    db: &Db,
    comment_id: &str,
    couch_doc_id: &str,
    schema_name: &str,
    schema_version: i64,
) -> Result<Option<CommentRow>, AppError> {
    let sql = format!(
        "UPDATE comments SET couch_doc_id = $1, schema_name = $2, schema_version = $3, \
         updated_at = {} WHERE id = $4",
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(couch_doc_id)
        .bind(schema_name)
        .bind(schema_version)
        .bind(comment_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_comment(db, comment_id).await
}

pub async fn delete_comment(db: &Db, comment_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM comments WHERE id = $1")
        .bind(comment_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn record_activity(
    db: &Db,
    workspace_id: &str,
    task_id: Option<&str>,
    event_type: &str,
    summary: &str,
    actor: &Actor,
) -> Result<ActivityEntry, AppError> {
    let id = Uuid::new_v4().hyphenated().to_string();
    let task_opt = task_id.map(str::to_owned);
    let sql = format!(
        "INSERT INTO activity_log (id, workspace_id, task_id, event_type, summary, \
         actor_type, actor_id, on_behalf_of_user_uuid_id) \
         VALUES ($1, $2, {}, $4, $5, $6, $7, {})",
        db.opt_in(3),
        db.opt_in(8),
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(workspace_id)
        .bind(opt(&task_opt))
        .bind(event_type)
        .bind(summary)
        .bind(actor.actor_type.as_str())
        .bind(&actor.actor_id)
        .bind(opt(&actor.on_behalf_of_user_uuid_id))
        .execute(&db.pool)
        .await?;

    let read_sql = format!(
        "SELECT id, workspace_id, {} AS task_id, event_type, summary, actor_type, actor_id, \
         {} AS on_behalf_of_user_uuid_id, {} AS created_at FROM activity_log WHERE id = $1",
        db.opt_text("task_id"),
        db.opt_text("on_behalf_of_user_uuid_id"),
        db.text("created_at"),
    );
    let r = sqlx::query(&read_sql).bind(&id).fetch_one(&db.pool).await?;
    activity_from_row(&r)
}

fn activity_from_row(r: &AnyRow) -> Result<ActivityEntry, AppError> {
    let at_raw: String = r.try_get("actor_type")?;
    let actor_type = parse_actor_type(&at_raw).ok_or_else(|| {
        AppError::Internal(format!("Invalid actor_type in activity_log: {at_raw}"))
    })?;
    Ok(ActivityEntry {
        id: r.try_get("id")?,
        workspace_id: r.try_get("workspace_id")?,
        task_id: opt_col(r, "task_id")?,
        event_type: r.try_get("event_type")?,
        summary: r.try_get("summary")?,
        actor_type,
        actor_id: r.try_get("actor_id")?,
        on_behalf_of_user_uuid_id: opt_col(r, "on_behalf_of_user_uuid_id")?,
        created_at: r.try_get("created_at")?,
    })
}

pub async fn list_task_activity(db: &Db, task_id: &str) -> Result<Vec<ActivityEntry>, AppError> {
    let sql = format!(
        "SELECT id, workspace_id, {} AS task_id, event_type, summary, actor_type, actor_id, \
         {} AS on_behalf_of_user_uuid_id, {} AS created_at FROM activity_log \
         WHERE task_id = $1 ORDER BY created_at ASC, id ASC",
        db.opt_text("task_id"),
        db.opt_text("on_behalf_of_user_uuid_id"),
        db.text("created_at"),
    );
    let rows = sqlx::query(&sql).bind(task_id).fetch_all(&db.pool).await?;
    rows.iter().map(activity_from_row).collect()
}

pub async fn list_workspace_activity(
    db: &Db,
    workspace_id: &str,
) -> Result<Vec<ActivityEntry>, AppError> {
    let sql = format!(
        "SELECT id, workspace_id, {} AS task_id, event_type, summary, actor_type, actor_id, \
         {} AS on_behalf_of_user_uuid_id, {} AS created_at FROM activity_log \
         WHERE workspace_id = $1 ORDER BY created_at ASC, id ASC",
        db.opt_text("task_id"),
        db.opt_text("on_behalf_of_user_uuid_id"),
        db.text("created_at"),
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(activity_from_row).collect()
}

fn ext_link_select(db: &Db) -> String {
    format!(
        "SELECT id, task_id, source_app, resource_type, resource_id, {} AS label, \
         {} AS created_at FROM external_resource_links",
        db.opt_text("label"),
        db.text("created_at"),
    )
}

fn ext_link_from_row(r: &AnyRow) -> Result<LabeledExternalLink, AppError> {
    Ok(LabeledExternalLink {
        id: r.try_get("id")?,
        task_id: r.try_get("task_id")?,
        source_app: r.try_get("source_app")?,
        resource_type: r.try_get("resource_type")?,
        resource_id: r.try_get("resource_id")?,
        label: opt_col(r, "label")?,
        created_at: r.try_get("created_at")?,
    })
}

pub async fn list_external_links(
    db: &Db,
    task_id: &str,
) -> Result<Vec<LabeledExternalLink>, AppError> {
    let sql = format!(
        "{} WHERE task_id = $1 ORDER BY created_at ASC, id ASC",
        ext_link_select(db)
    );
    let rows = sqlx::query(&sql).bind(task_id).fetch_all(&db.pool).await?;
    rows.iter().map(ext_link_from_row).collect()
}

pub async fn get_external_link(
    db: &Db,
    link_id: &str,
) -> Result<Option<LabeledExternalLink>, AppError> {
    let sql = format!("{} WHERE id = $1", ext_link_select(db));
    let row = sqlx::query(&sql)
        .bind(link_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(ext_link_from_row).transpose()
}

pub async fn create_external_link(
    db: &Db,
    task_id: &str,
    source_app: &str,
    resource_type: &str,
    resource_id: &str,
    label: Option<String>,
) -> Result<LabeledExternalLink, AppError> {
    let dup = sqlx::query(
        "SELECT id FROM external_resource_links \
         WHERE task_id = $1 AND source_app = $2 AND resource_type = $3 AND resource_id = $4",
    )
    .bind(task_id)
    .bind(source_app)
    .bind(resource_type)
    .bind(resource_id)
    .fetch_optional(&db.pool)
    .await?;
    if dup.is_some() {
        return Err(AppError::Conflict {
            code: "external_link_exists",
            text: "This external resource link already exists on the task.".into(),
            details: None,
        });
    }

    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO external_resource_links (id, task_id, source_app, resource_type, resource_id, label) \
         VALUES ($1, $2, $3, $4, $5, {})",
        db.opt_in(6),
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(task_id)
        .bind(source_app)
        .bind(resource_type)
        .bind(resource_id)
        .bind(opt(&label))
        .execute(&db.pool)
        .await?;

    get_external_link(db, &id)
        .await?
        .ok_or_else(|| AppError::Internal("Created external link could not be reloaded.".into()))
}

pub async fn delete_external_link(db: &Db, task_id: &str, link_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM external_resource_links WHERE id = $1 AND task_id = $2")
        .bind(link_id)
        .bind(task_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}
