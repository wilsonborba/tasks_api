//! PostgreSQL and SQLite repository for `ai_task_drafts` and `external_resource_links`.

use sqlx::{Row, any::AnyRow};
use uuid::Uuid;

use crate::{
    core::error::AppError,
    dal::local::db::{Db, opt, opt_col},
    domain::models::drafts::{AiDraftSummary, ExternalResourceLink},
};

fn draft_select(db: &Db) -> String {
    format!(
        "SELECT id, owner_app_id, user_uuid_id, {} AS source_note_id, status, \
         couch_doc_id, schema_name, CAST(schema_version AS BIGINT) AS schema_version, \
         {} AS expires_at, {} AS created_at, {} AS updated_at \
         FROM ai_task_drafts",
        db.opt_text("source_note_id"),
        db.text("expires_at"),
        db.text("created_at"),
        db.text("updated_at"),
    )
}

fn draft_from_row(row: &AnyRow) -> Result<AiDraftSummary, AppError> {
    Ok(AiDraftSummary {
        id: row.try_get("id")?,
        owner_app_id: row.try_get("owner_app_id")?,
        user_uuid_id: row.try_get("user_uuid_id")?,
        source_note_id: opt_col(row, "source_note_id")?,
        status: row.try_get("status")?,
        couch_doc_id: row.try_get("couch_doc_id")?,
        schema_name: row.try_get("schema_name")?,
        schema_version: row.try_get("schema_version")?,
        expires_at: row.try_get("expires_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub struct NewDraftRow {
    pub id: String,
    pub owner_app_id: String,
    pub user_uuid_id: String,
    pub source_note_id: Option<String>,
    pub couch_doc_id: String,
    pub schema_name: String,
    pub schema_version: i64,
    pub expires_at: String,
}

pub async fn insert_draft(db: &Db, row: &NewDraftRow) -> Result<AiDraftSummary, AppError> {
    let sql = format!(
        "INSERT INTO ai_task_drafts (id, owner_app_id, user_uuid_id, source_note_id, status, \
         couch_doc_id, schema_name, schema_version, expires_at) \
         VALUES ($1, $2, $3, {}, 'pending_review', $5, $6, $7, {})",
        db.opt_in(4),
        db.timestamptz_cmp(8),
    );
    sqlx::query(&sql)
        .bind(&row.id)
        .bind(&row.owner_app_id)
        .bind(&row.user_uuid_id)
        .bind(opt(&row.source_note_id))
        .bind(&row.couch_doc_id)
        .bind(&row.schema_name)
        .bind(row.schema_version)
        .bind(&row.expires_at)
        .execute(&db.pool)
        .await?;

    get_draft(db, &row.id)
        .await?
        .ok_or_else(|| AppError::Internal("Created AI draft could not be reloaded.".into()))
}

pub async fn get_draft(db: &Db, draft_id: &str) -> Result<Option<AiDraftSummary>, AppError> {
    let sql = format!("{} WHERE id = $1", draft_select(db));
    let row = sqlx::query(&sql)
        .bind(draft_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(draft_from_row).transpose()
}

pub async fn list_drafts_for_user(
    db: &Db,
    user_uuid_id: &str,
    owner_app_filter: Option<&str>,
    status_filter: Option<&str>,
) -> Result<Vec<AiDraftSummary>, AppError> {
    let mut conditions = vec!["user_uuid_id = $1".to_owned()];
    let mut binds = vec![user_uuid_id.to_owned()];

    if let Some(app_id) = owner_app_filter {
        binds.push(app_id.to_owned());
        conditions.push(format!("owner_app_id = ${}", binds.len()));
    }
    if let Some(st) = status_filter {
        binds.push(st.to_owned());
        conditions.push(format!("status = ${}", binds.len()));
    }

    let sql = format!(
        "{} WHERE {} ORDER BY updated_at DESC, id DESC",
        draft_select(db),
        conditions.join(" AND ")
    );
    let mut query = sqlx::query(&sql);
    for b in binds {
        query = query.bind(b);
    }
    let rows = query.fetch_all(&db.pool).await?;
    rows.iter().map(draft_from_row).collect()
}

pub async fn update_pending_draft_doc(
    db: &Db,
    draft_id: &str,
    couch_doc_id: &str,
    schema_name: &str,
    schema_version: i64,
    expires_at: &str,
) -> Result<bool, AppError> {
    let sql = format!(
        "UPDATE ai_task_drafts SET couch_doc_id = $1, schema_name = $2, schema_version = $3, \
         expires_at = {}, updated_at = {} WHERE id = $5 AND status = 'pending_review'",
        db.timestamptz_cmp(4),
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(couch_doc_id)
        .bind(schema_name)
        .bind(schema_version)
        .bind(expires_at)
        .bind(draft_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn transition_draft_status(
    db: &Db,
    draft_id: &str,
    expected_status: &str,
    new_status: &str,
) -> Result<bool, AppError> {
    let sql = format!(
        "UPDATE ai_task_drafts SET status = $1, updated_at = {} \
         WHERE id = $2 AND status = $3",
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(new_status)
        .bind(draft_id)
        .bind(expected_status)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Atomically claim expired `pending_review` drafts whose `expires_at <= as_of` and mark them `expired`.
pub async fn claim_expired_drafts(
    db: &Db,
    as_of: &str,
    limit: usize,
) -> Result<Vec<AiDraftSummary>, AppError> {
    let ts_cmp = db.timestamptz_cmp(1);
    let select_sql = format!(
        "{} WHERE status = 'pending_review' AND expires_at <= {ts_cmp} \
         ORDER BY expires_at ASC, id ASC LIMIT $2",
        draft_select(db),
    );
    let candidates = sqlx::query(&select_sql)
        .bind(as_of)
        .bind(limit.clamp(1, 500) as i64)
        .fetch_all(&db.pool)
        .await?;

    let mut claimed = Vec::new();
    let update_sql = format!(
        "UPDATE ai_task_drafts SET status = 'expired', updated_at = {} \
         WHERE id = $1 AND status = 'pending_review'",
        db.now()
    );
    for row in &candidates {
        let mut draft = draft_from_row(row)?;
        let done = sqlx::query(&update_sql)
            .bind(&draft.id)
            .execute(&db.pool)
            .await?;
        if done.rows_affected() > 0 {
            draft.status = "expired".to_owned();
            claimed.push(draft);
        }
    }
    Ok(claimed)
}

pub async fn insert_external_resource_link(
    db: &Db,
    task_id: &str,
    source_app: &str,
    resource_type: &str,
    resource_id: &str,
) -> Result<ExternalResourceLink, AppError> {
    let id = Uuid::new_v4().hyphenated().to_string();
    sqlx::query(
        "INSERT INTO external_resource_links (id, task_id, source_app, resource_type, resource_id) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (task_id, source_app, resource_type, resource_id) DO NOTHING",
    )
    .bind(&id)
    .bind(task_id)
    .bind(source_app)
    .bind(resource_type)
    .bind(resource_id)
    .execute(&db.pool)
    .await?;

    let sql = format!(
        "SELECT id, task_id, source_app, resource_type, resource_id, {} AS created_at \
         FROM external_resource_links \
         WHERE task_id = $1 AND source_app = $2 AND resource_type = $3 AND resource_id = $4",
        db.text("created_at")
    );
    let row = sqlx::query(&sql)
        .bind(task_id)
        .bind(source_app)
        .bind(resource_type)
        .bind(resource_id)
        .fetch_one(&db.pool)
        .await?;
    Ok(ExternalResourceLink {
        id: row.try_get("id")?,
        task_id: row.try_get("task_id")?,
        source_app: row.try_get("source_app")?,
        resource_type: row.try_get("resource_type")?,
        resource_id: row.try_get("resource_id")?,
        created_at: row.try_get("created_at")?,
    })
}
