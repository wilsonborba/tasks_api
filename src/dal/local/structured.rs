//! PostgreSQL and SQLite repositories for `projects`, project `sections`, `workflow_flags`, `tags`, `task_tags`, and atomic sequential `human_key` allocation.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use sqlx::{Row, any::AnyRow};
use uuid::Uuid;

use crate::{
    core::error::AppError,
    dal::local::db::{Db, Dialect, opt, opt_col},
    domain::models::structured::{Project, Section, Tag, WorkflowFlag},
};

fn project_locks() -> &'static Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn project_key_lock(project_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut guard = project_locks().lock().unwrap();
    guard
        .entry(project_id.to_owned())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

fn project_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, {} AS key_prefix, name, visibility, \
         CAST(position AS BIGINT) AS position, {} AS created_at, {} AS updated_at \
         FROM projects",
        db.opt_text("key_prefix"),
        db.text("created_at"),
        db.text("updated_at"),
    )
}

fn project_from_row(row: &AnyRow) -> Result<Project, AppError> {
    Ok(Project {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        key_prefix: opt_col(row, "key_prefix")?,
        name: row.try_get("name")?,
        visibility: row.try_get("visibility")?,
        position: row.try_get("position")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn section_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, {} AS project_id, {} AS list_group_id, name, visibility, \
         CAST(position AS BIGINT) AS position, {} AS created_at, {} AS updated_at \
         FROM lists",
        db.opt_text("project_id"),
        db.opt_text("list_group_id"),
        db.text("created_at"),
        db.text("updated_at"),
    )
}

fn section_from_row(row: &AnyRow) -> Result<Section, AppError> {
    Ok(Section {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        project_id: opt_col(row, "project_id")?.unwrap_or_default(),
        list_group_id: opt_col(row, "list_group_id")?,
        name: row.try_get("name")?,
        visibility: row.try_get("visibility")?,
        position: row.try_get("position")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn workflow_flag_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, name, {} AS bound_status, \
         CAST(position AS BIGINT) AS position, {} AS created_at FROM workflow_flags",
        db.opt_text("bound_status"),
        db.text("created_at"),
    )
}

fn workflow_flag_from_row(row: &AnyRow) -> Result<WorkflowFlag, AppError> {
    Ok(WorkflowFlag {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        name: row.try_get("name")?,
        bound_status: opt_col(row, "bound_status")?,
        position: row.try_get("position")?,
        created_at: row.try_get("created_at")?,
    })
}

fn tag_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, name, {} AS created_at FROM tags",
        db.text("created_at"),
    )
}

fn tag_from_row(row: &AnyRow) -> Result<Tag, AppError> {
    Ok(Tag {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        name: row.try_get("name")?,
        created_at: row.try_get("created_at")?,
    })
}

pub async fn list_projects(db: &Db, workspace_id: &str) -> Result<Vec<Project>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 ORDER BY position, created_at, id",
        project_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(project_from_row).collect()
}

