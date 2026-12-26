//! PostgreSQL and SQLite repositories for `cycles`, `milestones`, `saved_views`,
//! `workspace_webhooks`, `workspace_webhook_events`, and `webhook_deliveries`.

use std::collections::HashMap;

use sha2::{Digest, Sha256};
use sqlx::{Row, any::AnyRow};
use uuid::Uuid;

use crate::{
    core::error::AppError,
    dal::local::{
        db::{Db, flag_col, opt, opt_col, opt_num_col},
        tasks::{task_from_row, task_select},
    },
    domain::models::{
        auth::Actor,
        planning_pro::{
            CreatedWorkspaceWebhook, Cycle, Milestone, PlanningRollup, SavedViewFilters,
            SavedViewHeader, SavedViewSpec, WebhookDeliveryRecord, WebhookTarget,
            WorkspaceWebhookView,
        },
        tasks::{TaskSummary, parse_actor_type},
    },
};

pub struct NewCycleRow {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub start_date: String,
    pub end_date: String,
    pub state: String,
}

pub struct UpdateCycleRow {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub start_date: String,
    pub end_date: String,
    pub state: String,
}

pub struct NewMilestoneRow {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub target_date: String,
    pub state: String,
}

pub struct UpdateMilestoneRow {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub target_date: String,
    pub state: String,
}

pub struct NewSavedViewRow {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub view_type: String,
    pub couch_doc_id: String,
    pub schema_name: String,
    pub schema_version: i64,
    pub actor: Actor,
}

pub struct UpdateSavedViewRow {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub view_type: String,
    pub couch_doc_id: String,
    pub schema_name: String,
    pub schema_version: i64,
}

pub struct NewWebhookRow {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub url: String,
    pub signing_secret: String,
    pub is_active: bool,
    pub created_by_user_uuid_id: String,
    pub events: Vec<String>,
}

pub struct NewWebhookDeliveryRow {
    pub id: String,
    pub webhook_id: String,
    pub workspace_id: String,
    pub event_id: String,
    pub event_type: String,
    pub attempt_count: i64,
    pub status: String,
    pub response_status: Option<i64>,
    pub error_message: Option<String>,
}

pub struct SavedViewQueryParams<'a> {
    pub workspace_id: &'a str,
    pub spec: &'a SavedViewSpec,
    pub assignee_actor_type: &'a str,
    pub assignee_actor_id: Option<&'a str>,
}

fn cycle_select(db: &Db) -> String {
    format!(
        "SELECT c.id, c.workspace_id, {} AS project_id, c.name, {} AS description, \
         c.start_date, c.end_date, c.state, {} AS created_at, {} AS updated_at \
         FROM cycles c",
        db.opt_text("c.project_id"),
        db.opt_text("c.description"),
        db.text("c.created_at"),
        db.text("c.updated_at"),
    )
}

async fn load_cycle_rollups(
    db: &Db,
    workspace_id: &str,
) -> Result<HashMap<String, PlanningRollup>, AppError> {
    let rows = sqlx::query(
        "SELECT ct.cycle_id, \
         CAST(COUNT(*) AS BIGINT) AS total_tasks, \
         CAST(COALESCE(SUM(CASE WHEN t.status = 'completed' THEN 1 ELSE 0 END), 0) AS BIGINT) AS completed_tasks, \
         CAST(COALESCE(SUM(CASE WHEN t.status = 'in_progress' THEN 1 ELSE 0 END), 0) AS BIGINT) AS in_progress_tasks \
         FROM cycle_tasks ct \
         JOIN cycles c ON c.id = ct.cycle_id \
         JOIN tasks t ON t.id = ct.task_id \
         WHERE c.workspace_id = $1 \
         GROUP BY ct.cycle_id",
    )
    .bind(workspace_id)
    .fetch_all(&db.pool)
    .await?;

    let mut map = HashMap::new();
    for row in rows {
        let cycle_id: String = row.try_get("cycle_id")?;
        let total: i64 = row.try_get("total_tasks")?;
        let completed: i64 = row.try_get("completed_tasks")?;
        let in_progress: i64 = row.try_get("in_progress_tasks")?;
        map.insert(
            cycle_id,
            PlanningRollup::compute(total, completed, in_progress),
        );
    }
    Ok(map)
}

