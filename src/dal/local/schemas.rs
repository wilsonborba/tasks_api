//! Versioned payload schema repository (`schema_versions` and `schema_fields`).
//!
//! Published and retired versions are immutable. New field structures publish version `N + 1`.

use serde::{Deserialize, Serialize};
use sqlx::{Row, any::AnyRow};

use crate::{
    core::error::AppError,
    dal::{
        data::schemas::system_seed_schemas,
        local::db::{Db, flag_col, opt, opt_col},
    },
    domain::services::guardrail::{SchemaField, check_fields},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaVersion {
    pub scope_id: String,
    pub schema_name: String,
    pub version: i64,
    pub status: String,
    #[serde(default)]
    pub description: Option<String>,
    pub fields: Vec<SchemaField>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub published_at: Option<String>,
}

fn head_from(row: &AnyRow) -> Result<SchemaVersion, AppError> {
    Ok(SchemaVersion {
        scope_id: row.try_get("scope_id")?,
        schema_name: row.try_get("schema_name")?,
        version: row.try_get("version")?,
        status: row.try_get("status")?,
        description: opt_col(row, "description")?,
        fields: Vec::new(),
        created_at: row.try_get("created_at")?,
        published_at: opt_col(row, "published_at")?,
    })
}

fn head_select(db: &Db) -> String {
    format!(
        "SELECT scope_id, schema_name, CAST(version AS BIGINT) AS version, status, {} AS description, \
         {} AS created_at, {} AS published_at FROM schema_versions",
        db.opt_text("description"),
        db.text("created_at"),
        db.opt_text("published_at"),
    )
}

async fn load_fields(db: &Db, s: &mut SchemaVersion) -> Result<(), AppError> {
    let sql = format!(
        "SELECT field_path, field_type, {} AS is_required, {} AS description FROM schema_fields \
         WHERE scope_id = $1 AND schema_name = $2 AND version = $3 ORDER BY field_path",
        db.flag("is_required"),
        db.opt_text("description"),
    );
    let rows = sqlx::query(&sql)
        .bind(&s.scope_id)
        .bind(&s.schema_name)
        .bind(s.version)
        .fetch_all(&db.pool)
        .await?;

    s.fields = rows
        .iter()
        .map(|r| {
            Ok(SchemaField {
                path: r.try_get("field_path")?,
                field_type: r.try_get("field_type")?,
                required: flag_col(r, "is_required")?,
                description: opt_col(r, "description")?,
            })
        })
        .collect::<Result<_, AppError>>()?;
    Ok(())
}

/// Fetch one specific schema version with its normalized fields.
pub async fn get(
    db: &Db,
    scope_id: &str,
    schema_name: &str,
    version: i64,
) -> Result<Option<SchemaVersion>, AppError> {
    let sql = format!(
        "{} WHERE scope_id = $1 AND schema_name = $2 AND version = $3",
        head_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(scope_id)
        .bind(schema_name)
        .bind(version)
        .fetch_optional(&db.pool)
        .await?;
    match row {
        Some(r) => {
            let mut schema = head_from(&r)?;
            load_fields(db, &mut schema).await?;
            Ok(Some(schema))
        }
        None => Ok(None),
    }
}

/// Fetch the highest published version of a schema for runtime validation.
pub async fn get_latest_published(
    db: &Db,
    scope_id: &str,
    schema_name: &str,
) -> Result<Option<SchemaVersion>, AppError> {
    let sql = format!(
        "{} WHERE scope_id = $1 AND schema_name = $2 AND status = 'published' ORDER BY version DESC LIMIT 1",
        head_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(scope_id)
        .bind(schema_name)
        .fetch_optional(&db.pool)
        .await?;
    match row {
        Some(r) => {
            let mut schema = head_from(&r)?;
            load_fields(db, &mut schema).await?;
            Ok(Some(schema))
        }
        None => Ok(None),
    }
}

/// List all schema versions for a scope (`"system"` or a `workspace_id`).
pub async fn list(db: &Db, scope_id: &str) -> Result<Vec<SchemaVersion>, AppError> {
    let sql = format!(
        "{} WHERE scope_id = $1 ORDER BY schema_name, version",
        head_select(db)
    );
    let rows = sqlx::query(&sql).bind(scope_id).fetch_all(&db.pool).await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let mut s = head_from(r)?;
        load_fields(db, &mut s).await?;
        out.push(s);
    }
    Ok(out)
}

/// Highest version number (draft, published, or retired) for a schema.
pub async fn latest_version(
    db: &Db,
    scope_id: &str,
    schema_name: &str,
) -> Result<Option<i64>, AppError> {
    let row = sqlx::query(
        "SELECT CAST(COALESCE(MAX(version), 0) AS BIGINT) AS v FROM schema_versions \
         WHERE scope_id = $1 AND schema_name = $2",
    )
    .bind(scope_id)
    .bind(schema_name)
    .fetch_one(&db.pool)
    .await?;
    let v: i64 = row.try_get("v")?;
    Ok((v > 0).then_some(v))
}

/// Create or update a draft schema version. Rejects edits to published or retired versions (HTTP 409).
pub async fn save_draft(db: &Db, schema: &SchemaVersion) -> Result<(), AppError> {
    if schema.version <= 0 {
        return Err(AppError::bad_request(
            "Schema version must be greater than 0.",
        ));
    }
    let field_errors = check_fields(&schema.fields);
    if !field_errors.is_empty() {
        return Err(AppError::Validation {
            text: "Schema definition is invalid.".into(),
            details: Some(serde_json::json!({ "violations": field_errors })),
        });
    }

    if let Some(existing) = get(db, &schema.scope_id, &schema.schema_name, schema.version).await?
        && existing.status != "draft"
    {
        return Err(AppError::Conflict {
            code: "schema_immutable",
            text: format!(
                "Schema {}:{} v{} is {} and immutable; publish version {} instead.",
                schema.scope_id,
                schema.schema_name,
                schema.version,
                existing.status,
                schema.version + 1
            ),
            details: Some(serde_json::json!({
                "scope_id": schema.scope_id,
                "schema_name": schema.schema_name,
                "version": schema.version,
                "status": existing.status,
                "next_version": schema.version + 1,
            })),
        });
    }

    let mut tx = db.pool.begin().await?;
    let insert_version = format!(
        "INSERT INTO schema_versions (scope_id, schema_name, version, status, description) \
         VALUES ($1, $2, $3, 'draft', {}) \
         ON CONFLICT (scope_id, schema_name, version) DO UPDATE SET description = EXCLUDED.description",
        db.opt_in(4)
    );
    sqlx::query(&insert_version)
        .bind(&schema.scope_id)
        .bind(&schema.schema_name)
        .bind(schema.version)
        .bind(opt(&schema.description))
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "DELETE FROM schema_fields WHERE scope_id = $1 AND schema_name = $2 AND version = $3",
    )
    .bind(&schema.scope_id)
    .bind(&schema.schema_name)
    .bind(schema.version)
    .execute(&mut *tx)
    .await?;

    let insert_field = format!(
        "INSERT INTO schema_fields (scope_id, schema_name, version, field_path, field_type, is_required, description) \
         VALUES ($1, $2, $3, $4, $5, $6, {})",
        db.opt_in(7)
    );
    for f in &schema.fields {
        sqlx::query(&insert_field)
            .bind(&schema.scope_id)
            .bind(&schema.schema_name)
            .bind(schema.version)
            .bind(&f.path)
            .bind(&f.field_type)
            .bind(f.required)
            .bind(opt(&f.description))
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(())
}

/// Transition a schema version from `draft` to `published`.
pub async fn publish(
    db: &Db,
    scope_id: &str,
    schema_name: &str,
    version: i64,
) -> Result<bool, AppError> {
    let sql = format!(
        "UPDATE schema_versions SET status = 'published', published_at = {} \
         WHERE scope_id = $1 AND schema_name = $2 AND version = $3 AND status = 'draft'",
        db.now()
    );
    let done = sqlx::query(&sql)
        .bind(scope_id)
        .bind(schema_name)
        .bind(version)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Transition a schema version from `published` to `retired`.
pub async fn retire(
    db: &Db,
    scope_id: &str,
    schema_name: &str,
    version: i64,
) -> Result<bool, AppError> {
    let done = sqlx::query(
        "UPDATE schema_versions SET status = 'retired' \
         WHERE scope_id = $1 AND schema_name = $2 AND version = $3 AND status = 'published'",
    )
    .bind(scope_id)
    .bind(schema_name)
    .bind(version)
    .execute(&db.pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Save and publish the next sequential schema version (`N + 1`) without modifying prior versions.
pub async fn publish_next_version(
    db: &Db,
    scope_id: &str,
    schema_name: &str,
    description: Option<String>,
    fields: Vec<SchemaField>,
) -> Result<SchemaVersion, AppError> {
    let next_version = latest_version(db, scope_id, schema_name)
        .await?
        .unwrap_or(0)
        + 1;
    let draft = SchemaVersion {
        scope_id: scope_id.to_owned(),
        schema_name: schema_name.to_owned(),
        version: next_version,
        status: "draft".to_owned(),
        description,
        fields,
        created_at: String::new(),
        published_at: None,
    };
    save_draft(db, &draft).await?;
    publish(db, scope_id, schema_name, next_version).await?;
    get(db, scope_id, schema_name, next_version)
        .await?
        .ok_or_else(|| AppError::Internal("Published schema version could not be reloaded.".into()))
}

/// Seed and publish core system schemas idempotently when not yet present.
pub async fn seed_system_schemas(db: &Db) -> Result<(), AppError> {
    for seed in system_seed_schemas() {
        if get(db, seed.scope_id, seed.schema_name, seed.version)
            .await?
            .is_some()
        {
            continue;
        }
        let draft = SchemaVersion {
            scope_id: seed.scope_id.to_owned(),
            schema_name: seed.schema_name.to_owned(),
            version: seed.version,
            status: "draft".to_owned(),
            description: Some(seed.description.to_owned()),
            fields: seed.fields,
            created_at: String::new(),
            published_at: None,
        };
        save_draft(db, &draft).await?;
        publish(db, seed.scope_id, seed.schema_name, seed.version).await?;
    }
    Ok(())
}
