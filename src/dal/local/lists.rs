//! PostgreSQL and SQLite repository for collapsible list groups (`list_groups`) and `lists`.

use sqlx::{Row, any::AnyRow};
use uuid::Uuid;

use crate::{
    core::error::AppError,
    dal::local::db::{Db, opt, opt_col},
    domain::models::workspaces::{ListGroup, TaskList},
};

fn group_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, {} AS project_id, name, CAST(position AS BIGINT) AS position, \
         {} AS created_at, {} AS updated_at FROM list_groups",
        db.opt_text("project_id"),
        db.text("created_at"),
        db.text("updated_at"),
    )
}

fn group_from_row(row: &AnyRow) -> Result<ListGroup, AppError> {
    Ok(ListGroup {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        project_id: opt_col(row, "project_id")?,
        name: row.try_get("name")?,
        position: row.try_get("position")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn list_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, {} AS project_id, {} AS list_group_id, name, visibility, \
         CAST(position AS BIGINT) AS position, {} AS created_at, {} AS updated_at FROM lists",
        db.opt_text("project_id"),
        db.opt_text("list_group_id"),
        db.text("created_at"),
        db.text("updated_at"),
    )
}

fn list_from_row(row: &AnyRow) -> Result<TaskList, AppError> {
    Ok(TaskList {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        project_id: opt_col(row, "project_id")?,
        list_group_id: opt_col(row, "list_group_id")?,
        name: row.try_get("name")?,
        visibility: row.try_get("visibility")?,
        position: row.try_get("position")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn list_groups(db: &Db, workspace_id: &str) -> Result<Vec<ListGroup>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 ORDER BY position, created_at, id",
        group_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(group_from_row).collect()
}

pub async fn get_list_group(
    db: &Db,
    workspace_id: &str,
    group_id: &str,
) -> Result<Option<ListGroup>, AppError> {
    let sql = format!("{} WHERE id = $1 AND workspace_id = $2", group_select(db));
    let row = sqlx::query(&sql)
        .bind(group_id)
        .bind(workspace_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(group_from_row).transpose()
}

pub async fn create_list_group(
    db: &Db,
    workspace_id: &str,
    project_id: Option<String>,
    name: &str,
    position: i64,
) -> Result<ListGroup, AppError> {
    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO list_groups (id, workspace_id, project_id, name, position) \
         VALUES ($1, $2, {}, $4, $5)",
        db.opt_in(3)
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(workspace_id)
        .bind(opt(&project_id))
        .bind(name)
        .bind(position)
        .execute(&db.pool)
        .await?;

    get_list_group(db, workspace_id, &id)
        .await?
        .ok_or_else(|| AppError::Internal("Created list group could not be reloaded.".into()))
}

pub async fn update_list_group(
    db: &Db,
    workspace_id: &str,
    group_id: &str,
    name: &str,
    position: i64,
) -> Result<Option<ListGroup>, AppError> {
    let sql = format!(
        "UPDATE list_groups SET name = $1, position = $2, updated_at = {} \
         WHERE id = $3 AND workspace_id = $4",
        db.now()
    );
    let done = sqlx::query(&sql)
        .bind(name)
        .bind(position)
        .bind(group_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_list_group(db, workspace_id, group_id).await
}

pub async fn delete_list_group(
    db: &Db,
    workspace_id: &str,
    group_id: &str,
) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM list_groups WHERE id = $1 AND workspace_id = $2")
        .bind(group_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn list_lists(db: &Db, workspace_id: &str) -> Result<Vec<TaskList>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 ORDER BY position, created_at, id",
        list_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(list_from_row).collect()
}

pub async fn get_list(
    db: &Db,
    workspace_id: &str,
    list_id: &str,
) -> Result<Option<TaskList>, AppError> {
    let sql = format!("{} WHERE id = $1 AND workspace_id = $2", list_select(db));
    let row = sqlx::query(&sql)
        .bind(list_id)
        .bind(workspace_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(list_from_row).transpose()
}

pub async fn create_list(
    db: &Db,
    workspace_id: &str,
    project_id: Option<String>,
    list_group_id: Option<String>,
    name: &str,
    visibility: &str,
    position: i64,
) -> Result<TaskList, AppError> {
    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO lists (id, workspace_id, project_id, list_group_id, name, visibility, position) \
         VALUES ($1, $2, {}, {}, $5, $6, $7)",
        db.opt_in(3),
        db.opt_in(4),
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(workspace_id)
        .bind(opt(&project_id))
        .bind(opt(&list_group_id))
        .bind(name)
        .bind(visibility)
        .bind(position)
        .execute(&db.pool)
        .await?;

    get_list(db, workspace_id, &id)
        .await?
        .ok_or_else(|| AppError::Internal("Created list could not be reloaded.".into()))
}

pub async fn update_list(
    db: &Db,
    workspace_id: &str,
    list_id: &str,
    project_id: Option<String>,
    list_group_id: Option<String>,
    name: &str,
    visibility: &str,
    position: i64,
) -> Result<Option<TaskList>, AppError> {
    let sql = format!(
        "UPDATE lists SET project_id = {}, list_group_id = {}, name = $3, visibility = $4, position = $5, updated_at = {} \
         WHERE id = $6 AND workspace_id = $7",
        db.opt_in(1),
        db.opt_in(2),
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(opt(&project_id))
        .bind(opt(&list_group_id))
        .bind(name)
        .bind(visibility)
        .bind(position)
        .bind(list_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    let cascade_sql = format!(
        "UPDATE tasks SET project_id = {}, updated_at = {} \
         WHERE workspace_id = $2 AND list_id = $3",
        db.opt_in(1),
        db.now(),
    );
    sqlx::query(&cascade_sql)
        .bind(opt(&project_id))
        .bind(workspace_id)
        .bind(list_id)
        .execute(&db.pool)
        .await?;
    get_list(db, workspace_id, list_id).await
}

pub async fn delete_list(db: &Db, workspace_id: &str, list_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM lists WHERE id = $1 AND workspace_id = $2")
        .bind(list_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}
