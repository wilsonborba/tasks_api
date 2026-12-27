//! PostgreSQL and SQLite repository for `task_reminders`.

use sqlx::{Row, any::AnyRow};
use uuid::Uuid;

use crate::{core::error::AppError, dal::local::db::Db, domain::models::tasks::TaskReminder};

fn reminder_select(db: &Db) -> String {
    format!(
        "SELECT r.id, r.task_id, {} AS remind_at, r.kind, r.status, \
         {} AS created_at, {} AS updated_at FROM task_reminders r",
        db.text("r.remind_at"),
        db.text("r.created_at"),
        db.text("r.updated_at"),
    )
}

fn reminder_from_row(row: &AnyRow) -> Result<TaskReminder, AppError> {
    Ok(TaskReminder {
        id: row.try_get("id")?,
        task_id: row.try_get("task_id")?,
        remind_at: row.try_get("remind_at")?,
        kind: row.try_get("kind")?,
        status: row.try_get("status")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn create_reminder(
    db: &Db,
    task_id: &str,
    remind_at: &str,
    kind: &str,
) -> Result<TaskReminder, AppError> {
    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO task_reminders (id, task_id, remind_at, kind, status) \
         VALUES ($1, $2, {}, $4, 'pending')",
        db.timestamptz_cmp(3),
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(task_id)
        .bind(remind_at)
        .bind(kind)
        .execute(&db.pool)
        .await?;

    get_reminder(db, &id)
        .await?
        .map(|(r, _)| r)
        .ok_or_else(|| AppError::Internal("Created reminder could not be reloaded.".into()))
}

pub async fn get_reminder(
    db: &Db,
    reminder_id: &str,
) -> Result<Option<(TaskReminder, String)>, AppError> {
    let sql = format!(
        "SELECT r.id, r.task_id, {} AS remind_at, r.kind, r.status, \
         {} AS created_at, {} AS updated_at, t.workspace_id \
         FROM task_reminders r JOIN tasks t ON t.id = r.task_id WHERE r.id = $1",
        db.text("r.remind_at"),
        db.text("r.created_at"),
        db.text("r.updated_at"),
    );
    let row = sqlx::query(&sql)
        .bind(reminder_id)
        .fetch_optional(&db.pool)
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let reminder = reminder_from_row(&row)?;
    let workspace_id: String = row.try_get("workspace_id")?;
    Ok(Some((reminder, workspace_id)))
}

pub async fn list_for_task(db: &Db, task_id: &str) -> Result<Vec<TaskReminder>, AppError> {
    let sql = format!(
        "{} WHERE r.task_id = $1 ORDER BY r.remind_at, r.id",
        reminder_select(db)
    );
    let rows = sqlx::query(&sql).bind(task_id).fetch_all(&db.pool).await?;
    rows.iter().map(reminder_from_row).collect()
}

pub async fn update_reminder(
    db: &Db,
    reminder_id: &str,
    remind_at: &str,
    status: &str,
) -> Result<Option<TaskReminder>, AppError> {
    let sql = format!(
        "UPDATE task_reminders SET remind_at = {}, status = $2, updated_at = {} WHERE id = $3",
        db.timestamptz_cmp(1),
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(remind_at)
        .bind(status)
        .bind(reminder_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    Ok(get_reminder(db, reminder_id).await?.map(|(r, _)| r))
}

pub async fn delete_reminder(db: &Db, reminder_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM task_reminders WHERE id = $1")
        .bind(reminder_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// List due reminders (`pending` or `snoozed` with `remind_at <= as_of`) scoped to caller access.
pub async fn list_due_for_caller(
    db: &Db,
    caller_app_id: &str,
    user_uuid_id: Option<&str>,
    agent_workspace_id: Option<&str>,
    as_of: &str,
) -> Result<Vec<TaskReminder>, AppError> {
    let base = format!(
        "SELECT r.id, r.task_id, {} AS remind_at, r.kind, r.status, \
         {} AS created_at, {} AS updated_at \
         FROM task_reminders r \
         JOIN tasks t ON t.id = r.task_id \
         JOIN workspaces w ON w.id = t.workspace_id",
        db.text("r.remind_at"),
        db.text("r.created_at"),
        db.text("r.updated_at"),
    );

    let ts_cmp = db.timestamptz_cmp(1);
    let rows = if let Some(agent_ws) = agent_workspace_id {
        let sql = format!(
            "{base} WHERE r.status IN ('pending', 'snoozed') AND r.remind_at <= {ts_cmp} \
             AND w.id = $2 ORDER BY r.remind_at, r.id"
        );
        sqlx::query(&sql)
            .bind(as_of)
            .bind(agent_ws)
            .fetch_all(&db.pool)
            .await?
    } else if caller_app_id != "tasks" {
        let sql = format!(
            "{base} WHERE r.status IN ('pending', 'snoozed') AND r.remind_at <= {ts_cmp} \
             AND w.owner_app_id = $2 AND w.kind IN ('app', 'team') ORDER BY r.remind_at, r.id"
        );
        sqlx::query(&sql)
            .bind(as_of)
            .bind(caller_app_id)
            .fetch_all(&db.pool)
            .await?
    } else if let Some(user_uuid) = user_uuid_id {
        let member_match = db.uuid_eq("wm.user_uuid_id", 2);
        let owner_match = db.uuid_eq("w.owner_user_uuid_id", 2);
        let sql = format!(
            "{base} \
             WHERE r.status IN ('pending', 'snoozed') AND r.remind_at <= {ts_cmp} \
             AND ((w.kind = 'personal' AND {owner_match}) \
                  OR (w.kind IN ('team', 'app') AND ({owner_match} OR EXISTS (\
                    SELECT 1 FROM workspace_members wm WHERE wm.workspace_id = w.id AND {member_match}\
                  )))) \
             ORDER BY r.remind_at, r.id"
        );
        sqlx::query(&sql)
            .bind(as_of)
            .bind(user_uuid)
            .fetch_all(&db.pool)
            .await?
    } else {
        return Ok(Vec::new());
    };

    rows.iter().map(reminder_from_row).collect()
}

/// Atomically claim due `pending` or `snoozed` reminders and mark them `fired`.
pub async fn claim_due_reminders(
    db: &Db,
    as_of: &str,
    limit: usize,
) -> Result<Vec<TaskReminder>, AppError> {
    let ts_cmp = db.timestamptz_cmp(1);
    let select_sql = format!(
        "{} WHERE r.status IN ('pending', 'snoozed') AND r.remind_at <= {ts_cmp} \
         ORDER BY r.remind_at ASC, r.id ASC LIMIT $2",
        reminder_select(db)
    );
    let candidates = sqlx::query(&select_sql)
        .bind(as_of)
        .bind(limit.clamp(1, 500) as i64)
        .fetch_all(&db.pool)
        .await?;

    let mut fired = Vec::new();
    let update_sql = format!(
        "UPDATE task_reminders SET status = 'fired', updated_at = {} \
         WHERE id = $1 AND status IN ('pending', 'snoozed')",
        db.now()
    );
    for row in &candidates {
        let mut reminder = reminder_from_row(row)?;
        let done = sqlx::query(&update_sql)
            .bind(&reminder.id)
            .execute(&db.pool)
            .await?;
        if done.rows_affected() > 0 {
            reminder.status = "fired".to_owned();
            fired.push(reminder);
        }
    }
    Ok(fired)
}
