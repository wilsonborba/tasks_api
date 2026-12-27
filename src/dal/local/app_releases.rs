//! PostgreSQL and SQLite repository for Tasks application release metadata.

use sqlx::{Row, any::AnyRow};

use crate::{
    core::error::AppError,
    dal::local::db::{Db, flag_col, opt, opt_col, opt_num, opt_num_col},
    domain::models::app_releases::{AppReleaseRecord, NewAppRelease, ReleasePlatform},
};

fn release_select(db: &Db) -> String {
    format!(
        "SELECT release_id, platform, version, fsm_key, sha256, \
         CAST(size_bytes AS BIGINT) AS size_bytes, filename, \
         CAST(is_active AS BIGINT) AS is_active, \
         {} AS version_code, {} AS release_notes, {} AS channel, {} AS created_by, \
         {} AS created_at, {} AS updated_at FROM app_releases",
        db.opt_num_out("version_code"),
        db.opt_text("release_notes"),
        db.opt_text("channel"),
        db.opt_text("created_by"),
        db.text("created_at"),
        db.text("updated_at"),
    )
}

fn release_from_row(row: &AnyRow) -> Result<AppReleaseRecord, AppError> {
    let size_i64: i64 = row.try_get("size_bytes")?;
    let size_bytes = u64::try_from(size_i64)
        .map_err(|_| AppError::Internal("Negative release size_bytes in DB.".into()))?;
    Ok(AppReleaseRecord {
        release_id: row.try_get("release_id")?,
        platform: row.try_get("platform")?,
        version: row.try_get("version")?,
        fsm_key: row.try_get("fsm_key")?,
        sha256: row.try_get("sha256")?,
        size_bytes,
        filename: row.try_get("filename")?,
        is_active: flag_col(row, "is_active")?,
        version_code: opt_num_col(row, "version_code")?,
        release_notes: opt_col(row, "release_notes")?,
        channel: opt_col(row, "channel")?,
        created_by: opt_col(row, "created_by")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn version_exists(
    db: &Db,
    platform: ReleasePlatform,
    version: &str,
) -> Result<bool, AppError> {
    let row =
        sqlx::query("SELECT release_id FROM app_releases WHERE platform = $1 AND version = $2")
            .bind(platform.as_str())
            .bind(version)
            .fetch_optional(&db.pool)
            .await?;
    Ok(row.is_some())
}

pub async fn insert(db: &Db, input: &NewAppRelease) -> Result<AppReleaseRecord, AppError> {
    let mut tx = db.pool.begin().await?;
    if input.activate {
        let deactivate_sql = format!(
            "UPDATE app_releases SET is_active = 0, updated_at = {} WHERE platform = $1 AND is_active = 1",
            db.now()
        );
        sqlx::query(&deactivate_sql)
            .bind(input.platform.as_str())
            .execute(&mut *tx)
            .await?;
    }
    let insert_sql = format!(
        "INSERT INTO app_releases (release_id, platform, version, fsm_key, sha256, size_bytes, filename, is_active, version_code, release_notes, channel, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, {}, {}, {}, {})",
        db.opt_num_in(9),
        db.opt_in(10),
        db.opt_in(11),
        db.opt_in(12),
    );
    sqlx::query(&insert_sql)
        .bind(&input.release_id)
        .bind(input.platform.as_str())
        .bind(&input.version)
        .bind(&input.fsm_key)
        .bind(&input.sha256)
        .bind(input.size_bytes as i64)
        .bind(&input.filename)
        .bind(i64::from(input.activate))
        .bind(opt_num(input.version_code))
        .bind(opt(&input.release_notes))
        .bind(opt(&input.channel))
        .bind(opt(&input.created_by))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    get_by_id(db, input.platform, &input.release_id)
        .await?
        .ok_or_else(|| AppError::Internal("Inserted release could not be reloaded.".into()))
}

pub async fn get_by_id(
    db: &Db,
    platform: ReleasePlatform,
    release_id: &str,
) -> Result<Option<AppReleaseRecord>, AppError> {
    let sql = format!(
        "{} WHERE platform = $1 AND release_id = $2",
        release_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(platform.as_str())
        .bind(release_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(release_from_row).transpose()
}

pub async fn get_active(
    db: &Db,
    platform: ReleasePlatform,
) -> Result<Option<AppReleaseRecord>, AppError> {
    let sql = format!(
        "{} WHERE platform = $1 AND is_active = 1 LIMIT 1",
        release_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(platform.as_str())
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(release_from_row).transpose()
}

pub async fn list(
    db: &Db,
    platform: ReleasePlatform,
) -> Result<Vec<AppReleaseRecord>, AppError> {
    let sql = format!(
        "{} WHERE platform = $1 ORDER BY is_active DESC, created_at DESC",
        release_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(platform.as_str())
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(release_from_row).collect()
}

pub async fn activate(
    db: &Db,
    platform: ReleasePlatform,
    release_id: &str,
) -> Result<AppReleaseRecord, AppError> {
    let mut tx = db.pool.begin().await?;
    let deactivate_sql = format!(
        "UPDATE app_releases SET is_active = 0, updated_at = {} WHERE platform = $1 AND is_active = 1",
        db.now()
    );
    sqlx::query(&deactivate_sql)
        .bind(platform.as_str())
        .execute(&mut *tx)
        .await?;
    let activate_sql = format!(
        "UPDATE app_releases SET is_active = 1, updated_at = {} WHERE platform = $1 AND release_id = $2",
        db.now()
    );
    let done = sqlx::query(&activate_sql)
        .bind(platform.as_str())
        .bind(release_id)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found("Release was not found."));
    }
    tx.commit().await?;

    get_by_id(db, platform, release_id)
        .await?
        .ok_or_else(|| AppError::not_found("Release was not found."))
}

pub async fn delete(
    db: &Db,
    platform: ReleasePlatform,
    release_id: &str,
) -> Result<Option<String>, AppError> {
    let existing = get_by_id(db, platform, release_id).await?;
    let Some(record) = existing else {
        return Err(AppError::not_found("Release was not found."));
    };
    sqlx::query("DELETE FROM app_releases WHERE platform = $1 AND release_id = $2")
        .bind(platform.as_str())
        .bind(release_id)
        .execute(&db.pool)
        .await?;
    Ok(Some(record.fsm_key))
}
