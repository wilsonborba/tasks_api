//! PostgreSQL and SQLite repository for workspaces, RBAC members, and shareable invites.

use sqlx::{Row, any::AnyRow};
use uuid::Uuid;

use crate::{
    core::{error::AppError, utils::normalize_uuid_canonical},
    dal::local::db::{Db, flag_col, opt, opt_col, opt_num, opt_num_col},
    domain::models::{
        auth::{TASKS_APP_ID, WorkspaceMemberRole},
        workspaces::{
            AcceptedInvite, DEFAULT_INBOX_LIST_NAME, Workspace, WorkspaceInvite, WorkspaceMember,
            member_role_str, parse_member_role,
        },
    },
};

fn workspace_select(db: &Db) -> String {
    format!(
        "SELECT id, slug, name, kind, owner_app_id, {} AS owner_user_uuid_id, \
         {} AS allow_tasks_app_writes, {} AS allow_public_task_sharing, visibility, \
         {} AS created_at, {} AS updated_at FROM workspaces",
        db.opt_text("owner_user_uuid_id"),
        db.flag("allow_tasks_app_writes"),
        db.flag("allow_public_task_sharing"),
        db.text("created_at"),
        db.text("updated_at"),
    )
}

fn workspace_from_row(row: &AnyRow) -> Result<Workspace, AppError> {
    Ok(Workspace {
        id: row.try_get("id")?,
        slug: row.try_get("slug")?,
        name: row.try_get("name")?,
        kind: row.try_get("kind")?,
        owner_app_id: row.try_get("owner_app_id")?,
        owner_user_uuid_id: opt_col(row, "owner_user_uuid_id")?,
        allow_tasks_app_writes: flag_col(row, "allow_tasks_app_writes")?,
        allow_public_task_sharing: flag_col(row, "allow_public_task_sharing")?,
        visibility: row.try_get("visibility")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn member_select(db: &Db) -> String {
    format!(
        "SELECT workspace_id, user_uuid_id, member_role, {} AS created_at FROM workspace_members",
        db.text("created_at")
    )
}

fn member_from_row(row: &AnyRow) -> Result<WorkspaceMember, AppError> {
    let role_raw: String = row.try_get("member_role")?;
    let member_role = parse_member_role(&role_raw)
        .ok_or_else(|| AppError::Internal(format!("Unknown member_role in DB: {role_raw}")))?;
    Ok(WorkspaceMember {
        workspace_id: row.try_get("workspace_id")?,
        user_uuid_id: row.try_get("user_uuid_id")?,
        member_role,
        created_at: row.try_get("created_at")?,
    })
}

fn invite_select(db: &Db) -> String {
    format!(
        "SELECT id, workspace_id, target_member_role, created_by_user_uuid_id, \
         {} AS max_uses, CAST(use_count AS BIGINT) AS use_count, \
         {} AS expires_at, {} AS revoked_at, {} AS created_at FROM workspace_invites",
        db.opt_num_out("max_uses"),
        db.opt_text("expires_at"),
        db.opt_text("revoked_at"),
        db.text("created_at"),
    )
}

fn invite_from_row(row: &AnyRow) -> Result<WorkspaceInvite, AppError> {
    let role_raw: String = row.try_get("target_member_role")?;
    let target_member_role = parse_member_role(&role_raw)
        .ok_or_else(|| AppError::Internal(format!("Unknown invite role in DB: {role_raw}")))?;
    Ok(WorkspaceInvite {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        target_member_role,
        created_by_user_uuid_id: row.try_get("created_by_user_uuid_id")?,
        max_uses: opt_num_col(row, "max_uses")?,
        use_count: row.try_get("use_count")?,
        expires_at: opt_col(row, "expires_at")?,
        revoked_at: opt_col(row, "revoked_at")?,
        created_at: row.try_get("created_at")?,
    })
}

async fn ensure_default_inbox_list_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Any>,
    workspace_id: &str,
) -> Result<(), AppError> {
    let existing =
        sqlx::query("SELECT id FROM lists WHERE workspace_id = $1 AND name = $2 LIMIT 1")
            .bind(workspace_id)
            .bind(DEFAULT_INBOX_LIST_NAME)
            .fetch_optional(&mut **tx)
            .await?;
    if existing.is_none() {
        let list_id = Uuid::new_v4().hyphenated().to_string();
        sqlx::query(
            "INSERT INTO lists (id, workspace_id, name, visibility, position) \
             VALUES ($1, $2, $3, 'private', 0)",
        )
        .bind(&list_id)
        .bind(workspace_id)
        .bind(DEFAULT_INBOX_LIST_NAME)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Idempotently create or fetch a user's personal workspace and default `Tasks` inbox list.
pub async fn ensure_personal_workspace(db: &Db, user_uuid_id: &str) -> Result<Workspace, AppError> {
    let canonical_uuid = normalize_uuid_canonical(user_uuid_id);
    let slug = format!("personal-{canonical_uuid}");
    let new_id = Uuid::new_v4().hyphenated().to_string();

    let mut tx = db.pool.begin().await?;
    let existing_sql = format!(
        "{} WHERE kind = 'personal' AND {} LIMIT 1",
        workspace_select(db),
        db.uuid_eq("owner_user_uuid_id", 1),
    );
    if let Some(existing_row) = sqlx::query(&existing_sql)
        .bind(&canonical_uuid)
        .fetch_optional(&mut *tx)
        .await?
    {
        let ws = workspace_from_row(&existing_row)?;
        ensure_default_inbox_list_tx(&mut tx, &ws.id).await?;
        tx.commit().await?;
        return Ok(ws);
    }

    sqlx::query(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id, allow_tasks_app_writes, allow_public_task_sharing, visibility) \
         VALUES ($1, $2, 'Personal', 'personal', 'tasks', $3, TRUE, TRUE, 'private') \
         ON CONFLICT (slug) DO NOTHING",
    )
    .bind(&new_id)
    .bind(&slug)
    .bind(&canonical_uuid)
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query(&format!("{} WHERE slug = $1", workspace_select(db)))
        .bind(&slug)
        .fetch_one(&mut *tx)
        .await?;
    let ws = workspace_from_row(&row)?;
    ensure_default_inbox_list_tx(&mut tx, &ws.id).await?;
    tx.commit().await?;
    Ok(ws)
}

/// Idempotently provision or fetch an app workspace and its default `Tasks` inbox list.
pub async fn ensure_app_workspace(
    db: &Db,
    owner_app_id: &str,
    name: &str,
    allow_tasks_app_writes: bool,
    allow_public_task_sharing: bool,
) -> Result<(Workspace, bool), AppError> {
    let slug = format!("app-{owner_app_id}");
    let new_id = Uuid::new_v4().hyphenated().to_string();

    let mut tx = db.pool.begin().await?;
    let inserted = sqlx::query(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id, allow_tasks_app_writes, allow_public_task_sharing, visibility) \
         VALUES ($1, $2, $3, 'app', $4, NULL, $5, $6, 'private') \
         ON CONFLICT (slug) DO NOTHING",
    )
    .bind(&new_id)
    .bind(&slug)
    .bind(name)
    .bind(owner_app_id)
    .bind(allow_tasks_app_writes)
    .bind(allow_public_task_sharing)
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query(&format!("{} WHERE slug = $1", workspace_select(db)))
        .bind(&slug)
        .fetch_one(&mut *tx)
        .await?;
    let ws = workspace_from_row(&row)?;
    ensure_default_inbox_list_tx(&mut tx, &ws.id).await?;
    tx.commit().await?;
    Ok((ws, inserted.rows_affected() > 0))
}

/// Create a team workspace, assign creator as `owner` when `owner_user_uuid_id` is present,
/// and create the default `Tasks` inbox list.
pub async fn create_team_workspace(
    db: &Db,
    name: &str,
    owner_app_id: &str,
    owner_user_uuid_id: Option<&str>,
    allow_tasks_app_writes: bool,
    allow_public_task_sharing: bool,
) -> Result<Workspace, AppError> {
    let id = Uuid::new_v4().hyphenated().to_string();
    let slug = format!("team-{id}");
    let owner_opt = owner_user_uuid_id.map(normalize_uuid_canonical);

    let mut tx = db.pool.begin().await?;
    let insert_sql = format!(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id, allow_tasks_app_writes, allow_public_task_sharing, visibility) \
         VALUES ($1, $2, $3, 'team', $4, {}, $5, $6, 'private')",
        db.opt_in(7)
    );
    sqlx::query(&insert_sql)
        .bind(&id)
        .bind(&slug)
        .bind(name)
        .bind(owner_app_id)
        .bind(allow_tasks_app_writes)
        .bind(allow_public_task_sharing)
        .bind(opt(&owner_opt))
        .execute(&mut *tx)
        .await?;

    if let Some(user_uuid) = owner_opt.as_deref() {
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_uuid_id, member_role) \
             VALUES ($1, $2, 'owner')",
        )
        .bind(&id)
        .bind(user_uuid)
        .execute(&mut *tx)
        .await?;
    }

    ensure_default_inbox_list_tx(&mut tx, &id).await?;
    let row = sqlx::query(&format!("{} WHERE id = $1", workspace_select(db)))
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    let ws = workspace_from_row(&row)?;
    tx.commit().await?;
    Ok(ws)
}

