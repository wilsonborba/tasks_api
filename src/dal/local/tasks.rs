//! PostgreSQL and SQLite repository for tasks, multi-level subtasks, and smart views.

use std::collections::{BTreeSet, VecDeque};

use sqlx::{Row, any::AnyRow};

use crate::{
    core::error::AppError,
    dal::local::db::{Db, flag_col, opt, opt_col, opt_num, opt_num_col},
    domain::models::{
        auth::Actor,
        tasks::{PublicSubtaskView, SmartView, TaskSummary, parse_actor_type},
    },
};

pub(crate) fn task_select(db: &Db) -> String {
    format!(
        "SELECT t.id, t.workspace_id, {} AS project_id, {} AS list_id, {} AS parent_task_id, \
         {} AS task_key, t.title, t.owner_app_id, t.created_via_app_id, t.actor_type, t.actor_id, \
         {} AS on_behalf_of_user_uuid_id, t.task_kind, t.status, {} AS workflow_flag_id, \
         CAST(t.priority AS INTEGER) AS priority, {} AS is_important, \
         {} AS my_day_date, {} AS horizon, {} AS horizon_key, \
         {} AS start_date, {} AS due_date, {} AS next_due_at, \
         CAST(t.position AS BIGINT) AS position, t.visibility, \
         CAST(t.revision AS BIGINT) AS revision, {} AS couch_doc_id, \
         {} AS schema_name, {} AS schema_version, {} AS completed_at, \
         {} AS created_at, {} AS updated_at \
         FROM tasks t",
        db.opt_text("t.project_id"),
        db.opt_text("t.list_id"),
        db.opt_text("t.parent_task_id"),
        db.opt_text("t.task_key"),
        db.opt_text("t.on_behalf_of_user_uuid_id"),
        db.opt_text("t.workflow_flag_id"),
        db.flag("t.is_important"),
        db.opt_text("t.my_day_date"),
        db.opt_text("t.horizon"),
        db.opt_text("t.horizon_key"),
        db.opt_text("t.start_date"),
        db.opt_text("t.due_date"),
        db.opt_text("t.next_due_at"),
        db.opt_text("t.couch_doc_id"),
        db.opt_text("t.schema_name"),
        db.opt_num_out("t.schema_version"),
        db.opt_text("t.completed_at"),
        db.text("t.created_at"),
        db.text("t.updated_at"),
    )
}

