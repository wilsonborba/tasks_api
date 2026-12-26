//! Strictly read-only exporter for legacy Plane Slim and `owner_plane_containers` databases.
//!
//! Only `SELECT` statements are executed; on PostgreSQL, exports run inside a `READ ONLY`
//! transaction to prevent any accidental modification to legacy data.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, any::AnyRow};

use crate::{
    core::error::AppError,
    dal::local::db::{Db, Dialect, opt_col},
};

pub const SNAPSHOT_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportedContainer {
    pub owner_id: String,
    pub plane_project_id: String,
    pub plane_identifier: String,
    pub open_state_id: String,
    pub in_progress_state_id: Option<String>,
    pub completed_state_id: String,
    pub cancelled_state_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportedProject {
    pub id: String,
    pub name: String,
    pub identifier: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportedState {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub group: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportedIssue {
    pub id: String,
    pub project_id: String,
    pub parent_id: Option<String>,
    pub state_id: Option<String>,
    pub name: String,
    pub description_stripped: Option<String>,
    pub description_html: Option<String>,
    pub priority: String,
    pub start_date: Option<String>,
    pub target_date: Option<String>,
    pub sequence_id: i64,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaneSlimSnapshot {
    pub format_version: u32,
    pub exported_at: String,
    pub source_checksum: String,
    pub containers: Vec<ExportedContainer>,
    pub projects: Vec<ExportedProject>,
    pub states: Vec<ExportedState>,
    pub issues: Vec<ExportedIssue>,
}

impl PlaneSlimSnapshot {
    pub fn compute_checksum(
        containers: &[ExportedContainer],
        projects: &[ExportedProject],
        states: &[ExportedState],
        issues: &[ExportedIssue],
    ) -> Result<String, AppError> {
        let canonical = serde_json::json!({
            "containers": containers,
            "projects": projects,
            "states": states,
            "issues": issues,
        });
        let encoded = serde_json::to_vec(&canonical)
            .map_err(|err| AppError::Internal(format!("Snapshot serialization failed: {err}")))?;
        let digest = Sha256::digest(&encoded);
        let mut out = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut out, "{b:02x}");
        }
        Ok(out)
    }
}

fn non_empty_opt(row: &AnyRow, col: &str) -> Result<Option<String>, AppError> {
    Ok(opt_col(row, col)?.filter(|s| !s.trim().is_empty()))
}

/// Export a complete read-only JSON snapshot from the legacy Plane Slim database and optional
/// `owner_plane_containers` table. Never executes any write statement.
pub async fn export_read_only_snapshot(
    plane_db: &Db,
    annotations_db: Option<&Db>,
) -> Result<PlaneSlimSnapshot, AppError> {
    let mut tx = plane_db.pool.begin().await?;
    if plane_db.dialect == Dialect::Postgres {
        sqlx::query("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await?;
    }

    let proj_rows = sqlx::query(
        "SELECT CAST(id AS TEXT) AS id, name, identifier, \
         COALESCE(CAST(description AS TEXT), '') AS description \
         FROM projects WHERE deleted_at IS NULL ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut projects = Vec::with_capacity(proj_rows.len());
    for r in &proj_rows {
        projects.push(ExportedProject {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            identifier: r.try_get("identifier")?,
            description: non_empty_opt(r, "description")?,
        });
    }

    let state_rows = sqlx::query(
        "SELECT CAST(id AS TEXT) AS id, CAST(project_id AS TEXT) AS project_id, \
         name, \"group\" AS state_group \
         FROM states WHERE deleted_at IS NULL ORDER BY project_id ASC, sequence ASC, id ASC",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut states = Vec::with_capacity(state_rows.len());
    for r in &state_rows {
        states.push(ExportedState {
            id: r.try_get("id")?,
            project_id: r.try_get("project_id")?,
            name: r.try_get("name")?,
            group: r.try_get("state_group")?,
        });
    }

    let issue_rows = sqlx::query(
        "SELECT CAST(id AS TEXT) AS id, CAST(project_id AS TEXT) AS project_id, \
         COALESCE(CAST(parent_id AS TEXT), '') AS parent_id, \
         COALESCE(CAST(state_id AS TEXT), '') AS state_id, \
         name, \
         COALESCE(CAST(description_stripped AS TEXT), '') AS description_stripped, \
         COALESCE(CAST(description_html AS TEXT), '') AS description_html, \
         priority, \
         COALESCE(CAST(start_date AS TEXT), '') AS start_date, \
         COALESCE(CAST(target_date AS TEXT), '') AS target_date, \
         CAST(sequence_id AS BIGINT) AS sequence_id, \
         COALESCE(CAST(completed_at AS TEXT), '') AS completed_at, \
         CAST(created_at AS TEXT) AS created_at, \
         CAST(updated_at AS TEXT) AS updated_at \
         FROM issues \
         WHERE deleted_at IS NULL AND archived_at IS NULL AND is_draft = FALSE \
         ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut issues = Vec::with_capacity(issue_rows.len());
    for r in &issue_rows {
        issues.push(ExportedIssue {
            id: r.try_get("id")?,
            project_id: r.try_get("project_id")?,
            parent_id: non_empty_opt(r, "parent_id")?,
            state_id: non_empty_opt(r, "state_id")?,
            name: r.try_get("name")?,
            description_stripped: non_empty_opt(r, "description_stripped")?,
            description_html: non_empty_opt(r, "description_html")?,
            priority: r.try_get("priority")?,
            start_date: non_empty_opt(r, "start_date")?,
            target_date: non_empty_opt(r, "target_date")?,
            sequence_id: r.try_get("sequence_id")?,
            completed_at: non_empty_opt(r, "completed_at")?,
            created_at: r.try_get("created_at")?,
            updated_at: r.try_get("updated_at")?,
        });
    }

    tx.rollback().await?;

    let mut containers = Vec::new();
    if let Some(ann_db) = annotations_db {
        let mut ann_tx = ann_db.pool.begin().await?;
        if ann_db.dialect == Dialect::Postgres {
            sqlx::query("SET TRANSACTION READ ONLY")
                .execute(&mut *ann_tx)
                .await?;
        }
        let rows = sqlx::query(
            "SELECT owner_id, plane_project_id, \
             COALESCE(plane_identifier, '') AS plane_identifier, \
             open_state_id, COALESCE(in_progress_state_id, '') AS in_progress_state_id, \
             completed_state_id, COALESCE(cancelled_state_id, '') AS cancelled_state_id \
             FROM owner_plane_containers ORDER BY owner_id ASC",
        )
        .fetch_all(&mut *ann_tx)
        .await?;
        for r in &rows {
            containers.push(ExportedContainer {
                owner_id: r.try_get("owner_id")?,
                plane_project_id: r.try_get("plane_project_id")?,
                plane_identifier: r.try_get("plane_identifier")?,
                open_state_id: r.try_get("open_state_id")?,
                in_progress_state_id: non_empty_opt(r, "in_progress_state_id")?,
                completed_state_id: r.try_get("completed_state_id")?,
                cancelled_state_id: non_empty_opt(r, "cancelled_state_id")?,
            });
        }
        ann_tx.rollback().await?;
    }

    let source_checksum =
        PlaneSlimSnapshot::compute_checksum(&containers, &projects, &states, &issues)?;

    Ok(PlaneSlimSnapshot {
        format_version: SNAPSHOT_FORMAT_VERSION,
        exported_at: chrono::Utc::now().to_rfc3339(),
        source_checksum,
        containers,
        projects,
        states,
        issues,
    })
}