/// Idempotently provision or fetch a per-user integration team workspace owned by an external app
/// (such as `annotations`), preventing duplicate workspaces when callers pass hyphenless or
/// hyphenated UUIDs or restart their local process caches.
pub async fn ensure_app_owner_team_workspace(
    db: &Db,
    name: &str,
    owner_app_id: &str,
    owner_user_uuid_id: &str,
    allow_tasks_app_writes: bool,
    allow_public_task_sharing: bool,
) -> Result<(Workspace, bool), AppError> {
    let canonical_uuid = normalize_uuid_canonical(owner_user_uuid_id);
    let compact_uuid: String = canonical_uuid.chars().filter(|c| *c != '-').collect();
    let new_id = Uuid::new_v4().hyphenated().to_string();
    let slug = if name.eq_ignore_ascii_case(owner_app_id) {
        format!("{owner_app_id}-{compact_uuid}")
    } else {
        format!("team-{new_id}")
    };

    let mut tx = db.pool.begin().await?;
    let existing_sql = format!(
        "{} WHERE owner_app_id = $1 AND kind = 'team' AND LOWER(name) = LOWER($2) AND {} \
         ORDER BY created_at ASC, id ASC LIMIT 1",
        workspace_select(db),
        db.uuid_eq("owner_user_uuid_id", 3),
    );
    if let Some(existing_row) = sqlx::query(&existing_sql)
        .bind(owner_app_id)
        .bind(name)
        .bind(&canonical_uuid)
        .fetch_optional(&mut *tx)
        .await?
    {
        let ws = workspace_from_row(&existing_row)?;
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_uuid_id, member_role) \
             VALUES ($1, $2, 'owner') ON CONFLICT (workspace_id, user_uuid_id) DO NOTHING",
        )
        .bind(&ws.id)
        .bind(&canonical_uuid)
        .execute(&mut *tx)
        .await?;
        ensure_default_inbox_list_tx(&mut tx, &ws.id).await?;
        tx.commit().await?;
        return Ok((ws, false));
    }

    let inserted = sqlx::query(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id, allow_tasks_app_writes, allow_public_task_sharing, visibility) \
         VALUES ($1, $2, $3, 'team', $4, $5, $6, $7, 'private') \
         ON CONFLICT (slug) DO NOTHING",
    )
    .bind(&new_id)
    .bind(&slug)
    .bind(name)
    .bind(owner_app_id)
    .bind(&canonical_uuid)
    .bind(allow_tasks_app_writes)
    .bind(allow_public_task_sharing)
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query(&format!("{} WHERE slug = $1", workspace_select(db)))
        .bind(&slug)
        .fetch_one(&mut *tx)
        .await?;
    let ws = workspace_from_row(&row)?;
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_uuid_id, member_role) \
         VALUES ($1, $2, 'owner') ON CONFLICT (workspace_id, user_uuid_id) DO NOTHING",
    )
    .bind(&ws.id)
    .bind(&canonical_uuid)
    .execute(&mut *tx)
    .await?;
    ensure_default_inbox_list_tx(&mut tx, &ws.id).await?;
    tx.commit().await?;
    Ok((ws, inserted.rows_affected() > 0))
}