pub async fn get_project(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
) -> Result<Option<Project>, AppError> {
    let sql = format!("{} WHERE id = $1 AND workspace_id = $2", project_select(db));
    let row = sqlx::query(&sql)
        .bind(project_id)
        .bind(workspace_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(project_from_row).transpose()
}

pub async fn ensure_unique_key_prefix(
    db: &Db,
    workspace_id: &str,
    key_prefix: &str,
    exclude_project_id: Option<&str>,
) -> Result<(), AppError> {
    let existing = match exclude_project_id {
        Some(ex) => sqlx::query(
            "SELECT id FROM projects WHERE workspace_id = $1 AND key_prefix = $2 AND id <> $3 LIMIT 1",
        )
        .bind(workspace_id)
        .bind(key_prefix)
        .bind(ex)
        .fetch_optional(&db.pool)
        .await?,
        None => sqlx::query(
            "SELECT id FROM projects WHERE workspace_id = $1 AND key_prefix = $2 LIMIT 1",
        )
        .bind(workspace_id)
        .bind(key_prefix)
        .fetch_optional(&db.pool)
        .await?,
    };
    if existing.is_some() {
        return Err(AppError::Conflict {
            code: "project_key_conflict",
            text: format!("Project key_prefix '{key_prefix}' already exists in this workspace."),
            details: Some(serde_json::json!({ "key_prefix": key_prefix })),
        });
    }
    Ok(())
}

pub async fn create_project(
    db: &Db,
    workspace_id: &str,
    key_prefix: Option<String>,
    name: &str,
    visibility: &str,
    position: i64,
) -> Result<Project, AppError> {
    if let Some(kp) = key_prefix.as_deref() {
        ensure_unique_key_prefix(db, workspace_id, kp, None).await?;
    }
    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO projects (id, workspace_id, key_prefix, name, visibility, position) \
         VALUES ($1, $2, {}, $4, $5, $6)",
        db.opt_in(3)
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(workspace_id)
        .bind(opt(&key_prefix))
        .bind(name)
        .bind(visibility)
        .bind(position)
        .execute(&db.pool)
        .await?;
    get_project(db, workspace_id, &id)
        .await?
        .ok_or_else(|| AppError::Internal("Created project could not be reloaded.".into()))
}

pub async fn update_project(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
    key_prefix: Option<String>,
    name: &str,
    visibility: &str,
    position: i64,
) -> Result<Option<Project>, AppError> {
    if let Some(kp) = key_prefix.as_deref() {
        ensure_unique_key_prefix(db, workspace_id, kp, Some(project_id)).await?;
    }
    let sql = format!(
        "UPDATE projects SET key_prefix = {}, name = $2, visibility = $3, position = $4, \
         updated_at = {} WHERE id = $5 AND workspace_id = $6",
        db.opt_in(1),
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(opt(&key_prefix))
        .bind(name)
        .bind(visibility)
        .bind(position)
        .bind(project_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_project(db, workspace_id, project_id).await
}

pub async fn delete_project(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM projects WHERE id = $1 AND workspace_id = $2")
        .bind(project_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Compute next sequential human key (`<PREFIX>-1`, `<PREFIX>-2`, ...) for a project.
/// Callers MUST hold `project_key_lock(project_id)` across key computation and task persistence.
pub async fn compute_next_human_key(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
) -> Result<Option<String>, AppError> {
    let Some(project) = get_project(db, workspace_id, project_id).await? else {
        return Err(AppError::not_found("Project was not found."));
    };
    let Some(prefix) = project.key_prefix else {
        return Ok(None);
    };

    if db.dialect == Dialect::Postgres {
        let _ = sqlx::query("UPDATE projects SET updated_at = now() WHERE id = $1")
            .bind(project_id)
            .execute(&db.pool)
            .await?;
    }

    let rows =
        sqlx::query("SELECT task_key FROM tasks WHERE project_id = $1 AND task_key IS NOT NULL")
            .bind(project_id)
            .fetch_all(&db.pool)
            .await?;

    let prefix_dash = format!("{prefix}-");
    let mut max_seq: u64 = 0;
    for r in rows {
        let raw: String = r.try_get("task_key")?;
        if let Some(num_str) = raw.strip_prefix(&prefix_dash)
            && let Ok(n) = num_str.parse::<u64>()
        {
            max_seq = max_seq.max(n);
        }
    }

    Ok(Some(format!("{prefix}-{}", max_seq + 1)))
}

pub async fn list_sections(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
) -> Result<Vec<Section>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 AND project_id = $2 ORDER BY position, created_at, id",
        section_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(project_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(section_from_row).collect()
}

pub async fn get_section(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
    section_id: &str,
) -> Result<Option<Section>, AppError> {
    let sql = format!(
        "{} WHERE id = $1 AND workspace_id = $2 AND project_id = $3",
        section_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(section_id)
        .bind(workspace_id)
        .bind(project_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(section_from_row).transpose()
}

pub async fn create_section(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
    list_group_id: Option<String>,
    name: &str,
    visibility: &str,
    position: i64,
) -> Result<Section, AppError> {
    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO lists (id, workspace_id, project_id, list_group_id, name, visibility, position) \
         VALUES ($1, $2, $3, {}, $5, $6, $7)",
        db.opt_in(4)
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(workspace_id)
        .bind(project_id)
        .bind(opt(&list_group_id))
        .bind(name)
        .bind(visibility)
        .bind(position)
        .execute(&db.pool)
        .await?;
    get_section(db, workspace_id, project_id, &id)
        .await?
        .ok_or_else(|| AppError::Internal("Created section could not be reloaded.".into()))
}

pub async fn update_section(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
    section_id: &str,
    name: &str,
    visibility: &str,
    position: i64,
) -> Result<Option<Section>, AppError> {
    let sql = format!(
        "UPDATE lists SET name = $1, visibility = $2, position = $3, updated_at = {} \
         WHERE id = $4 AND workspace_id = $5 AND project_id = $6",
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(name)
        .bind(visibility)
        .bind(position)
        .bind(section_id)
        .bind(workspace_id)
        .bind(project_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_section(db, workspace_id, project_id, section_id).await
}

pub async fn delete_section(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
    section_id: &str,
) -> Result<bool, AppError> {
    let done =
        sqlx::query("DELETE FROM lists WHERE id = $1 AND workspace_id = $2 AND project_id = $3")
            .bind(section_id)
            .bind(workspace_id)
            .bind(project_id)
            .execute(&db.pool)
            .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn list_workflow_flags(
    db: &Db,
    workspace_id: &str,
) -> Result<Vec<WorkflowFlag>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 ORDER BY position, created_at, id",
        workflow_flag_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(workflow_flag_from_row).collect()
}

pub async fn get_workflow_flag(
    db: &Db,
    workspace_id: &str,
    flag_id: &str,
) -> Result<Option<WorkflowFlag>, AppError> {
    let sql = format!(
        "{} WHERE id = $1 AND workspace_id = $2",
        workflow_flag_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(flag_id)
        .bind(workspace_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(workflow_flag_from_row).transpose()
}

pub async fn create_workflow_flag(
    db: &Db,
    workspace_id: &str,
    name: &str,
    bound_status: Option<String>,
    position: i64,
) -> Result<WorkflowFlag, AppError> {
    let dup = sqlx::query("SELECT id FROM workflow_flags WHERE workspace_id = $1 AND name = $2")
        .bind(workspace_id)
        .bind(name)
        .fetch_optional(&db.pool)
        .await?;
    if dup.is_some() {
        return Err(AppError::Conflict {
            code: "workflow_flag_conflict",
            text: "A workflow flag with this name already exists in the workspace.".into(),
            details: None,
        });
    }

    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO workflow_flags (id, workspace_id, name, bound_status, position) \
         VALUES ($1, $2, $3, {}, $5)",
        db.opt_in(4)
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(workspace_id)
        .bind(name)
        .bind(opt(&bound_status))
        .bind(position)
        .execute(&db.pool)
        .await?;
    get_workflow_flag(db, workspace_id, &id)
        .await?
        .ok_or_else(|| AppError::Internal("Created workflow flag could not be reloaded.".into()))
}

pub async fn update_workflow_flag(
    db: &Db,
    workspace_id: &str,
    flag_id: &str,
    name: &str,
    bound_status: Option<String>,
    position: i64,
) -> Result<Option<WorkflowFlag>, AppError> {
    let dup = sqlx::query(
        "SELECT id FROM workflow_flags WHERE workspace_id = $1 AND name = $2 AND id <> $3",
    )
    .bind(workspace_id)
    .bind(name)
    .bind(flag_id)
    .fetch_optional(&db.pool)
    .await?;
    if dup.is_some() {
        return Err(AppError::Conflict {
            code: "workflow_flag_conflict",
            text: "A workflow flag with this name already exists in the workspace.".into(),
            details: None,
        });
    }

    let sql = format!(
        "UPDATE workflow_flags SET name = $1, bound_status = {}, position = $3 \
         WHERE id = $4 AND workspace_id = $5",
        db.opt_in(2)
    );
    let done = sqlx::query(&sql)
        .bind(name)
        .bind(opt(&bound_status))
        .bind(position)
        .bind(flag_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_workflow_flag(db, workspace_id, flag_id).await
}

pub async fn delete_workflow_flag(
    db: &Db,
    workspace_id: &str,
    flag_id: &str,
) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM workflow_flags WHERE id = $1 AND workspace_id = $2")
        .bind(flag_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn list_tags(db: &Db, workspace_id: &str) -> Result<Vec<Tag>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 ORDER BY name, id",
        tag_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(tag_from_row).collect()
}

pub async fn get_tag(db: &Db, workspace_id: &str, tag_id: &str) -> Result<Option<Tag>, AppError> {
    let sql = format!("{} WHERE id = $1 AND workspace_id = $2", tag_select(db));
    let row = sqlx::query(&sql)
        .bind(tag_id)
        .bind(workspace_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(tag_from_row).transpose()
}

pub async fn get_tag_by_name(
    db: &Db,
    workspace_id: &str,
    name: &str,
) -> Result<Option<Tag>, AppError> {
    let sql = format!("{} WHERE workspace_id = $1 AND name = $2", tag_select(db));
    let row = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(name)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(tag_from_row).transpose()
}

pub async fn create_tag(db: &Db, workspace_id: &str, name: &str) -> Result<Tag, AppError> {
    if get_tag_by_name(db, workspace_id, name).await?.is_some() {
        return Err(AppError::Conflict {
            code: "tag_conflict",
            text: "A tag with this name already exists in the workspace.".into(),
            details: None,
        });
    }
    let id = Uuid::new_v4().hyphenated().to_string();
    sqlx::query("INSERT INTO tags (id, workspace_id, name) VALUES ($1, $2, $3)")
        .bind(&id)
        .bind(workspace_id)
        .bind(name)
        .execute(&db.pool)
        .await?;
    get_tag(db, workspace_id, &id)
        .await?
        .ok_or_else(|| AppError::Internal("Created tag could not be reloaded.".into()))
}

pub async fn delete_tag(db: &Db, workspace_id: &str, tag_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM tags WHERE id = $1 AND workspace_id = $2")
        .bind(tag_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn attach_task_tag(db: &Db, task_id: &str, tag_id: &str) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO task_tags (task_id, tag_id) VALUES ($1, $2) ON CONFLICT (task_id, tag_id) DO NOTHING",
    )
    .bind(task_id)
    .bind(tag_id)
    .execute(&db.pool)
    .await?;
    Ok(())
}

pub async fn detach_task_tag(db: &Db, task_id: &str, tag_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM task_tags WHERE task_id = $1 AND tag_id = $2")
        .bind(task_id)
        .bind(tag_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn list_task_tags(db: &Db, task_id: &str) -> Result<Vec<Tag>, AppError> {
    let sql = format!(
        "SELECT t.id, t.workspace_id, t.name, {} AS created_at \
         FROM task_tags tt JOIN tags t ON t.id = tt.tag_id \
         WHERE tt.task_id = $1 ORDER BY t.name, t.id",
        db.text("t.created_at"),
    );
    let rows = sqlx::query(&sql).bind(task_id).fetch_all(&db.pool).await?;
    rows.iter().map(tag_from_row).collect()
}
