//! PostgreSQL and SQLite repository for separate optional `goals` and `goal_links`.

use std::collections::BTreeSet;

use sqlx::{Row, any::AnyRow};

use crate::{
    core::error::AppError,
    dal::local::db::{Db, opt, opt_col, opt_float, opt_float_col, opt_num, opt_num_col},
    domain::models::planning::{GoalLink, GoalProgress},
};

#[derive(Debug, Clone)]
pub struct GoalRow {
    pub id: String,
    pub workspace_id: Option<String>,
    pub owner_user_uuid_id: String,
    pub parent_goal_id: Option<String>,
    pub user_role_id: Option<String>,
    pub title: String,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub target_value: Option<f64>,
    pub current_value: Option<f64>,
    pub unit: Option<String>,
    pub visibility: String,
    pub couch_doc_id: Option<String>,
    pub schema_name: Option<String>,
    pub schema_version: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

fn goal_select(db: &Db) -> String {
    format!(
        "SELECT g.id, {} AS workspace_id, g.owner_user_uuid_id, {} AS parent_goal_id, \
         {} AS user_role_id, g.title, {} AS horizon, {} AS horizon_key, \
         {} AS target_value, {} AS current_value, {} AS unit, g.visibility, \
         {} AS couch_doc_id, {} AS schema_name, {} AS schema_version, \
         {} AS created_at, {} AS updated_at FROM goals g",
        db.opt_text("g.workspace_id"),
        db.opt_text("g.parent_goal_id"),
        db.opt_text("g.user_role_id"),
        db.opt_text("g.horizon"),
        db.opt_text("g.horizon_key"),
        db.opt_text("g.target_value"),
        db.opt_text("g.current_value"),
        db.opt_text("g.unit"),
        db.opt_text("g.couch_doc_id"),
        db.opt_text("g.schema_name"),
        db.opt_num_out("g.schema_version"),
        db.text("g.created_at"),
        db.text("g.updated_at"),
    )
}

fn goal_from_row(row: &AnyRow) -> Result<GoalRow, AppError> {
    Ok(GoalRow {
        id: row.try_get("id")?,
        workspace_id: opt_col(row, "workspace_id")?,
        owner_user_uuid_id: row.try_get("owner_user_uuid_id")?,
        parent_goal_id: opt_col(row, "parent_goal_id")?,
        user_role_id: opt_col(row, "user_role_id")?,
        title: row.try_get("title")?,
        horizon: opt_col(row, "horizon")?,
        horizon_key: opt_col(row, "horizon_key")?,
        target_value: opt_float_col(row, "target_value")?,
        current_value: opt_float_col(row, "current_value")?,
        unit: opt_col(row, "unit")?,
        visibility: row.try_get("visibility")?,
        couch_doc_id: opt_col(row, "couch_doc_id")?,
        schema_name: opt_col(row, "schema_name")?,
        schema_version: opt_num_col(row, "schema_version")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub struct NewGoalRow {
    pub id: String,
    pub workspace_id: Option<String>,
    pub owner_user_uuid_id: String,
    pub parent_goal_id: Option<String>,
    pub user_role_id: Option<String>,
    pub title: String,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub target_value: Option<f64>,
    pub current_value: Option<f64>,
    pub unit: Option<String>,
    pub couch_doc_id: Option<String>,
    pub schema_name: Option<String>,
    pub schema_version: Option<i64>,
}

pub struct UpdateGoalRow {
    pub id: String,
    pub parent_goal_id: Option<String>,
    pub user_role_id: Option<String>,
    pub title: String,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub target_value: Option<f64>,
    pub current_value: Option<f64>,
    pub unit: Option<String>,
    pub couch_doc_id: Option<String>,
    pub schema_name: Option<String>,
    pub schema_version: Option<i64>,
}

pub async fn get_goal(db: &Db, goal_id: &str) -> Result<Option<GoalRow>, AppError> {
    let sql = format!("{} WHERE g.id = $1", goal_select(db));
    let row = sqlx::query(&sql)
        .bind(goal_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(goal_from_row).transpose()
}

pub async fn verify_no_goal_cycle(
    db: &Db,
    goal_id: Option<&str>,
    parent_goal_id: &str,
) -> Result<(), AppError> {
    if goal_id == Some(parent_goal_id) {
        return Err(AppError::Unprocessable {
            code: "goal_cycle",
            text: "A goal cannot be its own parent.".into(),
            details: Some(serde_json::json!({
                "goal_id": goal_id,
                "parent_goal_id": parent_goal_id,
            })),
        });
    }

    let mut current = Some(parent_goal_id.to_owned());
    let mut depth = 0usize;
    while let Some(cur_id) = current {
        depth += 1;
        if depth > 256 {
            return Err(AppError::Unprocessable {
                code: "goal_cycle",
                text: "Goal hierarchy exceeds maximum depth.".into(),
                details: None,
            });
        }
        let sql = format!(
            "SELECT {} AS parent_goal_id FROM goals WHERE id = $1",
            db.opt_text("parent_goal_id")
        );
        let row = sqlx::query(&sql)
            .bind(&cur_id)
            .fetch_optional(&db.pool)
            .await?;
        let Some(row) = row else {
            return Err(AppError::Validation {
                text: "Parent goal was not found.".into(),
                details: Some(serde_json::json!({ "field": "parent_goal_id" })),
            });
        };
        let next = opt_col(&row, "parent_goal_id")?;
        if let Some(gid) = goal_id
            && next.as_deref() == Some(gid)
        {
            return Err(AppError::Unprocessable {
                code: "goal_cycle",
                text: "Goal parent update creates a cycle.".into(),
                details: Some(serde_json::json!({
                    "goal_id": gid,
                    "parent_goal_id": parent_goal_id,
                })),
            });
        }
        current = next;
    }

    Ok(())
}

pub async fn insert_goal(db: &Db, row: &NewGoalRow) -> Result<GoalRow, AppError> {
    let sql = format!(
        "INSERT INTO goals (id, workspace_id, owner_user_uuid_id, parent_goal_id, user_role_id, \
         title, horizon, horizon_key, target_value, current_value, unit, visibility, \
         couch_doc_id, schema_name, schema_version) \
         VALUES ($1, {}, $3, {}, {}, $6, {}, {}, {}, {}, {}, 'private', {}, {}, {})",
        db.opt_in(2),
        db.opt_in(4),
        db.opt_in(5),
        db.opt_in(7),
        db.opt_in(8),
        db.opt_float_in(9),
        db.opt_float_in(10),
        db.opt_in(11),
        db.opt_in(12),
        db.opt_in(13),
        db.opt_num_in(14),
    );
    sqlx::query(&sql)
        .bind(&row.id)
        .bind(opt(&row.workspace_id))
        .bind(&row.owner_user_uuid_id)
        .bind(opt(&row.parent_goal_id))
        .bind(opt(&row.user_role_id))
        .bind(&row.title)
        .bind(opt(&row.horizon))
        .bind(opt(&row.horizon_key))
        .bind(opt_float(row.target_value))
        .bind(opt_float(row.current_value))
        .bind(opt(&row.unit))
        .bind(opt(&row.couch_doc_id))
        .bind(opt(&row.schema_name))
        .bind(opt_num(row.schema_version))
        .execute(&db.pool)
        .await?;

    get_goal(db, &row.id)
        .await?
        .ok_or_else(|| AppError::Internal("Created goal could not be reloaded.".into()))
}

pub async fn update_goal(db: &Db, patch: &UpdateGoalRow) -> Result<GoalRow, AppError> {
    let sql = format!(
        "UPDATE goals SET parent_goal_id = {}, user_role_id = {}, title = $3, \
         horizon = {}, horizon_key = {}, target_value = {}, current_value = {}, \
         unit = {}, couch_doc_id = {}, schema_name = {}, schema_version = {}, \
         updated_at = {} WHERE id = $12",
        db.opt_in(1),
        db.opt_in(2),
        db.opt_in(4),
        db.opt_in(5),
        db.opt_float_in(6),
        db.opt_float_in(7),
        db.opt_in(8),
        db.opt_in(9),
        db.opt_in(10),
        db.opt_num_in(11),
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(opt(&patch.parent_goal_id))
        .bind(opt(&patch.user_role_id))
        .bind(&patch.title)
        .bind(opt(&patch.horizon))
        .bind(opt(&patch.horizon_key))
        .bind(opt_float(patch.target_value))
        .bind(opt_float(patch.current_value))
        .bind(opt(&patch.unit))
        .bind(opt(&patch.couch_doc_id))
        .bind(opt(&patch.schema_name))
        .bind(opt_num(patch.schema_version))
        .bind(&patch.id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found("Goal was not found."));
    }
    get_goal(db, &patch.id)
        .await?
        .ok_or_else(|| AppError::not_found("Goal was not found."))
}

pub async fn delete_goal(db: &Db, goal_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM goals WHERE id = $1")
        .bind(goal_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn list_goals_for_user(
    db: &Db,
    caller_app_id: &str,
    user_uuid_id: Option<&str>,
    agent_workspace_id: Option<&str>,
    horizon: Option<&str>,
    horizon_key: Option<&str>,
) -> Result<Vec<GoalRow>, AppError> {
    let mut joins = String::from(" LEFT JOIN workspaces w ON w.id = g.workspace_id ");
    let mut conditions: Vec<String> = Vec::new();
    let mut binds: Vec<String> = Vec::new();

    if let Some(ws_id) = agent_workspace_id {
        binds.push(ws_id.to_owned());
        conditions.push(format!("g.workspace_id = ${}", binds.len()));
    } else if caller_app_id != "tasks" {
        binds.push(caller_app_id.to_owned());
        conditions.push(format!(
            "g.workspace_id IS NOT NULL AND w.owner_app_id = ${} AND w.kind IN ('app', 'team')",
            binds.len()
        ));
    } else if let Some(user_uuid) = user_uuid_id {
        binds.push(user_uuid.to_owned());
        let idx = binds.len();
        let member_match = db.uuid_eq("wm.user_uuid_id", idx);
        let goal_owner_match = db.uuid_eq("g.owner_user_uuid_id", idx);
        let ws_owner_match = db.uuid_eq("w.owner_user_uuid_id", idx);
        joins.push_str(&format!(
            " LEFT JOIN workspace_members wm ON wm.workspace_id = w.id AND {member_match} "
        ));
        conditions.push(format!(
            "((g.workspace_id IS NULL AND {goal_owner_match}) \
             OR (g.workspace_id IS NOT NULL AND ({ws_owner_match} OR wm.user_uuid_id IS NOT NULL)))"
        ));
    } else {
        return Ok(Vec::new());
    }

    if let Some(hz) = horizon {
        binds.push(hz.to_owned());
        conditions.push(format!("g.horizon = ${}", binds.len()));
    }
    if let Some(hk) = horizon_key {
        binds.push(hk.to_owned());
        conditions.push(format!("g.horizon_key = ${}", binds.len()));
    }

    let sql = format!(
        "{}{} WHERE {} ORDER BY g.created_at, g.id",
        goal_select(db),
        joins,
        conditions.join(" AND ")
    );
    let mut query = sqlx::query(&sql);
    for b in binds {
        query = query.bind(b);
    }
    let rows = query.fetch_all(&db.pool).await?;
    rows.iter().map(goal_from_row).collect()
}

pub async fn add_goal_link(
    db: &Db,
    goal_id: &str,
    target_type: &str,
    target_id: &str,
) -> Result<GoalLink, AppError> {
    sqlx::query(
        "INSERT INTO goal_links (goal_id, target_type, target_id) VALUES ($1, $2, $3) \
         ON CONFLICT (goal_id, target_type, target_id) DO NOTHING",
    )
    .bind(goal_id)
    .bind(target_type)
    .bind(target_id)
    .execute(&db.pool)
    .await?;

    let sql = format!(
        "SELECT goal_id, target_type, target_id, {} AS created_at FROM goal_links \
         WHERE goal_id = $1 AND target_type = $2 AND target_id = $3",
        db.text("created_at")
    );
    let row = sqlx::query(&sql)
        .bind(goal_id)
        .bind(target_type)
        .bind(target_id)
        .fetch_one(&db.pool)
        .await?;
    Ok(GoalLink {
        goal_id: row.try_get("goal_id")?,
        target_type: row.try_get("target_type")?,
        target_id: row.try_get("target_id")?,
        created_at: row.try_get("created_at")?,
    })
}

pub async fn list_goal_links(db: &Db, goal_id: &str) -> Result<Vec<GoalLink>, AppError> {
    let sql = format!(
        "SELECT goal_id, target_type, target_id, {} AS created_at FROM goal_links \
         WHERE goal_id = $1 ORDER BY target_type, target_id",
        db.text("created_at")
    );
    let rows = sqlx::query(&sql).bind(goal_id).fetch_all(&db.pool).await?;
    rows.iter()
        .map(|r| {
            Ok(GoalLink {
                goal_id: r.try_get("goal_id")?,
                target_type: r.try_get("target_type")?,
                target_id: r.try_get("target_id")?,
                created_at: r.try_get("created_at")?,
            })
        })
        .collect()
}

pub async fn remove_goal_link(
    db: &Db,
    goal_id: &str,
    target_type: &str,
    target_id: &str,
) -> Result<bool, AppError> {
    let done = sqlx::query(
        "DELETE FROM goal_links WHERE goal_id = $1 AND target_type = $2 AND target_id = $3",
    )
    .bind(goal_id)
    .bind(target_type)
    .bind(target_id)
    .execute(&db.pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn compute_goal_progress(db: &Db, goal: &GoalRow) -> Result<GoalProgress, AppError> {
    compute_goal_progress_depth(db, goal, 0).await
}

fn compute_goal_progress_depth<'a>(
    db: &'a Db,
    goal: &'a GoalRow,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<GoalProgress, AppError>> + Send + 'a>>
{
    Box::pin(async move {
        let links = list_goal_links(db, &goal.id).await?;
        let mut task_statuses: BTreeSet<(String, String)> = BTreeSet::new();

        for link in &links {
            match link.target_type.as_str() {
                "task" => {
                    if let Some(row) = sqlx::query("SELECT id, status FROM tasks WHERE id = $1")
                        .bind(&link.target_id)
                        .fetch_optional(&db.pool)
                        .await?
                    {
                        let id: String = row.try_get("id")?;
                        let st: String = row.try_get("status")?;
                        task_statuses.insert((id, st));
                    }
                }
                "list" => {
                    let rows = sqlx::query("SELECT id, status FROM tasks WHERE list_id = $1")
                        .bind(&link.target_id)
                        .fetch_all(&db.pool)
                        .await?;
                    for row in rows {
                        let id: String = row.try_get("id")?;
                        let st: String = row.try_get("status")?;
                        task_statuses.insert((id, st));
                    }
                }
                "project" => {
                    let rows = sqlx::query("SELECT id, status FROM tasks WHERE project_id = $1")
                        .bind(&link.target_id)
                        .fetch_all(&db.pool)
                        .await?;
                    for row in rows {
                        let id: String = row.try_get("id")?;
                        let st: String = row.try_get("status")?;
                        task_statuses.insert((id, st));
                    }
                }
                _ => {}
            }
        }

        let linked_tasks_total = task_statuses.len() as i64;
        let linked_tasks_completed = task_statuses
            .iter()
            .filter(|(_, st)| st == "completed")
            .count() as i64;

        let child_sql = format!("{} WHERE g.parent_goal_id = $1", goal_select(db));
        let child_rows = sqlx::query(&child_sql)
            .bind(&goal.id)
            .fetch_all(&db.pool)
            .await?;
        let child_goals_count = child_rows.len() as i64;

        let mut child_pct_sum = 0.0f64;
        if depth < 32 {
            for r in &child_rows {
                let child_goal = goal_from_row(r)?;
                let child_prog = compute_goal_progress_depth(db, &child_goal, depth + 1).await?;
                child_pct_sum += child_prog.progress_percent;
            }
        }

        let progress_percent = if let Some(target) = goal.target_value
            && target > 0.0
        {
            let current = goal.current_value.unwrap_or(0.0);
            ((current / target) * 100.0).clamp(0.0, 100.0)
        } else {
            let denom = linked_tasks_total + child_goals_count;
            if denom > 0 {
                let num = (linked_tasks_completed as f64) * 100.0 + child_pct_sum;
                (num / (denom as f64)).clamp(0.0, 100.0)
            } else {
                0.0
            }
        };

        Ok(GoalProgress {
            progress_percent,
            linked_tasks_total,
            linked_tasks_completed,
            child_goals_count,
        })
    })
}