pub async fn get_workspace(db: &Db, workspace_id: &str) -> Result<Option<Workspace>, AppError> {
    let sql = format!("{} WHERE id = $1", workspace_select(db));
    let row = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_optional(&db.pool)
        .await?;
    row.as_ref().map(workspace_from_row).transpose()
}

/// List all workspaces visible to `user_uuid_id` in unified `tasks` mode.
pub async fn list_for_user(db: &Db, user_uuid_id: &str) -> Result<Vec<Workspace>, AppError> {
    let member_match = db.uuid_eq("m.user_uuid_id", 1);
    let owner_match = db.uuid_eq("w.owner_user_uuid_id", 1);
    let sql = format!(
        "SELECT w.id, w.slug, w.name, w.kind, w.owner_app_id, {} AS owner_user_uuid_id, \
         {} AS allow_tasks_app_writes, {} AS allow_public_task_sharing, w.visibility, \
         {} AS created_at, {} AS updated_at \
         FROM workspaces w \
         WHERE (w.kind = 'personal' AND {owner_match}) \
            OR (w.kind IN ('team', 'app') AND ({owner_match} OR EXISTS (\
              SELECT 1 FROM workspace_members m WHERE m.workspace_id = w.id AND {member_match}\
            ))) \
         ORDER BY w.created_at, w.id",
        db.opt_text("w.owner_user_uuid_id"),
        db.flag("w.allow_tasks_app_writes"),
        db.flag("w.allow_public_task_sharing"),
        db.text("w.created_at"),
        db.text("w.updated_at"),
    );
    let rows = sqlx::query(&sql)
        .bind(user_uuid_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(workspace_from_row).collect()
}

/// List all app and app-team workspaces owned by `owner_app_id`.
pub async fn list_for_app(db: &Db, owner_app_id: &str) -> Result<Vec<Workspace>, AppError> {
    let sql = format!(
        "{} WHERE owner_app_id = $1 AND kind IN ('app', 'team') ORDER BY created_at, id",
        workspace_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(owner_app_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(workspace_from_row).collect()
}

pub async fn update_workspace(
    db: &Db,
    workspace_id: &str,
    name: &str,
    allow_tasks_app_writes: bool,
    allow_public_task_sharing: bool,
    visibility: &str,
) -> Result<Option<Workspace>, AppError> {
    let sql = format!(
        "UPDATE workspaces SET name = $1, allow_tasks_app_writes = $2, \
         allow_public_task_sharing = $3, visibility = $4, updated_at = {} WHERE id = $5",
        db.now()
    );
    let done = sqlx::query(&sql)
        .bind(name)
        .bind(allow_tasks_app_writes)
        .bind(allow_public_task_sharing)
        .bind(visibility)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    get_workspace(db, workspace_id).await
}

pub async fn delete_workspace(db: &Db, workspace_id: &str) -> Result<bool, AppError> {
    let done = sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn get_member_role(
    db: &Db,
    workspace_id: &str,
    user_uuid_id: &str,
) -> Result<Option<WorkspaceMemberRole>, AppError> {
    let sql = format!(
        "SELECT member_role FROM workspace_members WHERE workspace_id = $1 AND {}",
        db.uuid_eq("user_uuid_id", 2),
    );
    let row = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(user_uuid_id)
        .fetch_optional(&db.pool)
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let raw: String = row.try_get("member_role")?;
    Ok(parse_member_role(&raw))
}

pub async fn list_members(db: &Db, workspace_id: &str) -> Result<Vec<WorkspaceMember>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 ORDER BY created_at, user_uuid_id",
        member_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(member_from_row).collect()
}

pub async fn count_owners(db: &Db, workspace_id: &str) -> Result<i64, AppError> {
    let row = sqlx::query(
        "SELECT CAST(COUNT(*) AS BIGINT) AS c FROM workspace_members \
         WHERE workspace_id = $1 AND member_role = 'owner'",
    )
    .bind(workspace_id)
    .fetch_one(&db.pool)
    .await?;
    Ok(row.try_get("c")?)
}

pub async fn add_member(
    db: &Db,
    workspace_id: &str,
    user_uuid_id: &str,
    member_role: WorkspaceMemberRole,
) -> Result<WorkspaceMember, AppError> {
    let canonical_uuid = normalize_uuid_canonical(user_uuid_id);
    let existing = get_member_role(db, workspace_id, &canonical_uuid).await?;
    if existing.is_some() {
        return Err(AppError::Conflict {
            code: "member_already_exists",
            text: "User is already a member of this workspace.".into(),
            details: None,
        });
    }
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_uuid_id, member_role) VALUES ($1, $2, $3)",
    )
    .bind(workspace_id)
    .bind(&canonical_uuid)
    .bind(member_role_str(member_role))
    .execute(&db.pool)
    .await?;

    let sql = format!(
        "{} WHERE workspace_id = $1 AND {}",
        member_select(db),
        db.uuid_eq("user_uuid_id", 2),
    );
    let row = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(&canonical_uuid)
        .fetch_one(&db.pool)
        .await?;
    member_from_row(&row)
}

pub async fn update_member_role(
    db: &Db,
    workspace_id: &str,
    user_uuid_id: &str,
    member_role: WorkspaceMemberRole,
) -> Result<Option<WorkspaceMember>, AppError> {
    let update_sql = format!(
        "UPDATE workspace_members SET member_role = $1 WHERE workspace_id = $2 AND {}",
        db.uuid_eq("user_uuid_id", 3),
    );
    let done = sqlx::query(&update_sql)
        .bind(member_role_str(member_role))
        .bind(workspace_id)
        .bind(user_uuid_id)
        .execute(&db.pool)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(None);
    }
    let sql = format!(
        "{} WHERE workspace_id = $1 AND {}",
        member_select(db),
        db.uuid_eq("user_uuid_id", 2),
    );
    let row = sqlx::query(&sql)
        .bind(workspace_id)
        .bind(user_uuid_id)
        .fetch_one(&db.pool)
        .await?;
    Ok(Some(member_from_row(&row)?))
}

