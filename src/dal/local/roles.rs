//! PostgreSQL and SQLite repository for private `user_roles` and `user_role_bindings`.

use std::collections::HashMap;

use sqlx::{Row, any::AnyRow};
use uuid::Uuid;

use crate::{
    core::error::AppError,
    dal::local::db::{Db, opt, opt_col},
    domain::models::planning::{UserRole, UserRoleBinding},
};

fn role_select(db: &Db) -> String {
    format!(
        "SELECT id, user_uuid_id, name, {} AS description, {} AS created_at FROM user_roles",
        db.opt_text("description"),
        db.text("created_at"),
    )
}

fn role_from_row(row: &AnyRow) -> Result<UserRole, AppError> {
    Ok(UserRole {
        id: row.try_get("id")?,
        user_uuid_id: row.try_get("user_uuid_id")?,
        name: row.try_get("name")?,
        description: opt_col(row, "description")?,
        created_at: row.try_get("created_at")?,
    })
}

fn binding_select(db: &Db) -> String {
    format!(
        "SELECT user_uuid_id, target_type, target_id, user_role_id, {} AS created_at \
         FROM user_role_bindings",
        db.text("created_at"),
    )
}

fn binding_from_row(row: &AnyRow) -> Result<UserRoleBinding, AppError> {
    Ok(UserRoleBinding {
        user_uuid_id: row.try_get("user_uuid_id")?,
        target_type: row.try_get("target_type")?,
        target_id: row.try_get("target_id")?,
        user_role_id: row.try_get("user_role_id")?,
        created_at: row.try_get("created_at")?,
    })
}

