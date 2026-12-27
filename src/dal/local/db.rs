//! SQL access for PostgreSQL (production) and SQLite (isolated tests).
//!
//! The server binary never executes DDL automatically against production databases;
//! `scripts/migrate.sh` manages PostgreSQL migrations.

use std::{sync::Once, time::Duration};

use sqlx::{
    AnyPool, Row,
    any::{AnyPoolOptions, AnyRow},
};

use crate::core::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Postgres,
    Sqlite,
}

#[derive(Clone)]
pub struct Db {
    pub pool: AnyPool,
    pub dialect: Dialect,
}

static DRIVERS: Once = Once::new();

impl Db {
    /// Open a lazy pool without executing DDL.
    pub fn connect(url: &str) -> Result<Self, AppError> {
        DRIVERS.call_once(sqlx::any::install_default_drivers);
        let dialect = if url.starts_with("sqlite:") {
            Dialect::Sqlite
        } else if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            Dialect::Postgres
        } else {
            return Err(AppError::Unavailable {
                text: "Invalid database URL scheme.".into(),
                details: None,
            });
        };

        let options = AnyPoolOptions::new().acquire_timeout(Duration::from_secs(5));
        let options = match dialect {
            Dialect::Sqlite => options.max_connections(1).after_connect(|conn, _| {
                Box::pin(async move {
                    sqlx::query("PRAGMA foreign_keys = ON")
                        .execute(conn)
                        .await?;
                    Ok(())
                })
            }),
            Dialect::Postgres => options.max_connections(16),
        };

        let pool = options
            .connect_lazy(url)
            .map_err(|err| AppError::Unavailable {
                text: format!("Database pool initialization failed: {err}"),
                details: None,
            })?;

        Ok(Self { pool, dialect })
    }

    pub fn opt_in(&self, n: usize) -> String {
        format!("NULLIF(${n}, '')")
    }

    pub fn opt_num_in(&self, n: usize) -> String {
        format!("NULLIF(${n}, 0)")
    }

    pub fn opt_float_in(&self, n: usize) -> String {
        match self.dialect {
            Dialect::Postgres => format!("CAST(NULLIF(${n}, '') AS DOUBLE PRECISION)"),
            Dialect::Sqlite => format!("CAST(NULLIF(${n}, '') AS REAL)"),
        }
    }

    pub fn opt_timestamptz_in(&self, n: usize) -> String {
        match self.dialect {
            Dialect::Postgres => format!("CAST(NULLIF(${n}, '') AS TIMESTAMPTZ)"),
            Dialect::Sqlite => format!("NULLIF(${n}, '')"),
        }
    }

    pub fn timestamptz_cmp(&self, n: usize) -> String {
        match self.dialect {
            Dialect::Postgres => format!("CAST(${n} AS TIMESTAMPTZ)"),
            Dialect::Sqlite => format!("${n}"),
        }
    }

    pub fn text(&self, column: &str) -> String {
        format!("CAST({column} AS TEXT)")
    }

    pub fn opt_text(&self, column: &str) -> String {
        format!("COALESCE(CAST({column} AS TEXT), '')")
    }

    pub fn opt_num_out(&self, column: &str) -> String {
        format!("COALESCE(CAST({column} AS BIGINT), 0)")
    }

    pub fn flag(&self, column: &str) -> String {
        format!("CASE WHEN {column} THEN 1 ELSE 0 END")
    }

    pub fn now(&self) -> &'static str {
        match self.dialect {
            Dialect::Postgres => "now()",
            Dialect::Sqlite => "CURRENT_TIMESTAMP",
        }
    }

    /// Hyphen-insensitive, case-insensitive UUID SQL equality expression.
    pub fn uuid_eq(&self, column: &str, param_idx: usize) -> String {
        format!("LOWER(REPLACE({column}, '-', '')) = LOWER(REPLACE(${param_idx}, '-', ''))")
    }

    /// Lightweight readiness probe (`SELECT 1`).
    pub async fn check_ready(&self) -> Result<(), AppError> {
        sqlx::query("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .map(|_| ())
            .map_err(|err| AppError::Unavailable {
                text: format!("Database readiness probe failed: {err}"),
                details: None,
            })
    }

    /// Apply SQLite test schema idempotently for isolated test suites only.
    pub async fn apply_sqlite_test_migrations(&self) -> Result<(), AppError> {
        if self.dialect != Dialect::Sqlite {
            return Err(AppError::Internal(
                "SQLite test migrations cannot run against non-SQLite databases.".into(),
            ));
        }
        sqlx::raw_sql(include_str!(
            "../../../migrations/sqlite/001_initial_schema.sql"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::raw_sql(include_str!(
            "../../../migrations/sqlite/002_collaboration_tables.sql"
        ))
        .execute(&self.pool)
        .await?;
        let has_label: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('external_resource_links') WHERE name = 'label'",
        )
        .fetch_one(&self.pool)
        .await?;
        if has_label == 0 {
            sqlx::raw_sql("ALTER TABLE external_resource_links ADD COLUMN label TEXT;")
                .execute(&self.pool)
                .await?;
        }
        sqlx::raw_sql(include_str!(
            "../../../migrations/sqlite/003_planning_pro_tables.sql"
        ))
        .execute(&self.pool)
        .await?;
        sqlx::raw_sql(include_str!(
            "../../../migrations/sqlite/004_app_releases.sql"
        ))
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

pub fn opt(v: &Option<String>) -> String {
    v.clone().unwrap_or_default()
}

pub fn opt_num(v: Option<i64>) -> i64 {
    v.unwrap_or(0)
}

pub fn opt_float(v: Option<f64>) -> String {
    v.map(|n| n.to_string()).unwrap_or_default()
}

pub fn opt_col(row: &AnyRow, column: &str) -> Result<Option<String>, AppError> {
    let v: String = row.try_get(column)?;
    Ok(if v.is_empty() { None } else { Some(v) })
}

pub fn opt_num_col(row: &AnyRow, column: &str) -> Result<Option<i64>, AppError> {
    let v: i64 = row.try_get(column)?;
    Ok((v > 0).then_some(v))
}

pub fn opt_float_col(row: &AnyRow, column: &str) -> Result<Option<f64>, AppError> {
    let raw: String = row.try_get(column)?;
    if raw.is_empty() {
        return Ok(None);
    }
    raw.parse::<f64>()
        .map(Some)
        .map_err(|err| AppError::Internal(format!("Invalid float column {column}: {err}")))
}

pub fn flag_col(row: &AnyRow, column: &str) -> Result<bool, AppError> {
    Ok(row.try_get::<i64, _>(column)? != 0)
}
