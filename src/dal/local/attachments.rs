//! PostgreSQL and SQLite repository for FSM task attachments.

use sqlx::{Row, any::AnyRow};

use crate::{
    core::error::AppError,
    dal::local::db::{Db, opt, opt_col},
    domain::models::{
        auth::Actor,
        tasks::{Attachment, parse_actor_type},
    },
};

fn attachment_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, {} AS task_id, fsm_key, filename, content_type, \
         CAST(size_bytes AS BIGINT) AS size_bytes, actor_type, actor_id, \
         {} AS on_behalf_of_user_uuid_id, {} AS created_at FROM attachments",
        db.opt_text("task_id"),
        db.opt_text("on_behalf_of_user_uuid_id"),
        db.text("created_at"),
    )
}

fn attachment_from_row(row: &AnyRow) -> Result<Attachment, AppError> {
    let actor_raw: String = row.try_get("actor_type")?;
    let actor_type = parse_actor_type(&actor_raw)
        .ok_or_else(|| AppError::Internal(format!("Unknown actor_type in DB: {actor_raw}")))?;
    Ok(Attachment {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        task_id: opt_col(row, "task_id")?,
        fsm_key: row.try_get("fsm_key")?,
        filename: row.try_get("filename")?,
        content_type: row.try_get("content_type")?,
        size_bytes: row.try_get("size_bytes")?,
        actor_type,
        actor_id: row.try_get("actor_id")?,
        on_behalf_of_user_uuid_id: opt_col(row, "on_behalf_of_user_uuid_id")?,
        created_at: row.try_get("created_at")?,
    })
}

pub struct NewAttachmentRow {
    pub id: String,
    pub workspace_id: String,
    pub task_id: String,
    pub fsm_key: String,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub actor: Actor,
}

pub async fn insert_attachment(db: &Db, row: &NewAttachmentRow) -> Result<Attachment, AppError> {
    let sql = format!(
        "INSERT INTO attachments (id, workspace_id, task_id, fsm_key, filename, content_type, size_bytes, actor_type, actor_id, on_behalf_of_user_uuid_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, {})",
        db.opt_in(10)
    );
    sqlx::query(&sql)
        .bind(&row.id)
        .bind(&row.workspace_id)
        .bind(&row.task_id)
        .bind(&row.fsm_key)
        .bind(&row.filename)
        .bind(&row.content_type)
        .bind(row.size_bytes)
        .bind(row.actor.actor_type.as_str())
        .bind(&row.actor.actor_id)
        .bind(opt(&row.actor.on_behalf_of_user_uuid_id))
        .execute(&db.pool)
        .await?;

    get_attachment(db, &row.id)
        .await?
        .ok_or_else(|| AppError::Internal("Created attachment could not be reloaded.".into()))
}

pub async fn get_attachment(db: &Db, attachment_id: &str) -> Result<Option<Attachment>, AppError> {
    let sql = format!("{} WHERE id = $1", attachment_select(db));
    let row = sqlx::query(&sql)
        .bind(attachment_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(attachment_from_row).transpose()
}

pub async fn list_for_task(db: &Db, task_id: &str) -> Result<Vec<Attachment>, AppError> {
    let sql = format!(
        "{} WHERE task_id = $1 ORDER BY created_at, id",
        attachment_select(db)
    );
    let rows = sqlx::query(&sql).bind(task_id).fetch_all(&db.pool).await?;
    rows.iter().map(attachment_from_row).collect()
}

pub async fn delete_attachment(db: &Db, attachment_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM attachments WHERE id = $1")
        .bind(attachment_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}