pub async fn list_roles(db: &Db, user_uuid_id: &str) -> Result<Vec<UserRole>, AppError> {
    let sql = format!(
        "{} WHERE {} ORDER BY name, id",
        role_select(db),
        db.uuid_eq("user_uuid_id", 1),
    );
    let rows = sqlx::query(&sql)
        .bind(user_uuid_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(role_from_row).collect()
}

pub async fn get_role(
    db: &Db,
    user_uuid_id: &str,
    role_id: &str,
) -> Result<Option<UserRole>, AppError> {
    let sql = format!(
        "{} WHERE id = $1 AND {}",
        role_select(db),
        db.uuid_eq("user_uuid_id", 2),
    );
    let row = sqlx::query(&sql)
        .bind(role_id)
        .bind(user_uuid_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(role_from_row).transpose()
}

pub async fn create_role(
    db: &Db,
    user_uuid_id: &str,
    name: &str,
    description: Option<String>,
) -> Result<UserRole, AppError> {
    let dup_sql = format!(
        "SELECT id FROM user_roles WHERE {} AND name = $2",
        db.uuid_eq("user_uuid_id", 1),
    );
    let dup = sqlx::query(&dup_sql)
        .bind(user_uuid_id)
        .bind(name)
        .fetch_optional(&db.pool)
        .await?;
    if dup.is_some() {
        return Err(AppError::Conflict {
            code: "role_already_exists",
            text: "A focus role with this name already exists.".into(),
            details: None,
        });
    }

    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO user_roles (id, user_uuid_id, name, description) VALUES ($1, $2, $3, {})",
        db.opt_in(4)
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(user_uuid_id)
        .bind(name)
        .bind(opt(&description))
        .execute(&db.pool)
        .await?;

    get_role(db, user_uuid_id, &id)
        .await?
        .ok_or_else(|| AppError::Internal("Created role could not be reloaded.".into()))
}

pub async fn update_role(
    db: &Db,
    user_uuid_id: &str,
    role_id: &str,
    name: &str,
    description: Option<String>,
) -> Result<Option<UserRole>, AppError> {
    let dup_sql = format!(
        "SELECT id FROM user_roles WHERE {} AND name = $2 AND id <> $3",
        db.uuid_eq("user_uuid_id", 1),
    );
    let dup = sqlx::query(&dup_sql)
            .bind(user_uuid_id)
            .bind(name)
            .bind(role_id)
            .fetch_optional(&db.pool)
            .await?;
    if dup.is_some() {
        return Err(AppError::Conflict {
            code: "role_already_exists",
            text: "A focus role with this name already exists.".into(),
            details: None,
        });
    }

    let sql = format!(
        "UPDATE user_roles SET name = $1, description = {} WHERE id = $3 AND {}",
        db.opt_in(2),
        db.uuid_eq("user_uuid_id", 4),
    );
    let done = sqlx::query(&sql)
        .bind(name)
        .bind(opt(&description))
        .bind(role_id)
        .bind(user_uuid_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_role(db, user_uuid_id, role_id).await
}

pub async fn delete_role(db: &Db, user_uuid_id: &str, role_id: &str) -> Result<bool, AppError> {
    let delete_sql = format!(
        "DELETE FROM user_roles WHERE id = $1 AND {}",
        db.uuid_eq("user_uuid_id", 2),
    );
    let done = sqlx::query(&delete_sql)
        .bind(role_id)
        .bind(user_uuid_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn list_bindings(db: &Db, user_uuid_id: &str) -> Result<Vec<UserRoleBinding>, AppError> {
    let sql = format!(
        "{} WHERE {} ORDER BY target_type, target_id",
        binding_select(db),
        db.uuid_eq("user_uuid_id", 1),
    );
    let rows = sqlx::query(&sql)
        .bind(user_uuid_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(binding_from_row).collect()
}

pub async fn bindings_map(
    db: &Db,
    user_uuid_id: &str,
) -> Result<HashMap<(String, String), String>, AppError> {
    let rows = list_bindings(db, user_uuid_id).await?;
    Ok(rows
        .into_iter()
        .map(|b| ((b.target_type, b.target_id), b.user_role_id))
        .collect())
}

pub async fn upsert_binding(
    db: &Db,
    user_uuid_id: &str,
    target_type: &str,
    target_id: &str,
    user_role_id: &str,
) -> Result<UserRoleBinding, AppError> {
    sqlx::query(
        "INSERT INTO user_role_bindings (user_uuid_id, target_type, target_id, user_role_id) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_uuid_id, target_type, target_id) DO UPDATE SET user_role_id = EXCLUDED.user_role_id",
    )
    .bind(user_uuid_id)
    .bind(target_type)
    .bind(target_id)
    .bind(user_role_id)
    .execute(&db.pool)
    .await?;

    let sql = format!(
        "{} WHERE {} AND target_type = $2 AND target_id = $3",
        binding_select(db),
        db.uuid_eq("user_uuid_id", 1),
    );
    let row = sqlx::query(&sql)
        .bind(user_uuid_id)
        .bind(target_type)
        .bind(target_id)
        .fetch_one(&db.pool)
        .await?;
    binding_from_row(&row)
}

pub async fn delete_binding(
    db: &Db,
    user_uuid_id: &str,
    target_type: &str,
    target_id: &str,
) -> Result<bool, AppError> {
    let delete_sql = format!(
        "DELETE FROM user_role_bindings \
         WHERE {} AND target_type = $2 AND target_id = $3",
        db.uuid_eq("user_uuid_id", 1),
    );
    let done = sqlx::query(&delete_sql)
        .bind(user_uuid_id)
        .bind(target_type)
        .bind(target_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Resolve the owning `workspace_id` of a `workspace`, `project`, `list`, or `task` target.
pub async fn target_workspace_id(
    db: &Db,
    target_type: &str,
    target_id: &str,
) -> Result<Option<String>, AppError> {
    let sql = match target_type {
        "workspace" => "SELECT id AS workspace_id FROM workspaces WHERE id = $1",
        "project" => "SELECT workspace_id FROM projects WHERE id = $1",
        "list" => "SELECT workspace_id FROM lists WHERE id = $1",
        "task" => "SELECT workspace_id FROM tasks WHERE id = $1",
        _ => return Ok(None),
    };
    let row = sqlx::query(sql)
        .bind(target_id)
        .fetch_optional(&db.pool)
        .await?;
    row.map(|r| r.try_get("workspace_id").map_err(AppError::from))
        .transpose()
}