pub(crate) fn task_from_row(row: &AnyRow) -> Result<TaskSummary, AppError> {
    let actor_raw: String = row.try_get("actor_type")?;
    let actor_type = parse_actor_type(&actor_raw)
        .ok_or_else(|| AppError::Internal(format!("Unknown actor_type in DB: {actor_raw}")))?;
    let couch_doc_id = opt_col(row, "couch_doc_id")?;
    let has_body = couch_doc_id.is_some();

    Ok(TaskSummary {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        project_id: opt_col(row, "project_id")?,
        list_id: opt_col(row, "list_id")?,
        parent_task_id: opt_col(row, "parent_task_id")?,
        task_key: opt_col(row, "task_key")?,
        title: row.try_get("title")?,
        owner_app_id: row.try_get("owner_app_id")?,
        created_via_app_id: row.try_get("created_via_app_id")?,
        actor_type,
        actor_id: row.try_get("actor_id")?,
        on_behalf_of_user_uuid_id: opt_col(row, "on_behalf_of_user_uuid_id")?,
        task_kind: row.try_get("task_kind")?,
        status: row.try_get("status")?,
        workflow_flag_id: opt_col(row, "workflow_flag_id")?,
        priority: row.try_get("priority")?,
        is_important: flag_col(row, "is_important")?,
        my_day_date: opt_col(row, "my_day_date")?,
        horizon: opt_col(row, "horizon")?,
        horizon_key: opt_col(row, "horizon_key")?,
        start_date: opt_col(row, "start_date")?,
        due_date: opt_col(row, "due_date")?,
        next_due_at: opt_col(row, "next_due_at")?,
        position: row.try_get("position")?,
        visibility: row.try_get("visibility")?,
        revision: row.try_get("revision")?,
        has_body,
        couch_doc_id,
        schema_name: opt_col(row, "schema_name")?,
        schema_version: opt_num_col(row, "schema_version")?,
        completed_at: opt_col(row, "completed_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

pub struct NewTaskRow {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub task_key: Option<String>,
    pub title: String,
    pub owner_app_id: String,
    pub created_via_app_id: String,
    pub actor: Actor,
    pub task_kind: String,
    pub status: String,
    pub workflow_flag_id: Option<String>,
    pub priority: i32,
    pub is_important: bool,
    pub my_day_date: Option<String>,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub position: i64,
    pub couch_doc_id: Option<String>,
    pub schema_name: Option<String>,
    pub schema_version: Option<i64>,
    pub completed_at: Option<String>,
}

pub struct UpdateTaskRow {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub task_key: Option<String>,
    pub title: String,
    pub task_kind: String,
    pub status: String,
    pub workflow_flag_id: Option<String>,
    pub priority: i32,
    pub is_important: bool,
    pub my_day_date: Option<String>,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub start_date: Option<String>,
    pub due_date: Option<String>,
    pub position: i64,
    pub couch_doc_id: Option<String>,
    pub schema_name: Option<String>,
    pub schema_version: Option<i64>,
    pub completed_at: Option<String>,
    pub expected_revision: Option<i64>,
}

pub struct TaskQueryScope<'a> {
    pub workspace_id: Option<&'a str>,
    pub caller_app_id: &'a str,
    pub user_uuid_id: Option<&'a str>,
    pub agent_workspace_id: Option<&'a str>,
    pub assignee_actor_type: &'a str,
    pub assignee_actor_id: Option<&'a str>,
    pub view: SmartView,
    pub today: &'a str,
    pub project_id: Option<&'a str>,
    pub list_id: Option<&'a str>,
    pub parent_task_id: Option<&'a str>,
    pub task_kind: Option<&'a str>,
    pub status: Option<&'a str>,
    pub workflow_flag_id: Option<&'a str>,
    pub tag_id: Option<&'a str>,
    pub horizon: Option<&'a str>,
    pub horizon_key: Option<&'a str>,
    pub cursor: Option<(&'a str, &'a str)>,
    pub limit: usize,
}

pub async fn default_inbox_list_id(
    db: &Db,
    workspace_id: &str,
) -> Result<Option<String>, AppError> {
    let row = sqlx::query(
        "SELECT id FROM lists WHERE workspace_id = $1 \
         ORDER BY CASE WHEN name = 'Tasks' THEN 0 ELSE 1 END, position, created_at LIMIT 1",
    )
    .bind(workspace_id)
    .fetch_optional(&db.pool)
    .await?;
    row.map(|r| r.try_get("id").map_err(AppError::from))
        .transpose()
}

pub async fn get_task(db: &Db, task_id: &str) -> Result<Option<TaskSummary>, AppError> {
    let sql = format!("{} WHERE t.id = $1", task_select(db));
    let row = sqlx::query(&sql)
        .bind(task_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(task_from_row).transpose()
}

/// Verify `parent_task_id` belongs to `workspace_id` and creates no cycle with `task_id`.
pub async fn verify_no_subtask_cycle(
    db: &Db,
    workspace_id: &str,
    task_id: Option<&str>,
    parent_task_id: &str,
) -> Result<(), AppError> {
    if task_id == Some(parent_task_id) {
        return Err(AppError::Unprocessable {
            code: "subtask_cycle",
            text: "A task cannot be its own parent.".into(),
            details: Some(serde_json::json!({
                "task_id": task_id,
                "parent_task_id": parent_task_id,
            })),
        });
    }

    let mut current = Some(parent_task_id.to_owned());
    let mut depth = 0usize;
    while let Some(cur_id) = current {
        depth += 1;
        if depth > 256 {
            return Err(AppError::Unprocessable {
                code: "subtask_cycle",
                text: "Subtask hierarchy exceeds maximum depth.".into(),
                details: None,
            });
        }

        let sql = format!(
            "SELECT workspace_id, {} AS parent_task_id FROM tasks WHERE id = $1",
            db.opt_text("parent_task_id")
        );
        let row = sqlx::query(&sql)
            .bind(&cur_id)
            .fetch_optional(&db.pool)
            .await?;

        let Some(row) = row else {
            return Err(AppError::Validation {
                text: "Parent task was not found.".into(),
                details: Some(serde_json::json!({ "field": "parent_task_id" })),
            });
        };

        let row_ws: String = row.try_get("workspace_id")?;
        if depth == 1 && row_ws != workspace_id {
            return Err(AppError::Validation {
                text: "Parent task must belong to the same workspace.".into(),
                details: Some(serde_json::json!({ "field": "parent_task_id" })),
            });
        }

        let next_parent = opt_col(&row, "parent_task_id")?;
        if let Some(tid) = task_id
            && next_parent.as_deref() == Some(tid)
        {
            return Err(AppError::Unprocessable {
                code: "subtask_cycle",
                text: "Subtask parent update creates a cycle.".into(),
                details: Some(serde_json::json!({
                    "task_id": tid,
                    "parent_task_id": parent_task_id,
                })),
            });
        }
        current = next_parent;
    }

    Ok(())
}

pub async fn insert_task(db: &Db, row: &NewTaskRow) -> Result<TaskSummary, AppError> {
    let sql = format!(
        "INSERT INTO tasks (id, workspace_id, project_id, list_id, parent_task_id, task_key, title, \
         owner_app_id, created_via_app_id, actor_type, actor_id, on_behalf_of_user_uuid_id, \
         task_kind, status, workflow_flag_id, priority, is_important, my_day_date, horizon, horizon_key, \
         start_date, due_date, position, visibility, revision, couch_doc_id, schema_name, \
         schema_version, completed_at) \
         VALUES ($1, $2, {}, {}, {}, {}, $7, $8, $9, $10, $11, {}, $13, $14, {}, $16, $17, {}, {}, {}, {}, {}, $23, 'private', 1, {}, {}, {}, {})",
        db.opt_in(3),
        db.opt_in(4),
        db.opt_in(5),
        db.opt_in(6),
        db.opt_in(12),
        db.opt_in(15),
        db.opt_in(18),
        db.opt_in(19),
        db.opt_in(20),
        db.opt_in(21),
        db.opt_in(22),
        db.opt_in(24),
        db.opt_in(25),
        db.opt_num_in(26),
        db.opt_timestamptz_in(27),
    );
    sqlx::query(&sql)
        .bind(&row.id)
        .bind(&row.workspace_id)
        .bind(opt(&row.project_id))
        .bind(opt(&row.list_id))
        .bind(opt(&row.parent_task_id))
        .bind(opt(&row.task_key))
        .bind(&row.title)
        .bind(&row.owner_app_id)
        .bind(&row.created_via_app_id)
        .bind(row.actor.actor_type.as_str())
        .bind(&row.actor.actor_id)
        .bind(opt(&row.actor.on_behalf_of_user_uuid_id))
        .bind(&row.task_kind)
        .bind(&row.status)
        .bind(opt(&row.workflow_flag_id))
        .bind(row.priority)
        .bind(row.is_important)
        .bind(opt(&row.my_day_date))
        .bind(opt(&row.horizon))
        .bind(opt(&row.horizon_key))
        .bind(opt(&row.start_date))
        .bind(opt(&row.due_date))
        .bind(row.position)
        .bind(opt(&row.couch_doc_id))
        .bind(opt(&row.schema_name))
        .bind(opt_num(row.schema_version))
        .bind(opt(&row.completed_at))
        .execute(&db.pool)
        .await?;

    get_task(db, &row.id)
        .await?
        .ok_or_else(|| AppError::Internal("Created task could not be reloaded.".into()))
}

pub async fn update_task(db: &Db, patch: &UpdateTaskRow) -> Result<TaskSummary, AppError> {
    let mut sql = format!(
        "UPDATE tasks SET workspace_id = $1, project_id = {}, list_id = {}, parent_task_id = {}, task_key = {}, \
         title = $6, task_kind = $7, status = $8, workflow_flag_id = {}, \
         priority = $10, is_important = $11, my_day_date = {}, horizon = {}, horizon_key = {}, \
         start_date = {}, due_date = {}, position = $17, couch_doc_id = {}, schema_name = {}, \
         schema_version = {}, completed_at = {}, revision = revision + 1, updated_at = {} WHERE id = $22",
        db.opt_in(2),
        db.opt_in(3),
        db.opt_in(4),
        db.opt_in(5),
        db.opt_in(9),
        db.opt_in(12),
        db.opt_in(13),
        db.opt_in(14),
        db.opt_in(15),
        db.opt_in(16),
        db.opt_in(18),
        db.opt_in(19),
        db.opt_num_in(20),
        db.opt_timestamptz_in(21),
        db.now(),
    );
    if patch.expected_revision.is_some() {
        sql.push_str(" AND revision = $23");
    }

    let mut query = sqlx::query(&sql)
        .bind(&patch.workspace_id)
        .bind(opt(&patch.project_id))
        .bind(opt(&patch.list_id))
        .bind(opt(&patch.parent_task_id))
        .bind(opt(&patch.task_key))
        .bind(&patch.title)
        .bind(&patch.task_kind)
        .bind(&patch.status)
        .bind(opt(&patch.workflow_flag_id))
        .bind(patch.priority)
        .bind(patch.is_important)
        .bind(opt(&patch.my_day_date))
        .bind(opt(&patch.horizon))
        .bind(opt(&patch.horizon_key))
        .bind(opt(&patch.start_date))
        .bind(opt(&patch.due_date))
        .bind(patch.position)
        .bind(opt(&patch.couch_doc_id))
        .bind(opt(&patch.schema_name))
        .bind(opt_num(patch.schema_version))
        .bind(opt(&patch.completed_at))
        .bind(&patch.id);

    if let Some(expected_rev) = patch.expected_revision {
        query = query.bind(expected_rev);
    }

    let done = query.execute(&db.pool).await?;
    if done.rows_affected() == 0 {
        let current = get_task(db, &patch.id).await?;
        if let (Some(expected), Some(cur)) = (patch.expected_revision, current) {
            return Err(AppError::Conflict {
                code: "revision_conflict",
                text: "The task changed after you opened it. Reload it before saving.".into(),
                details: Some(serde_json::json!({
                    "submitted_revision": expected,
                    "current_revision": cur.revision,
                })),
            });
        }
        return Err(AppError::not_found("Task was not found."));
    }

    get_task(db, &patch.id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))
}

/// Cascade `workspace_id`, `project_id`, and `list_id` to all recursive descendant subtasks
/// of `root_task_id`. When `workspace_changed` is true, also relocate attachments and comments
/// for the root task and all descendants so moving a parent never strands subtasks or files.
pub async fn cascade_descendants_container(
    db: &Db,
    root_task_id: &str,
    workspace_id: &str,
    project_id: Option<&str>,
    list_id: Option<&str>,
    workspace_changed: bool,
) -> Result<u64, AppError> {
    let mut descendant_ids: Vec<String> = Vec::new();
    let mut frontier: Vec<String> = vec![root_task_id.to_owned()];
    let mut depth = 0usize;
    while !frontier.is_empty() && depth < 256 {
        depth += 1;
        let mut next_frontier = Vec::new();
        for pid in &frontier {
            let rows = sqlx::query("SELECT id FROM tasks WHERE parent_task_id = $1")
                .bind(pid)
                .fetch_all(&db.pool)
                .await?;
            for row in rows {
                let child_id: String = row.try_get("id")?;
                if child_id != root_task_id && !descendant_ids.contains(&child_id) {
                    descendant_ids.push(child_id.clone());
                    next_frontier.push(child_id);
                }
            }
        }
        frontier = next_frontier;
    }

    let proj_opt = project_id.map(str::to_owned);
    let list_opt = list_id.map(str::to_owned);
    let update_child_sql = format!(
        "UPDATE tasks SET workspace_id = $1, project_id = {}, list_id = {}, \
         updated_at = {} WHERE id = $4",
        db.opt_in(2),
        db.opt_in(3),
        db.now(),
    );
    let mut updated = 0u64;
    for cid in &descendant_ids {
        let done = sqlx::query(&update_child_sql)
            .bind(workspace_id)
            .bind(opt(&proj_opt))
            .bind(opt(&list_opt))
            .bind(cid)
            .execute(&db.pool)
            .await?;
        updated += done.rows_affected();
    }

    if workspace_changed {
        for tid in
            std::iter::once(root_task_id).chain(descendant_ids.iter().map(String::as_str))
        {
            sqlx::query("UPDATE attachments SET workspace_id = $1 WHERE task_id = $2")
                .bind(workspace_id)
                .bind(tid)
                .execute(&db.pool)
                .await?;
            sqlx::query("UPDATE comments SET workspace_id = $1 WHERE task_id = $2")
                .bind(workspace_id)
                .bind(tid)
                .execute(&db.pool)
                .await?;
        }
    }

    Ok(updated)
}

pub async fn update_schedule_state(
    db: &Db,
    task_id: &str,
    next_due_at: Option<String>,
    status: &str,
    completed_at: Option<String>,
) -> Result<TaskSummary, AppError> {
    let sql = format!(
        "UPDATE tasks SET next_due_at = {}, status = $2, completed_at = {}, \
         revision = revision + 1, updated_at = {} WHERE id = $4",
        db.opt_timestamptz_in(1),
        db.opt_timestamptz_in(3),
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(opt(&next_due_at))
        .bind(status)
        .bind(opt(&completed_at))
        .bind(task_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found("Task was not found."));
    }
    get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))
}

pub async fn delete_task(db: &Db, task_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM tasks WHERE id = $1")
        .bind(task_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Query thin card projections across an authorized workspace or unified caller scope.
pub async fn query_tasks(
    db: &Db,
    scope: &TaskQueryScope<'_>,
) -> Result<(Vec<TaskSummary>, bool), AppError> {
    let mut joins = String::from(" JOIN workspaces w ON w.id = t.workspace_id ");
    let mut conditions: Vec<String> = Vec::new();
    let mut binds: Vec<BindVal> = Vec::new();

    let push_str = |conds: &mut Vec<String>,
                    binds: &mut Vec<BindVal>,
                    val: &str,
                    sql_fn: &dyn Fn(usize) -> String| {
        binds.push(BindVal::Str(val.to_owned()));
        let idx = binds.len();
        conds.push(sql_fn(idx));
    };

    if let Some(ws_id) = scope.workspace_id {
        push_str(&mut conditions, &mut binds, ws_id, &|i| {
            format!("t.workspace_id = ${i}")
        });
    } else if let Some(agent_ws) = scope.agent_workspace_id {
        push_str(&mut conditions, &mut binds, agent_ws, &|i| {
            format!("t.workspace_id = ${i}")
        });
    } else if scope.caller_app_id != "tasks" {
        push_str(&mut conditions, &mut binds, scope.caller_app_id, &|i| {
            format!("w.owner_app_id = ${i} AND w.kind IN ('app', 'team')")
        });
    } else if let Some(user_uuid) = scope.user_uuid_id {
        binds.push(BindVal::Str(user_uuid.to_owned()));
        let idx = binds.len();
        let member_match = db.uuid_eq("wm.user_uuid_id", idx);
        let owner_match = db.uuid_eq("w.owner_user_uuid_id", idx);
        conditions.push(format!(
            "((w.kind = 'personal' AND {owner_match}) \
             OR (w.kind IN ('team', 'app') AND ({owner_match} OR EXISTS (\
               SELECT 1 FROM workspace_members wm WHERE wm.workspace_id = w.id AND {member_match}\
             ))))"
        ));
    } else {
        return Ok((Vec::new(), false));
    }

    match scope.view {
        SmartView::All => {}
        SmartView::MyDay => {
            push_str(&mut conditions, &mut binds, scope.today, &|i| {
                format!("t.my_day_date = ${i}")
            });
        }
        SmartView::Important => {
            conditions.push(
                "t.is_important = TRUE AND t.status NOT IN ('completed', 'cancelled')".to_owned(),
            );
        }
        SmartView::Planned => {
            conditions.push(
                "(t.due_date IS NOT NULL OR t.next_due_at IS NOT NULL) \
                 AND t.status NOT IN ('completed', 'cancelled')"
                    .to_owned(),
            );
        }
        SmartView::AssignedToMe => {
            if let Some(actor_id) = scope.assignee_actor_id {
                binds.push(BindVal::Str(scope.assignee_actor_type.to_owned()));
                let t_idx = binds.len();
                binds.push(BindVal::Str(actor_id.to_owned()));
                let a_idx = binds.len();
                let actor_match = if scope.assignee_actor_type == "human" {
                    db.uuid_eq("ta.actor_id", a_idx)
                } else {
                    format!("ta.actor_id = ${a_idx}")
                };
                joins.push_str(&format!(
                    " JOIN task_assignees ta ON ta.task_id = t.id \
                     AND ta.actor_type = ${t_idx} AND {actor_match} "
                ));
            } else {
                conditions.push("1 = 0".to_owned());
            }
        }
        SmartView::Inbox => {
            joins.push_str(" JOIN lists l ON l.id = t.list_id ");
            conditions.push("l.name = 'Tasks'".to_owned());
        }
        SmartView::Completed => {
            conditions.push("t.status = 'completed'".to_owned());
        }
    }

    if let Some(pr_id) = scope.project_id {
        push_str(&mut conditions, &mut binds, pr_id, &|i| {
            format!("t.project_id = ${i}")
        });
    }
    if let Some(lid) = scope.list_id {
        push_str(&mut conditions, &mut binds, lid, &|i| {
            format!("t.list_id = ${i}")
        });
    }
    if let Some(pid) = scope.parent_task_id {
        push_str(&mut conditions, &mut binds, pid, &|i| {
            format!("t.parent_task_id = ${i}")
        });
    }
    if let Some(tk) = scope.task_kind {
        push_str(&mut conditions, &mut binds, tk, &|i| {
            format!("t.task_kind = ${i}")
        });
    }
    if let Some(st) = scope.status {
        push_str(&mut conditions, &mut binds, st, &|i| {
            format!("t.status = ${i}")
        });
    }
    if let Some(wf) = scope.workflow_flag_id {
        push_str(&mut conditions, &mut binds, wf, &|i| {
            format!("t.workflow_flag_id = ${i}")
        });
    }
    if let Some(tag_id) = scope.tag_id {
        push_str(&mut conditions, &mut binds, tag_id, &|i| {
            format!(
                "EXISTS (SELECT 1 FROM task_tags tt WHERE tt.task_id = t.id AND tt.tag_id = ${i})"
            )
        });
    }
    if let Some(hz) = scope.horizon {
        push_str(&mut conditions, &mut binds, hz, &|i| {
            format!("t.horizon = ${i}")
        });
    }
    if let Some(hk) = scope.horizon_key {
        push_str(&mut conditions, &mut binds, hk, &|i| {
            format!("t.horizon_key = ${i}")
        });
    }
    if let Some((c_ts, c_id)) = scope.cursor {
        binds.push(BindVal::Str(c_ts.to_owned()));
        let ts_idx = binds.len();
        binds.push(BindVal::Str(c_id.to_owned()));
        let id_idx = binds.len();
        let ts_cmp = db.timestamptz_cmp(ts_idx);
        conditions.push(format!(
            "(t.created_at < {ts_cmp} OR (t.created_at = {ts_cmp} AND t.id < ${id_idx}))"
        ));
    }

    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conditions.join(" AND "))
    };

    binds.push(BindVal::I64((scope.limit + 1) as i64));
    let limit_idx = binds.len();

    let sql = format!(
        "{}{}{where_clause} ORDER BY t.created_at DESC, t.id DESC LIMIT ${limit_idx}",
        task_select(db),
        joins
    );

    let mut query = sqlx::query(&sql);
    for b in binds {
        query = match b {
            BindVal::Str(s) => query.bind(s),
            BindVal::I64(n) => query.bind(n),
        };
    }

    let rows = query.fetch_all(&db.pool).await?;
    let mut items: Vec<TaskSummary> = rows
        .iter()
        .map(task_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    let has_more = items.len() > scope.limit;
    if has_more {
        items.truncate(scope.limit);
    }
    Ok((items, has_more))
}

/// Suggest uncompleted due or important tasks not yet scheduled into My Day for `today`.
pub async fn my_day_suggestions(
    db: &Db,
    scope: &TaskQueryScope<'_>,
) -> Result<Vec<TaskSummary>, AppError> {
    let joins = String::from(" JOIN workspaces w ON w.id = t.workspace_id ");
    let mut conditions = vec!["t.status NOT IN ('completed', 'cancelled')".to_owned()];
    let mut binds: Vec<BindVal> = Vec::new();

    binds.push(BindVal::Str(scope.today.to_owned()));
    let today_idx = binds.len();
    conditions.push(format!(
        "(t.my_day_date IS NULL OR t.my_day_date <> ${today_idx})"
    ));
    conditions.push(format!(
        "((t.due_date IS NOT NULL AND t.due_date <= ${today_idx}) OR t.is_important = TRUE)"
    ));

    if let Some(ws_id) = scope.workspace_id {
        binds.push(BindVal::Str(ws_id.to_owned()));
        conditions.push(format!("t.workspace_id = ${}", binds.len()));
    } else if let Some(agent_ws) = scope.agent_workspace_id {
        binds.push(BindVal::Str(agent_ws.to_owned()));
        conditions.push(format!("t.workspace_id = ${}", binds.len()));
    } else if scope.caller_app_id != "tasks" {
        binds.push(BindVal::Str(scope.caller_app_id.to_owned()));
        conditions.push(format!(
            "w.owner_app_id = ${} AND w.kind IN ('app', 'team')",
            binds.len()
        ));
    } else if let Some(user_uuid) = scope.user_uuid_id {
        binds.push(BindVal::Str(user_uuid.to_owned()));
        let idx = binds.len();
        let member_match = db.uuid_eq("wm.user_uuid_id", idx);
        let owner_match = db.uuid_eq("w.owner_user_uuid_id", idx);
        conditions.push(format!(
            "((w.kind = 'personal' AND {owner_match}) \
             OR (w.kind IN ('team', 'app') AND ({owner_match} OR EXISTS (\
               SELECT 1 FROM workspace_members wm WHERE wm.workspace_id = w.id AND {member_match}\
             ))))"
        ));
    } else {
        return Ok(Vec::new());
    }

    let sql = format!(
        "{}{} WHERE {} ORDER BY t.is_important DESC, t.created_at DESC LIMIT 10",
        task_select(db),
        joins,
        conditions.join(" AND ")
    );
    let mut query = sqlx::query(&sql);
    for b in binds {
        query = match b {
            BindVal::Str(s) => query.bind(s),
            BindVal::I64(n) => query.bind(n),
        };
    }
    let rows = query.fetch_all(&db.pool).await?;
    rows.iter().map(task_from_row).collect()
}

/// Assign a human, agent, or app actor to a task (used for `assigned_to_me` smart view and tests).
pub async fn add_task_assignee(db: &Db, task_id: &str, actor: &Actor) -> Result<(), AppError> {
    let sql = format!(
        "INSERT INTO task_assignees (task_id, actor_type, actor_id, on_behalf_of_user_uuid_id) \
         VALUES ($1, $2, $3, {}) ON CONFLICT (task_id, actor_type, actor_id) DO NOTHING",
        db.opt_in(4)
    );
    sqlx::query(&sql)
        .bind(task_id)
        .bind(actor.actor_type.as_str())
        .bind(&actor.actor_id)
        .bind(opt(&actor.on_behalf_of_user_uuid_id))
        .execute(&db.pool)
        .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct TaskVisibilityMeta {
    pub task: TaskSummary,
    pub allow_public_task_sharing: bool,
    pub public_share_id: Option<String>,
    pub public_include_description: bool,
    pub public_include_subtasks: bool,
    pub workflow_flag_name: Option<String>,
}

fn task_visibility_select(db: &Db) -> String {
    format!(
        "SELECT t.id, t.workspace_id, {} AS project_id, {} AS list_id, {} AS parent_task_id, \
         {} AS task_key, t.title, t.owner_app_id, t.created_via_app_id, t.actor_type, t.actor_id, \
         {} AS on_behalf_of_user_uuid_id, t.task_kind, t.status, {} AS workflow_flag_id, \
         CAST(t.priority AS INTEGER) AS priority, {} AS is_important, \
         {} AS my_day_date, {} AS horizon, {} AS horizon_key, \
         {} AS start_date, {} AS due_date, {} AS next_due_at, \
         CAST(t.position AS BIGINT) AS position, t.visibility, \
         CAST(t.revision AS BIGINT) AS revision, {} AS couch_doc_id, \
         {} AS schema_name, {} AS schema_version, {} AS completed_at, \
         {} AS created_at, {} AS updated_at, \
         {} AS allow_public_task_sharing, {} AS public_share_id, \
         {} AS public_include_description, {} AS public_include_subtasks, \
         {} AS workflow_flag_name \
         FROM tasks t \
         JOIN workspaces w ON w.id = t.workspace_id \
         LEFT JOIN workflow_flags wf ON wf.id = t.workflow_flag_id",
        db.opt_text("t.project_id"),
        db.opt_text("t.list_id"),
        db.opt_text("t.parent_task_id"),
        db.opt_text("t.task_key"),
        db.opt_text("t.on_behalf_of_user_uuid_id"),
        db.opt_text("t.workflow_flag_id"),
        db.flag("t.is_important"),
        db.opt_text("t.my_day_date"),
        db.opt_text("t.horizon"),
        db.opt_text("t.horizon_key"),
        db.opt_text("t.start_date"),
        db.opt_text("t.due_date"),
        db.opt_text("t.next_due_at"),
        db.opt_text("t.couch_doc_id"),
        db.opt_text("t.schema_name"),
        db.opt_num_out("t.schema_version"),
        db.opt_text("t.completed_at"),
        db.text("t.created_at"),
        db.text("t.updated_at"),
        db.flag("w.allow_public_task_sharing"),
        db.opt_text("t.public_share_id"),
        db.flag("t.public_include_description"),
        db.flag("t.public_include_subtasks"),
        db.opt_text("wf.name"),
    )
}

fn task_visibility_meta_from_row(row: &AnyRow) -> Result<TaskVisibilityMeta, AppError> {
    Ok(TaskVisibilityMeta {
        task: task_from_row(row)?,
        allow_public_task_sharing: flag_col(row, "allow_public_task_sharing")?,
        public_share_id: opt_col(row, "public_share_id")?,
        public_include_description: flag_col(row, "public_include_description")?,
        public_include_subtasks: flag_col(row, "public_include_subtasks")?,
        workflow_flag_name: opt_col(row, "workflow_flag_name")?,
    })
}

pub async fn get_task_visibility_meta(
    db: &Db,
    task_id: &str,
) -> Result<Option<TaskVisibilityMeta>, AppError> {
    let sql = format!("{} WHERE t.id = $1", task_visibility_select(db));
    let row = sqlx::query(&sql)
        .bind(task_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(task_visibility_meta_from_row).transpose()
}

pub async fn get_public_task_meta(
    db: &Db,
    public_share_id: &str,
) -> Result<Option<TaskVisibilityMeta>, AppError> {
    let sql = format!(
        "{} WHERE t.public_share_id = $1 AND t.visibility = 'public' AND w.allow_public_task_sharing = TRUE",
        task_visibility_select(db)
    );
    let row = sqlx::query(&sql)
        .bind(public_share_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(task_visibility_meta_from_row).transpose()
}

pub async fn set_task_visibility(
    db: &Db,
    task_id: &str,
    visibility: &str,
    public_share_id: Option<&str>,
    include_description: bool,
    include_subtasks: bool,
) -> Result<(), AppError> {
    let sql = format!(
        "UPDATE tasks SET visibility = $1, public_share_id = {}, \
         public_include_description = $3, public_include_subtasks = $4, \
         revision = revision + 1, updated_at = {} WHERE id = $5",
        db.opt_in(2),
        db.now(),
    );
    let done = sqlx::query(&sql)
        .bind(visibility)
        .bind(public_share_id.unwrap_or(""))
        .bind(include_description)
        .bind(include_subtasks)
        .bind(task_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found("Task was not found."));
    }
    Ok(())
}

pub async fn list_task_tag_names(db: &Db, task_id: &str) -> Result<Vec<String>, AppError> {
    let rows = sqlx::query(
        "SELECT tg.name FROM task_tags tt JOIN tags tg ON tg.id = tt.tag_id \
         WHERE tt.task_id = $1 ORDER BY tg.name",
    )
    .bind(task_id)
    .fetch_all(&db.pool)
    .await?;
    rows.iter()
        .map(|r| r.try_get("name").map_err(AppError::from))
        .collect()
}

pub async fn list_public_subtasks(
    db: &Db,
    root_task_id: &str,
) -> Result<Vec<PublicSubtaskView>, AppError> {
    let mut out = Vec::new();
    let mut queue = VecDeque::from([root_task_id.to_owned()]);
    let mut visited = BTreeSet::from([root_task_id.to_owned()]);

    while let Some(parent_id) = queue.pop_front() {
        let rows = sqlx::query(
            "SELECT id, title, status FROM tasks WHERE parent_task_id = $1 \
             ORDER BY position ASC, created_at ASC, id ASC",
        )
        .bind(&parent_id)
        .fetch_all(&db.pool)
        .await?;

        for r in rows {
            let id: String = r.try_get("id")?;
            if !visited.insert(id.clone()) {
                continue;
            }
            let title: String = r.try_get("title")?;
            let status: String = r.try_get("status")?;
            out.push(PublicSubtaskView {
                title,
                is_completed: status == "completed",
                status,
            });
            if out.len() >= 500 {
                return Ok(out);
            }
            queue.push_back(id);
        }
    }

    Ok(out)
}

/// Collect `root_task_id` and all of its descendant task IDs (used for cycle exclusion in search).
pub async fn collect_subtree_ids(db: &Db, root_task_id: &str) -> Result<BTreeSet<String>, AppError> {
    let mut visited = BTreeSet::from([root_task_id.to_owned()]);
    let mut queue = VecDeque::from([root_task_id.to_owned()]);
    while let Some(parent_id) = queue.pop_front() {
        let rows = sqlx::query("SELECT id FROM tasks WHERE parent_task_id = $1")
            .bind(&parent_id)
            .fetch_all(&db.pool)
            .await?;
        for r in rows {
            let id: String = r.try_get("id")?;
            if visited.insert(id.clone()) && visited.len() < 1000 {
                queue.push_back(id);
            }
        }
    }
    Ok(visited)
}

/// Paginated task search across authorized workspaces for On-Demand Parent Task Picker.
#[allow(clippy::too_many_arguments)]
pub async fn search_tasks_in_workspaces(
    db: &Db,
    workspace_ids: &[String],
    q: Option<&str>,
    project_id: Option<&str>,
    list_id: Option<&str>,
    status: Option<&str>,
    open_only: bool,
    exclude_ids: &BTreeSet<String>,
    offset: usize,
    limit: usize,
) -> Result<(Vec<(TaskSummary, i64)>, bool), AppError> {
    if workspace_ids.is_empty() {
        return Ok((Vec::new(), false));
    }
    let mut conds: Vec<String> = Vec::new();
    let mut binds: Vec<BindVal> = Vec::new();

    let ws_placeholders: Vec<String> = workspace_ids
        .iter()
        .map(|ws_id| {
            binds.push(BindVal::Str(ws_id.clone()));
            format!("${}", binds.len())
        })
        .collect();
    conds.push(format!("t.workspace_id IN ({})", ws_placeholders.join(", ")));

    if let Some(needle) = q.map(str::trim).filter(|s| !s.is_empty()) {
        let pattern = format!("%{}%", needle.to_lowercase());
        binds.push(BindVal::Str(pattern.clone()));
        let idx1 = binds.len();
        binds.push(BindVal::Str(pattern));
        let idx2 = binds.len();
        conds.push(format!(
            "(LOWER(t.title) LIKE ${idx1} OR LOWER(COALESCE(t.task_key, '')) LIKE ${idx2})"
        ));
    }
    if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
        binds.push(BindVal::Str(pid.to_owned()));
        conds.push(format!("t.project_id = ${}", binds.len()));
    }
    if let Some(lid) = list_id.map(str::trim).filter(|s| !s.is_empty()) {
        binds.push(BindVal::Str(lid.to_owned()));
        conds.push(format!("t.list_id = ${}", binds.len()));
    }
    if let Some(st) = status.map(str::trim).filter(|s| !s.is_empty()) {
        binds.push(BindVal::Str(st.to_owned()));
        conds.push(format!("t.status = ${}", binds.len()));
    } else if open_only {
        conds.push("t.status NOT IN ('completed', 'cancelled')".to_owned());
    }
    if !exclude_ids.is_empty() {
        let ex_placeholders: Vec<String> = exclude_ids
            .iter()
            .take(500)
            .map(|id| {
                binds.push(BindVal::Str(id.clone()));
                format!("${}", binds.len())
            })
            .collect();
        conds.push(format!("t.id NOT IN ({})", ex_placeholders.join(", ")));
    }

    let fetch_limit = (limit.clamp(1, 50) + 1) as i64;
    binds.push(BindVal::I64(fetch_limit));
    let lim_idx = binds.len();
    binds.push(BindVal::I64(offset as i64));
    let off_idx = binds.len();

    let sql = format!(
        "SELECT sub.*, CAST((SELECT COUNT(*) FROM tasks c WHERE c.parent_task_id = sub.id) AS BIGINT) AS subtask_count \
         FROM ({} WHERE {} ORDER BY t.updated_at DESC, t.id ASC LIMIT ${lim_idx} OFFSET ${off_idx}) sub",
        task_select(db),
        conds.join(" AND "),
    );
    let mut query = sqlx::query(&sql);
    for b in binds {
        query = match b {
            BindVal::Str(s) => query.bind(s),
            BindVal::I64(n) => query.bind(n),
        };
    }
    let rows = query.fetch_all(&db.pool).await?;
    let has_more = rows.len() > limit.clamp(1, 50);
    let mut out = Vec::with_capacity(rows.len().min(limit.clamp(1, 50)));
    for row in rows.into_iter().take(limit.clamp(1, 50)) {
        let task = task_from_row(&row)?;
        let subtask_count: i64 = row.try_get("subtask_count").unwrap_or(0);
        out.push((task, subtask_count));
    }
    Ok((out, has_more))
}

enum BindVal {
    Str(String),
    I64(i64),
}