fn cycle_from_row(row: &AnyRow, rollup: PlanningRollup) -> Result<Cycle, AppError> {
    Ok(Cycle {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        project_id: opt_col(row, "project_id")?,
        name: row.try_get("name")?,
        description: opt_col(row, "description")?,
        start_date: row.try_get("start_date")?,
        end_date: row.try_get("end_date")?,
        state: row.try_get("state")?,
        rollup,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn create_cycle(db: &Db, input: &NewCycleRow) -> Result<Cycle, AppError> {
    let sql = format!(
        "INSERT INTO cycles (id, workspace_id, project_id, name, description, start_date, end_date, state) \
         VALUES ($1, $2, {}, $4, {}, $6, $7, $8)",
        db.opt_in(3),
        db.opt_in(5),
    );
    sqlx::query(&sql)
        .bind(&input.id)
        .bind(&input.workspace_id)
        .bind(opt(&input.project_id))
        .bind(&input.name)
        .bind(opt(&input.description))
        .bind(&input.start_date)
        .bind(&input.end_date)
        .bind(&input.state)
        .execute(&db.pool)
        .await?;

    get_cycle(db, &input.workspace_id, &input.id)
        .await?
        .ok_or_else(|| AppError::Internal("Cycle missing right after insert.".into()))
}

pub async fn get_cycle(
    db: &Db,
    workspace_id: &str,
    cycle_id: &str,
) -> Result<Option<Cycle>, AppError> {
    let sql = format!(
        "{} WHERE c.workspace_id = $1 AND c.id = $2",
        cycle_select(db)
    );
    let Some(row) = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(cycle_id)
        .fetch_optional(&db.pool)
        .await?
    else {
        return Ok(None);
    };

    let mut rollups = load_cycle_rollups(db, workspace_id).await?;
    let rollup = rollups
        .remove(cycle_id)
        .unwrap_or_else(|| PlanningRollup::compute(0, 0, 0));
    Ok(Some(cycle_from_row(&row, rollup)?))
}

pub async fn get_cycle_by_id(db: &Db, cycle_id: &str) -> Result<Option<Cycle>, AppError> {
    let sql = format!("{} WHERE c.id = $1", cycle_select(db));
    let Some(row) = sqlx::query(&sql)
        .bind(cycle_id)
        .fetch_optional(&db.pool)
        .await?
    else {
        return Ok(None);
    };
    let workspace_id: String = row.try_get("workspace_id")?;
    let mut rollups = load_cycle_rollups(db, &workspace_id).await?;
    let rollup = rollups
        .remove(cycle_id)
        .unwrap_or_else(|| PlanningRollup::compute(0, 0, 0));
    Ok(Some(cycle_from_row(&row, rollup)?))
}

pub async fn list_cycles(
    db: &Db,
    workspace_id: &str,
    project_id: Option<&str>,
    state: Option<&str>,
) -> Result<Vec<Cycle>, AppError> {
    let mut sql = format!("{} WHERE c.workspace_id = $1", cycle_select(db));
    let mut idx = 2usize;
    let mut binds: Vec<String> = Vec::new();
    if let Some(pid) = project_id {
        sql.push_str(&format!(" AND c.project_id = ${idx}"));
        idx += 1;
        binds.push(pid.to_owned());
    }
    if let Some(st) = state {
        sql.push_str(&format!(" AND c.state = ${idx}"));
        binds.push(st.to_owned());
    }
    sql.push_str(" ORDER BY c.start_date ASC, c.created_at ASC, c.id ASC");

    let mut q = sqlx::query(&sql).bind(workspace_id);
    for b in &binds {
        q = q.bind(b);
    }
    let rows = q.fetch_all(&db.pool).await?;
    let mut rollups = load_cycle_rollups(db, workspace_id).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row.try_get("id")?;
        let rollup = rollups
            .remove(&id)
            .unwrap_or_else(|| PlanningRollup::compute(0, 0, 0));
        out.push(cycle_from_row(&row, rollup)?);
    }
    Ok(out)
}

pub async fn update_cycle(db: &Db, input: &UpdateCycleRow) -> Result<Option<Cycle>, AppError> {
    let sql = format!(
        "UPDATE cycles SET project_id = {}, name = $4, description = {}, \
         start_date = $6, end_date = $7, state = $8, updated_at = {} \
         WHERE workspace_id = $1 AND id = $2",
        db.opt_in(3),
        db.opt_in(5),
        db.now(),
    );
    let res = sqlx::query(&sql)
        .bind(&input.workspace_id)
        .bind(&input.id)
        .bind(opt(&input.project_id))
        .bind(&input.name)
        .bind(opt(&input.description))
        .bind(&input.start_date)
        .bind(&input.end_date)
        .bind(&input.state)
        .execute(&db.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }
    get_cycle(db, &input.workspace_id, &input.id).await
}

pub async fn delete_cycle(db: &Db, workspace_id: &str, cycle_id: &str) -> Result<bool, AppError> {
    let res = sqlx::query("DELETE FROM cycles WHERE workspace_id = $1 AND id = $2")
        .bind(workspace_id)
        .bind(cycle_id)
        .execute(&db.pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn assign_task_to_cycle(db: &Db, cycle_id: &str, task_id: &str) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO cycle_tasks (cycle_id, task_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(cycle_id)
    .bind(task_id)
    .execute(&db.pool)
    .await?;
    Ok(())
}

pub async fn remove_task_from_cycle(
    db: &Db,
    cycle_id: &str,
    task_id: &str,
) -> Result<bool, AppError> {
    let res = sqlx::query("DELETE FROM cycle_tasks WHERE cycle_id = $1 AND task_id = $2")
        .bind(cycle_id)
        .bind(task_id)
        .execute(&db.pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn list_cycle_tasks(db: &Db, cycle_id: &str) -> Result<Vec<TaskSummary>, AppError> {
    let sql = format!(
        "{} JOIN cycle_tasks ct ON ct.task_id = t.id WHERE ct.cycle_id = $1 \
         ORDER BY t.position ASC, t.created_at ASC, t.id ASC",
        task_select(db)
    );
    let rows = sqlx::query(&sql).bind(cycle_id).fetch_all(&db.pool).await?;
    rows.iter().map(task_from_row).collect()
}

// --- Milestones ---

fn milestone_select(db: &Db) -> String {
    format!(
        "SELECT m.id, m.workspace_id, {} AS project_id, m.name, {} AS description, \
         m.target_date, m.state, {} AS created_at, {} AS updated_at \
         FROM milestones m",
        db.opt_text("m.project_id"),
        db.opt_text("m.description"),
        db.text("m.created_at"),
        db.text("m.updated_at"),
    )
}

async fn load_milestone_rollups(
    db: &Db,
    workspace_id: &str,
) -> Result<HashMap<String, PlanningRollup>, AppError> {
    let rows = sqlx::query(
        "SELECT mt.milestone_id, \
         CAST(COUNT(*) AS BIGINT) AS total_tasks, \
         CAST(COALESCE(SUM(CASE WHEN t.status = 'completed' THEN 1 ELSE 0 END), 0) AS BIGINT) AS completed_tasks, \
         CAST(COALESCE(SUM(CASE WHEN t.status = 'in_progress' THEN 1 ELSE 0 END), 0) AS BIGINT) AS in_progress_tasks \
         FROM milestone_tasks mt \
         JOIN milestones m ON m.id = mt.milestone_id \
         JOIN tasks t ON t.id = mt.task_id \
         WHERE m.workspace_id = $1 \
         GROUP BY mt.milestone_id",
    )
    .bind(workspace_id)
    .fetch_all(&db.pool)
    .await?;

    let mut map = HashMap::new();
    for row in rows {
        let milestone_id: String = row.try_get("milestone_id")?;
        let total: i64 = row.try_get("total_tasks")?;
        let completed: i64 = row.try_get("completed_tasks")?;
        let in_progress: i64 = row.try_get("in_progress_tasks")?;
        map.insert(
            milestone_id,
            PlanningRollup::compute(total, completed, in_progress),
        );
    }
    Ok(map)
}

fn milestone_from_row(row: &AnyRow, rollup: PlanningRollup) -> Result<Milestone, AppError> {
    Ok(Milestone {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        project_id: opt_col(row, "project_id")?,
        name: row.try_get("name")?,
        description: opt_col(row, "description")?,
        target_date: row.try_get("target_date")?,
        state: row.try_get("state")?,
        rollup,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn create_milestone(db: &Db, input: &NewMilestoneRow) -> Result<Milestone, AppError> {
    let sql = format!(
        "INSERT INTO milestones (id, workspace_id, project_id, name, description, target_date, state) \
         VALUES ($1, $2, {}, $4, {}, $6, $7)",
        db.opt_in(3),
        db.opt_in(5),
    );
    sqlx::query(&sql)
        .bind(&input.id)
        .bind(&input.workspace_id)
        .bind(opt(&input.project_id))
        .bind(&input.name)
        .bind(opt(&input.description))
        .bind(&input.target_date)
        .bind(&input.state)
        .execute(&db.pool)
        .await?;

    get_milestone(db, &input.workspace_id, &input.id)
        .await?
        .ok_or_else(|| AppError::Internal("Milestone missing right after insert.".into()))
}

pub async fn get_milestone(
    db: &Db,
    workspace_id: &str,
    milestone_id: &str,
) -> Result<Option<Milestone>, AppError> {
    let sql = format!(
        "{} WHERE m.workspace_id = $1 AND m.id = $2",
        milestone_select(db)
    );
    let Some(row) = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(milestone_id)
        .fetch_optional(&db.pool)
        .await?
    else {
        return Ok(None);
    };

    let mut rollups = load_milestone_rollups(db, workspace_id).await?;
    let rollup = rollups
        .remove(milestone_id)
        .unwrap_or_else(|| PlanningRollup::compute(0, 0, 0));
    Ok(Some(milestone_from_row(&row, rollup)?))
}

pub async fn get_milestone_by_id(
    db: &Db,
    milestone_id: &str,
) -> Result<Option<Milestone>, AppError> {
    let sql = format!("{} WHERE m.id = $1", milestone_select(db));
    let Some(row) = sqlx::query(&sql)
        .bind(milestone_id)
        .fetch_optional(&db.pool)
        .await?
    else {
        return Ok(None);
    };
    let workspace_id: String = row.try_get("workspace_id")?;
    let mut rollups = load_milestone_rollups(db, &workspace_id).await?;
    let rollup = rollups
        .remove(milestone_id)
        .unwrap_or_else(|| PlanningRollup::compute(0, 0, 0));
    Ok(Some(milestone_from_row(&row, rollup)?))
}

pub async fn list_milestones(
    db: &Db,
    workspace_id: &str,
    project_id: Option<&str>,
    state: Option<&str>,
) -> Result<Vec<Milestone>, AppError> {
    let mut sql = format!("{} WHERE m.workspace_id = $1", milestone_select(db));
    let mut idx = 2usize;
    let mut binds: Vec<String> = Vec::new();
    if let Some(pid) = project_id {
        sql.push_str(&format!(" AND m.project_id = ${idx}"));
        idx += 1;
        binds.push(pid.to_owned());
    }
    if let Some(st) = state {
        sql.push_str(&format!(" AND m.state = ${idx}"));
        binds.push(st.to_owned());
    }
    sql.push_str(" ORDER BY m.target_date ASC, m.created_at ASC, m.id ASC");

    let mut q = sqlx::query(&sql).bind(workspace_id);
    for b in &binds {
        q = q.bind(b);
    }
    let rows = q.fetch_all(&db.pool).await?;
    let mut rollups = load_milestone_rollups(db, workspace_id).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row.try_get("id")?;
        let rollup = rollups
            .remove(&id)
            .unwrap_or_else(|| PlanningRollup::compute(0, 0, 0));
        out.push(milestone_from_row(&row, rollup)?);
    }
    Ok(out)
}

pub async fn update_milestone(
    db: &Db,
    input: &UpdateMilestoneRow,
) -> Result<Option<Milestone>, AppError> {
    let sql = format!(
        "UPDATE milestones SET project_id = {}, name = $4, description = {}, \
         target_date = $6, state = $7, updated_at = {} \
         WHERE workspace_id = $1 AND id = $2",
        db.opt_in(3),
        db.opt_in(5),
        db.now(),
    );
    let res = sqlx::query(&sql)
        .bind(&input.workspace_id)
        .bind(&input.id)
        .bind(opt(&input.project_id))
        .bind(&input.name)
        .bind(opt(&input.description))
        .bind(&input.target_date)
        .bind(&input.state)
        .execute(&db.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }
    get_milestone(db, &input.workspace_id, &input.id).await
}

pub async fn delete_milestone(
    db: &Db,
    workspace_id: &str,
    milestone_id: &str,
) -> Result<bool, AppError> {
    let res = sqlx::query("DELETE FROM milestones WHERE workspace_id = $1 AND id = $2")
        .bind(workspace_id)
        .bind(milestone_id)
        .execute(&db.pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn assign_task_to_milestone(
    db: &Db,
    milestone_id: &str,
    task_id: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO milestone_tasks (milestone_id, task_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(milestone_id)
    .bind(task_id)
    .execute(&db.pool)
    .await?;
    Ok(())
}

pub async fn remove_task_from_milestone(
    db: &Db,
    milestone_id: &str,
    task_id: &str,
) -> Result<bool, AppError> {
    let res = sqlx::query("DELETE FROM milestone_tasks WHERE milestone_id = $1 AND task_id = $2")
        .bind(milestone_id)
        .bind(task_id)
        .execute(&db.pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn list_milestone_tasks(
    db: &Db,
    milestone_id: &str,
) -> Result<Vec<TaskSummary>, AppError> {
    let sql = format!(
        "{} JOIN milestone_tasks mt ON mt.task_id = t.id WHERE mt.milestone_id = $1 \
         ORDER BY t.position ASC, t.created_at ASC, t.id ASC",
        task_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(milestone_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(task_from_row).collect()
}

// --- Saved Views ---

fn saved_view_select(db: &Db) -> String {
    format!(
        "SELECT sv.id, sv.workspace_id, {} AS project_id, sv.name, sv.view_type, \
         sv.couch_doc_id, sv.schema_name, CAST(sv.schema_version AS BIGINT) AS schema_version, \
         sv.created_by_actor_type, sv.created_by_actor_id, \
         {} AS created_at, {} AS updated_at \
         FROM saved_views sv",
        db.opt_text("sv.project_id"),
        db.text("sv.created_at"),
        db.text("sv.updated_at"),
    )
}

fn saved_view_from_row(row: &AnyRow) -> Result<SavedViewHeader, AppError> {
    let actor_raw: String = row.try_get("created_by_actor_type")?;
    let created_by_actor_type = parse_actor_type(&actor_raw).ok_or_else(|| {
        AppError::Internal(format!("Unknown actor_type in saved_views: {actor_raw}"))
    })?;
    Ok(SavedViewHeader {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        project_id: opt_col(row, "project_id")?,
        name: row.try_get("name")?,
        view_type: row.try_get("view_type")?,
        couch_doc_id: row.try_get("couch_doc_id")?,
        schema_name: row.try_get("schema_name")?,
        schema_version: row.try_get("schema_version")?,
        created_by_actor_type,
        created_by_actor_id: row.try_get("created_by_actor_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn insert_saved_view(
    db: &Db,
    input: &NewSavedViewRow,
) -> Result<SavedViewHeader, AppError> {
    let sql = format!(
        "INSERT INTO saved_views (id, workspace_id, project_id, name, view_type, \
         couch_doc_id, schema_name, schema_version, created_by_actor_type, created_by_actor_id) \
         VALUES ($1, $2, {}, $4, $5, $6, $7, $8, $9, $10)",
        db.opt_in(3),
    );
    sqlx::query(&sql)
        .bind(&input.id)
        .bind(&input.workspace_id)
        .bind(opt(&input.project_id))
        .bind(&input.name)
        .bind(&input.view_type)
        .bind(&input.couch_doc_id)
        .bind(&input.schema_name)
        .bind(input.schema_version)
        .bind(input.actor.actor_type.as_str())
        .bind(&input.actor.actor_id)
        .execute(&db.pool)
        .await?;

    get_saved_view(db, &input.workspace_id, &input.id)
        .await?
        .ok_or_else(|| AppError::Internal("Saved view missing right after insert.".into()))
}

pub async fn get_saved_view(
    db: &Db,
    workspace_id: &str,
    view_id: &str,
) -> Result<Option<SavedViewHeader>, AppError> {
    let sql = format!(
        "{} WHERE sv.workspace_id = $1 AND sv.id = $2",
        saved_view_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(view_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(saved_view_from_row).transpose()
}

pub async fn list_saved_views(
    db: &Db,
    workspace_id: &str,
    project_id: Option<&str>,
    view_type: Option<&str>,
) -> Result<Vec<SavedViewHeader>, AppError> {
    let mut sql = format!("{} WHERE sv.workspace_id = $1", saved_view_select(db));
    let mut idx = 2usize;
    let mut binds = Vec::new();
    if let Some(pid) = project_id {
        sql.push_str(&format!(" AND sv.project_id = ${idx}"));
        idx += 1;
        binds.push(pid.to_owned());
    }
    if let Some(vt) = view_type {
        sql.push_str(&format!(" AND sv.view_type = ${idx}"));
        binds.push(vt.to_owned());
    }
    sql.push_str(" ORDER BY sv.created_at ASC, sv.id ASC");

    let mut q = sqlx::query(&sql).bind(workspace_id);
    for b in &binds {
        q = q.bind(b);
    }
    let rows = q.fetch_all(&db.pool).await?;
    rows.iter().map(saved_view_from_row).collect()
}

pub async fn update_saved_view(
    db: &Db,
    input: &UpdateSavedViewRow,
) -> Result<Option<SavedViewHeader>, AppError> {
    let sql = format!(
        "UPDATE saved_views SET project_id = {}, name = $4, view_type = $5, \
         couch_doc_id = $6, schema_name = $7, schema_version = $8, updated_at = {} \
         WHERE workspace_id = $1 AND id = $2",
        db.opt_in(3),
        db.now(),
    );
    let res = sqlx::query(&sql)
        .bind(&input.workspace_id)
        .bind(&input.id)
        .bind(opt(&input.project_id))
        .bind(&input.name)
        .bind(&input.view_type)
        .bind(&input.couch_doc_id)
        .bind(&input.schema_name)
        .bind(input.schema_version)
        .execute(&db.pool)
        .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }
    get_saved_view(db, &input.workspace_id, &input.id).await
}

pub async fn delete_saved_view(
    db: &Db,
    workspace_id: &str,
    view_id: &str,
) -> Result<Option<SavedViewHeader>, AppError> {
    let existing = get_saved_view(db, workspace_id, view_id).await?;
    if existing.is_some() {
        sqlx::query("DELETE FROM saved_views WHERE workspace_id = $1 AND id = $2")
            .bind(workspace_id)
            .bind(view_id)
            .execute(&db.pool)
            .await?;
    }
    Ok(existing)
}

enum QueryVal {
    Text(String),
    Bool(bool),
}

/// Execute the relational task query backing a Saved View (thin card projections only).
pub async fn query_tasks_for_saved_view(
    db: &Db,
    params: &SavedViewQueryParams<'_>,
) -> Result<Vec<TaskSummary>, AppError> {
    let mut sql = format!("{} WHERE t.workspace_id = $1", task_select(db));
    let mut args: Vec<QueryVal> = vec![QueryVal::Text(params.workspace_id.to_owned())];
    let mut next_idx = 2usize;

    let filters: SavedViewFilters = params.spec.filters.clone().unwrap_or_default();

    if let Some(st) = &filters.status {
        sql.push_str(&format!(" AND t.status = ${next_idx}"));
        next_idx += 1;
        args.push(QueryVal::Text(st.clone()));
    } else if params.spec.include_completed == Some(false) {
        sql.push_str(" AND t.status NOT IN ('completed', 'cancelled')");
    }

    if params.spec.include_subtasks == Some(false) {
        sql.push_str(" AND t.parent_task_id IS NULL");
    }

    if let Some(pid) = &filters.project_id {
        sql.push_str(&format!(" AND t.project_id = ${next_idx}"));
        next_idx += 1;
        args.push(QueryVal::Text(pid.clone()));
    }
    if let Some(lid) = &filters.list_id {
        sql.push_str(&format!(" AND t.list_id = ${next_idx}"));
        next_idx += 1;
        args.push(QueryVal::Text(lid.clone()));
    }
    if let Some(wf) = &filters.workflow_flag_id {
        sql.push_str(&format!(" AND t.workflow_flag_id = ${next_idx}"));
        next_idx += 1;
        args.push(QueryVal::Text(wf.clone()));
    }
    if let Some(tid) = &filters.tag_id {
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM task_tags tt WHERE tt.task_id = t.id AND tt.tag_id = ${next_idx})"
        ));
        next_idx += 1;
        args.push(QueryVal::Text(tid.clone()));
    }
    if let Some(cid) = &filters.cycle_id {
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM cycle_tasks ct WHERE ct.task_id = t.id AND ct.cycle_id = ${next_idx})"
        ));
        next_idx += 1;
        args.push(QueryVal::Text(cid.clone()));
    }
    if let Some(mid) = &filters.milestone_id {
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM milestone_tasks mt WHERE mt.task_id = t.id AND mt.milestone_id = ${next_idx})"
        ));
        next_idx += 1;
        args.push(QueryVal::Text(mid.clone()));
    }
    if let Some(hz) = &filters.horizon {
        sql.push_str(&format!(" AND t.horizon = ${next_idx}"));
        next_idx += 1;
        args.push(QueryVal::Text(hz.clone()));
    }
    if let Some(hk) = &filters.horizon_key {
        sql.push_str(&format!(" AND t.horizon_key = ${next_idx}"));
        next_idx += 1;
        args.push(QueryVal::Text(hk.clone()));
    }
    if let Some(tk) = &filters.task_kind {
        sql.push_str(&format!(" AND t.task_kind = ${next_idx}"));
        next_idx += 1;
        args.push(QueryVal::Text(tk.clone()));
    }
    if let Some(imp) = filters.is_important {
        sql.push_str(&format!(" AND t.is_important = ${next_idx}"));
        next_idx += 1;
        args.push(QueryVal::Bool(imp));
    }
    if filters.assigned_only == Some(true) {
        if let Some(aid) = params.assignee_actor_id {
            let i1 = next_idx;
            let i2 = next_idx + 1;
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM task_assignees ta WHERE ta.task_id = t.id \
                 AND ta.actor_type = ${i1} AND ta.actor_id = ${i2})"
            ));
            next_idx += 2;
            args.push(QueryVal::Text(params.assignee_actor_type.to_owned()));
            args.push(QueryVal::Text(aid.to_owned()));
        } else {
            sql.push_str(" AND 1 = 0");
        }
    }
    if let Some(before) = &filters.due_before {
        sql.push_str(&format!(
            " AND t.due_date IS NOT NULL AND t.due_date != '' AND t.due_date <= ${next_idx}"
        ));
        next_idx += 1;
        args.push(QueryVal::Text(before.clone()));
    }
    if let Some(after) = &filters.due_after {
        sql.push_str(&format!(
            " AND t.due_date IS NOT NULL AND t.due_date != '' AND t.due_date >= ${next_idx}"
        ));
        args.push(QueryVal::Text(after.clone()));
    }

    let order_dir = match params.spec.sort_order.as_deref() {
        Some("desc") => "DESC",
        _ => "ASC",
    };
    let order_col = match params.spec.sort_by.as_deref() {
        Some("due_date") => format!("COALESCE(NULLIF(t.due_date, ''), '9999-12-31') {order_dir}"),
        Some("priority") => format!("t.priority {order_dir}"),
        Some("created_at") => format!("t.created_at {order_dir}"),
        Some("updated_at") => format!("t.updated_at {order_dir}"),
        Some("title") => format!("t.title {order_dir}"),
        _ => format!("t.position {order_dir}"),
    };
    sql.push_str(&format!(
        " ORDER BY {order_col}, t.created_at ASC, t.id ASC"
    ));

    let mut q = sqlx::query(&sql);
    for arg in &args {
        match arg {
            QueryVal::Text(s) => q = q.bind(s),
            QueryVal::Bool(b) => q = q.bind(*b),
        }
    }
    let rows = q.fetch_all(&db.pool).await?;
    rows.iter().map(task_from_row).collect()
}

// --- Workspace Webhooks & Deliveries ---

pub fn generate_webhook_secret() -> String {
    let raw = format!("{}-{}", Uuid::new_v4(), Uuid::new_v4());
    let digest = Sha256::digest(raw.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("whsec_{hex}")
}

fn webhook_select(db: &Db) -> String {
    format!(
        "SELECT w.id, w.workspace_id, w.name, w.url, {} AS is_active, \
         w.created_by_user_uuid_id, {} AS created_at, {} AS updated_at \
         FROM workspace_webhooks w",
        db.flag("w.is_active"),
        db.text("w.created_at"),
        db.text("w.updated_at"),
    )
}

async fn load_webhook_events_map(
    db: &Db,
    workspace_id: &str,
) -> Result<HashMap<String, Vec<String>>, AppError> {
    let rows = sqlx::query(
        "SELECT e.webhook_id, e.event_type FROM workspace_webhook_events e \
         JOIN workspace_webhooks w ON w.id = e.webhook_id \
         WHERE w.workspace_id = $1 \
         ORDER BY e.event_type ASC",
    )
    .bind(workspace_id)
    .fetch_all(&db.pool)
    .await?;

    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for row in rows {
        let wid: String = row.try_get("webhook_id")?;
        let ev: String = row.try_get("event_type")?;
        map.entry(wid).or_default().push(ev);
    }
    Ok(map)
}

fn webhook_from_row(row: &AnyRow, events: Vec<String>) -> Result<WorkspaceWebhookView, AppError> {
    Ok(WorkspaceWebhookView {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        name: row.try_get("name")?,
        url: row.try_get("url")?,
        events,
        is_active: flag_col(row, "is_active")?,
        created_by_user_uuid_id: row.try_get("created_by_user_uuid_id")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub async fn create_webhook(
    db: &Db,
    input: &NewWebhookRow,
) -> Result<CreatedWorkspaceWebhook, AppError> {
    let mut tx = db.pool.begin().await?;
    sqlx::query(
        "INSERT INTO workspace_webhooks \
         (id, workspace_id, name, url, signing_secret, is_active, created_by_user_uuid_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(&input.id)
    .bind(&input.workspace_id)
    .bind(&input.name)
    .bind(&input.url)
    .bind(&input.signing_secret)
    .bind(input.is_active)
    .bind(&input.created_by_user_uuid_id)
    .execute(&mut *tx)
    .await?;

    for ev in &input.events {
        sqlx::query(
            "INSERT INTO workspace_webhook_events (webhook_id, event_type) \
             VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(&input.id)
        .bind(ev)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let webhook = get_webhook(db, &input.workspace_id, &input.id)
        .await?
        .ok_or_else(|| AppError::Internal("Webhook missing right after insert.".into()))?;
    Ok(CreatedWorkspaceWebhook {
        webhook,
        signing_secret: input.signing_secret.clone(),
    })
}

pub async fn get_webhook(
    db: &Db,
    workspace_id: &str,
    webhook_id: &str,
) -> Result<Option<WorkspaceWebhookView>, AppError> {
    let sql = format!(
        "{} WHERE w.workspace_id = $1 AND w.id = $2",
        webhook_select(db)
    );
    let Some(row) = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(webhook_id)
        .fetch_optional(&db.pool)
        .await?
    else {
        return Ok(None);
    };
    let mut events_map = load_webhook_events_map(db, workspace_id).await?;
    let events = events_map.remove(webhook_id).unwrap_or_default();
    Ok(Some(webhook_from_row(&row, events)?))
}

pub async fn list_webhooks(
    db: &Db,
    workspace_id: &str,
) -> Result<Vec<WorkspaceWebhookView>, AppError> {
    let sql = format!(
        "{} WHERE w.workspace_id = $1 ORDER BY w.created_at ASC, w.id ASC",
        webhook_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    let mut events_map = load_webhook_events_map(db, workspace_id).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row.try_get("id")?;
        let events = events_map.remove(&id).unwrap_or_default();
        out.push(webhook_from_row(&row, events)?);
    }
    Ok(out)
}

pub async fn update_webhook(
    db: &Db,
    workspace_id: &str,
    webhook_id: &str,
    name: &str,
    url: &str,
    is_active: bool,
    events: Option<&[String]>,
) -> Result<Option<WorkspaceWebhookView>, AppError> {
    let mut tx = db.pool.begin().await?;
    let update_sql = format!(
        "UPDATE workspace_webhooks SET name = $3, url = $4, is_active = $5, updated_at = {} \
         WHERE workspace_id = $1 AND id = $2",
        db.now(),
    );
    let res = sqlx::query(&update_sql)
        .bind(workspace_id)
        .bind(webhook_id)
        .bind(name)
        .bind(url)
        .bind(is_active)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }

    if let Some(ev_list) = events {
        sqlx::query("DELETE FROM workspace_webhook_events WHERE webhook_id = $1")
            .bind(webhook_id)
            .execute(&mut *tx)
            .await?;
        for ev in ev_list {
            sqlx::query(
                "INSERT INTO workspace_webhook_events (webhook_id, event_type) \
                 VALUES ($1, $2) ON CONFLICT DO NOTHING",
            )
            .bind(webhook_id)
            .bind(ev)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;

    get_webhook(db, workspace_id, webhook_id).await
}

pub async fn delete_webhook(
    db: &Db,
    workspace_id: &str,
    webhook_id: &str,
) -> Result<bool, AppError> {
    let res = sqlx::query("DELETE FROM workspace_webhooks WHERE workspace_id = $1 AND id = $2")
        .bind(workspace_id)
        .bind(webhook_id)
        .execute(&db.pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Internal lookup used by `EventDispatcher`; signing secret stays out of HTTP DTOs and logs.
pub async fn find_matching_webhook_targets(
    db: &Db,
    workspace_id: &str,
    event_type: &str,
) -> Result<Vec<WebhookTarget>, AppError> {
    let rows = sqlx::query(
        "SELECT DISTINCT w.id, w.workspace_id, w.url, w.signing_secret \
         FROM workspace_webhooks w \
         JOIN workspace_webhook_events e ON e.webhook_id = w.id \
         WHERE w.workspace_id = $1 AND w.is_active = $2 AND (e.event_type = '*' OR e.event_type = $3) \
         ORDER BY w.id ASC",
    )
    .bind(workspace_id)
    .bind(true)
    .bind(event_type)
    .fetch_all(&db.pool)
    .await?;

    let mut targets = Vec::with_capacity(rows.len());
    for row in rows {
        targets.push(WebhookTarget {
            id: row.try_get("id")?,
            workspace_id: row.try_get("workspace_id")?,
            url: row.try_get("url")?,
            signing_secret: row.try_get("signing_secret")?,
        });
    }
    Ok(targets)
}

pub async fn record_webhook_delivery(
    db: &Db,
    input: &NewWebhookDeliveryRow,
) -> Result<(), AppError> {
    let status_val = input.response_status.unwrap_or(0);
    let sql = format!(
        "INSERT INTO webhook_deliveries \
         (id, webhook_id, workspace_id, event_id, event_type, attempt_count, status, response_status, error_message) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, {}, {})",
        db.opt_num_in(8),
        db.opt_in(9),
    );
    sqlx::query(&sql)
        .bind(&input.id)
        .bind(&input.webhook_id)
        .bind(&input.workspace_id)
        .bind(&input.event_id)
        .bind(&input.event_type)
        .bind(input.attempt_count)
        .bind(&input.status)
        .bind(status_val)
        .bind(opt(&input.error_message))
        .execute(&db.pool)
        .await?;
    Ok(())
}

pub async fn list_webhook_deliveries(
    db: &Db,
    workspace_id: &str,
    webhook_id: &str,
) -> Result<Vec<WebhookDeliveryRecord>, AppError> {
    let sql = format!(
        "SELECT id, webhook_id, workspace_id, event_id, event_type, \
         CAST(attempt_count AS BIGINT) AS attempt_count, status, \
         {} AS response_status, {} AS error_message, {} AS delivered_at \
         FROM webhook_deliveries \
         WHERE workspace_id = $1 AND webhook_id = $2 \
         ORDER BY delivered_at DESC, id DESC LIMIT 100",
        db.opt_num_out("response_status"),
        db.opt_text("error_message"),
        db.text("delivered_at"),
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(webhook_id)
        .fetch_all(&db.pool)
        .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(WebhookDeliveryRecord {
            id: row.try_get("id")?,
            webhook_id: row.try_get("webhook_id")?,
            workspace_id: row.try_get("workspace_id")?,
            event_id: row.try_get("event_id")?,
            event_type: row.try_get("event_type")?,
            attempt_count: row.try_get("attempt_count")?,
            status: row.try_get("status")?,
            response_status: opt_num_col(&row, "response_status")?,
            error_message: opt_col(&row, "error_message")?,
            delivered_at: row.try_get("delivered_at")?,
        });
    }
    Ok(out)
}