pub async fn remove_member(
    db: &Db,
    workspace_id: &str,
    user_uuid_id: &str,
) -> Result<bool, AppError> {
    let delete_sql = format!(
        "DELETE FROM workspace_members WHERE workspace_id = $1 AND {}",
        db.uuid_eq("user_uuid_id", 2),
    );
    let done = sqlx::query(&delete_sql)
        .bind(workspace_id)
        .bind(user_uuid_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

pub async fn create_invite(
    db: &Db,
    workspace_id: &str,
    token_hash: &str,
    target_member_role: WorkspaceMemberRole,
    created_by_user_uuid_id: &str,
    max_uses: Option<i64>,
    expires_at: Option<String>,
) -> Result<WorkspaceInvite, AppError> {
    let id = Uuid::new_v4().hyphenated().to_string();
    let sql = format!(
        "INSERT INTO workspace_invites (id, workspace_id, token_hash, target_member_role, created_by_user_uuid_id, max_uses, expires_at) \
         VALUES ($1, $2, $3, $4, $5, {}, {})",
        db.opt_num_in(6),
        db.opt_timestamptz_in(7),
    );
    sqlx::query(&sql)
        .bind(&id)
        .bind(workspace_id)
        .bind(token_hash)
        .bind(member_role_str(target_member_role))
        .bind(created_by_user_uuid_id)
        .bind(opt_num(max_uses))
        .bind(opt(&expires_at))
        .execute(&db.pool)
        .await?;

    let fetch = format!("{} WHERE id = $1", invite_select(db));
    let row = sqlx::query(&fetch).bind(&id).fetch_one(&db.pool).await?;
    invite_from_row(&row)
}

pub async fn list_invites(db: &Db, workspace_id: &str) -> Result<Vec<WorkspaceInvite>, AppError> {
    let sql = format!(
        "{} WHERE workspace_id = $1 ORDER BY created_at DESC, id",
        invite_select(db)
    );
    let rows = sqlx::query(&sql)
        .bind(workspace_id)
        .fetch_all(&db.pool)
        .await?;
    rows.iter().map(invite_from_row).collect()
}

pub async fn revoke_invite(db: &Db, workspace_id: &str, invite_id: &str) -> Result<bool, AppError> {
    let sql = format!(
        "UPDATE workspace_invites SET revoked_at = COALESCE(revoked_at, {}) \
         WHERE id = $1 AND workspace_id = $2",
        db.now()
    );
    let done = sqlx::query(&sql)
        .bind(invite_id)
        .bind(workspace_id)
        .execute(&db.pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Validate and redeem an invite token inside a transaction.
pub async fn accept_invite(
    db: &Db,
    token_hash: &str,
    user_uuid_id: &str,
    caller_app_id: &str,
) -> Result<AcceptedInvite, AppError> {
    let sql = format!("{} WHERE token_hash = $1", invite_select(db));
    let row = sqlx::query(&sql)
        .bind(token_hash)
        .fetch_optional(&db.pool)
        .await?;
    let Some(row) = row else {
        return Err(AppError::not_found("Invite token was not found."));
    };
    let invite = invite_from_row(&row)?;

    let target_ws = get_workspace(db, &invite.workspace_id)
        .await?
        .ok_or_else(|| AppError::not_found("Invite workspace was not found."))?;
    if caller_app_id != TASKS_APP_ID
        && (target_ws.kind == "personal" || target_ws.owner_app_id != caller_app_id)
    {
        return Err(AppError::Forbidden(
            "Calling app cannot accept an invite for another app workspace.".into(),
        ));
    }

    if invite.revoked_at.is_some() {
        return Err(AppError::Conflict {
            code: "invite_revoked",
            text: "This invite link has been revoked.".into(),
            details: None,
        });
    }
    if let Some(expires_at) = &invite.expires_at
        && let Ok(parsed) = parse_db_timestamp(expires_at)
        && parsed <= chrono::Utc::now()
    {
        return Err(AppError::Conflict {
            code: "invite_expired",
            text: "This invite link has expired.".into(),
            details: None,
        });
    }
    if let Some(max_uses) = invite.max_uses
        && invite.use_count >= max_uses
    {
        return Err(AppError::Conflict {
            code: "invite_exhausted",
            text: "This invite link has reached its maximum uses.".into(),
            details: None,
        });
    }

    let mut tx = db.pool.begin().await?;
    let claimed = sqlx::query(
        "UPDATE workspace_invites SET use_count = use_count + 1 \
         WHERE id = $1 AND revoked_at IS NULL AND (max_uses IS NULL OR use_count < max_uses)",
    )
    .bind(&invite.id)
    .execute(&mut *tx)
    .await?;
    if claimed.rows_affected() == 0 {
        return Err(AppError::Conflict {
            code: "invite_exhausted",
            text: "This invite link is no longer valid.".into(),
            details: None,
        });
    }

    let canonical_uuid = normalize_uuid_canonical(user_uuid_id);
    let existing_member = sqlx::query(&format!(
        "{} WHERE workspace_id = $1 AND {}",
        member_select(db),
        db.uuid_eq("user_uuid_id", 2),
    ))
    .bind(&invite.workspace_id)
    .bind(&canonical_uuid)
    .fetch_optional(&mut *tx)
    .await?;

    if existing_member.is_none() {
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_uuid_id, member_role) \
             VALUES ($1, $2, $3) ON CONFLICT (workspace_id, user_uuid_id) DO NOTHING",
        )
        .bind(&invite.workspace_id)
        .bind(&canonical_uuid)
        .bind(member_role_str(invite.target_member_role))
        .execute(&mut *tx)
        .await?;
    }

    let ws_row = sqlx::query(&format!("{} WHERE id = $1", workspace_select(db)))
        .bind(&invite.workspace_id)
        .fetch_one(&mut *tx)
        .await?;
    let workspace = workspace_from_row(&ws_row)?;

    let m_row = sqlx::query(&format!(
        "{} WHERE workspace_id = $1 AND {}",
        member_select(db),
        db.uuid_eq("user_uuid_id", 2),
    ))
    .bind(&invite.workspace_id)
    .bind(&canonical_uuid)
    .fetch_one(&mut *tx)
    .await?;
    let member = member_from_row(&m_row)?;

    tx.commit().await?;
    Ok(AcceptedInvite { workspace, member })
}

fn parse_db_timestamp(raw: &str) -> Result<chrono::DateTime<chrono::Utc>, ()> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Ok(dt.with_timezone(&chrono::Utc));
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") {
        return Ok(naive.and_utc());
    }
    Err(())
}
