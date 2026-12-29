//! Workspace lifecycle, RBAC membership, shareable invite links, and list organization services.

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    core::{error::AppError, utils::uuids_match},
    dal::local::{db::Db, lists as lists_dal, structured as structured_dal, workspaces as ws_dal},
    domain::{
        models::{
            auth::{ActorType, RequestContext, TASKS_APP_ID, WorkspaceMemberRole},
            workspaces::{
                AcceptedInvite, CreatedWorkspaceInvite, ListGroup, TaskList, Workspace,
                WorkspaceInvite, WorkspaceMember, parse_member_role,
            },
        },
        services::policy::{AccessAction, WorkspaceKind, authorize_workspace_access},
    },
};

pub struct CreateWorkspaceInput {
    pub name: String,
    pub kind: Option<String>,
    pub owner_app_id: Option<String>,
    pub allow_tasks_app_writes: Option<bool>,
    pub allow_public_task_sharing: Option<bool>,
}

pub struct UpdateWorkspaceInput {
    pub name: Option<String>,
    pub allow_tasks_app_writes: Option<bool>,
    pub allow_public_task_sharing: Option<bool>,
    pub visibility: Option<String>,
}

pub struct CreateInviteInput {
    pub target_member_role: String,
    pub expires_at: Option<String>,
    pub max_uses: Option<i64>,
}

fn sha256_hex(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn validate_non_empty(field: &str, value: &str) -> Result<String, AppError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation {
            text: format!("Field '{field}' must not be empty."),
            details: Some(serde_json::json!({ "field": field })),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_visibility(raw: &str) -> Result<String, AppError> {
    match raw.trim() {
        "private" | "public" => Ok(raw.trim().to_owned()),
        _ => Err(AppError::Validation {
            text: "Field 'visibility' must be 'private' or 'public'.".into(),
            details: Some(serde_json::json!({ "field": "visibility" })),
        }),
    }
}

fn caller_effective_role(
    ws: &Workspace,
    ctx: &RequestContext,
    member_role: Option<WorkspaceMemberRole>,
) -> Option<WorkspaceMemberRole> {
    if ctx.actor.actor_type == ActorType::Agent {
        return ctx.agent_member_role;
    }
    if ws.parsed_kind() == WorkspaceKind::Personal
        && ctx
            .user_uuid_id
            .as_deref()
            .zip(ws.owner_user_uuid_id.as_deref())
            .is_some_and(|(u, o)| uuids_match(u, o))
    {
        return Some(WorkspaceMemberRole::Owner);
    }
    if ws.parsed_kind() == WorkspaceKind::Team
        && ctx
            .user_uuid_id
            .as_deref()
            .zip(ws.owner_user_uuid_id.as_deref())
            .is_some_and(|(u, o)| uuids_match(u, o))
    {
        return Some(WorkspaceMemberRole::Owner);
    }
    member_role
}

pub async fn load_authorized_workspace(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    action: AccessAction,
) -> Result<(Workspace, Option<WorkspaceMemberRole>), AppError> {
    let ws = ws_dal::get_workspace(db, workspace_id)
        .await?
        .ok_or_else(|| AppError::not_found("Workspace was not found."))?;
    let member_role = match &ctx.user_uuid_id {
        Some(user_uuid) => ws_dal::get_member_role(db, &ws.id, user_uuid).await?,
        None => None,
    };
    let effective_role = caller_effective_role(&ws, ctx, member_role);
    authorize_workspace_access(ctx, &ws.to_policy_target(effective_role), action)?;
    Ok((ws, effective_role))
}

pub(crate) fn require_admin_or_owner(
    ws: &Workspace,
    ctx: &RequestContext,
    effective_role: Option<WorkspaceMemberRole>,
) -> Result<(), AppError> {
    if ctx.caller_app_id != TASKS_APP_ID {
        if ws.owner_app_id == ctx.caller_app_id {
            return Ok(());
        }
        return Err(AppError::Forbidden(
            "Calling app does not own this workspace.".into(),
        ));
    }
    match effective_role {
        Some(WorkspaceMemberRole::Owner | WorkspaceMemberRole::Admin) => Ok(()),
        _ => Err(AppError::Forbidden(
            "Workspace owner or admin permission is required.".into(),
        )),
    }
}

pub async fn list_workspaces(db: &Db, ctx: &RequestContext) -> Result<Vec<Workspace>, AppError> {
    if ctx.actor.actor_type == ActorType::Agent {
        let Some(ws_id) = ctx.agent_workspace_id.as_deref() else {
            return Ok(Vec::new());
        };
        let Some(ws) = ws_dal::get_workspace(db, ws_id).await? else {
            return Ok(Vec::new());
        };
        return Ok(vec![ws]);
    }

    if ctx.caller_app_id != TASKS_APP_ID {
        return ws_dal::list_for_app(db, &ctx.caller_app_id).await;
    }

    let Some(user_uuid) = ctx.user_uuid_id.as_deref() else {
        return Err(AppError::Unauthorized(
            "A verified user identity is required to list workspaces.".into(),
        ));
    };

    ws_dal::ensure_personal_workspace(db, user_uuid).await?;
    ws_dal::list_for_user(db, user_uuid).await
}

pub async fn create_workspace(
    db: &Db,
    ctx: &RequestContext,
    input: CreateWorkspaceInput,
) -> Result<(Workspace, bool), AppError> {
    if ctx.actor.actor_type == ActorType::Agent {
        return Err(AppError::Forbidden(
            "Workspace agents cannot create new workspaces.".into(),
        ));
    }

    let name = validate_non_empty("name", &input.name)?;
    let kind = input.kind.as_deref().unwrap_or("team").trim();

    if let Some(requested_app) = input.owner_app_id.as_deref()
        && requested_app != ctx.caller_app_id
    {
        return Err(AppError::Forbidden(
            "Cannot create a workspace owned by another app_id.".into(),
        ));
    }

    let allow_tasks_app_writes = input.allow_tasks_app_writes.unwrap_or(true);
    let allow_public_task_sharing = input.allow_public_task_sharing.unwrap_or(true);

    match kind {
        "personal" => Err(AppError::bad_request(
            "Personal workspaces are created automatically.",
        )),
        "app" => {
            if ctx.caller_app_id == TASKS_APP_ID {
                return Err(AppError::Forbidden(
                    "Only an owning app backend can provision an app workspace.".into(),
                ));
            }
            ws_dal::ensure_app_workspace(
                db,
                &ctx.caller_app_id,
                &name,
                allow_tasks_app_writes,
                allow_public_task_sharing,
            )
            .await
        }
        "team" => {
            if ctx.caller_app_id == TASKS_APP_ID && ctx.user_uuid_id.is_none() {
                return Err(AppError::Unauthorized(
                    "A verified user identity is required to create a team workspace.".into(),
                ));
            }
            if ctx.caller_app_id != TASKS_APP_ID
                && let Some(owner_uuid) = ctx.user_uuid_id.as_deref()
            {
                return ws_dal::ensure_app_owner_team_workspace(
                    db,
                    &name,
                    &ctx.caller_app_id,
                    owner_uuid,
                    allow_tasks_app_writes,
                    allow_public_task_sharing,
                )
                .await;
            }
            let ws = ws_dal::create_team_workspace(
                db,
                &name,
                &ctx.caller_app_id,
                ctx.user_uuid_id.as_deref(),
                allow_tasks_app_writes,
                allow_public_task_sharing,
            )
            .await?;
            Ok((ws, true))
        }
        _ => Err(AppError::Validation {
            text: "Field 'kind' must be 'team' or 'app'.".into(),
            details: Some(serde_json::json!({ "field": "kind" })),
        }),
    }
}

pub async fn update_workspace(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    input: UpdateWorkspaceInput,
) -> Result<Workspace, AppError> {
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    let name = match input.name {
        Some(raw) => validate_non_empty("name", &raw)?,
        None => ws.name.clone(),
    };
    let visibility = match input.visibility {
        Some(raw) => validate_visibility(&raw)?,
        None => ws.visibility.clone(),
    };
    let allow_tasks_app_writes = input
        .allow_tasks_app_writes
        .unwrap_or(ws.allow_tasks_app_writes);
    let allow_public_task_sharing = input
        .allow_public_task_sharing
        .unwrap_or(ws.allow_public_task_sharing);

    ws_dal::update_workspace(
        db,
        &ws.id,
        &name,
        allow_tasks_app_writes,
        allow_public_task_sharing,
        &visibility,
    )
    .await?
    .ok_or_else(|| AppError::not_found("Workspace was not found."))
}

pub async fn delete_workspace(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<(), AppError> {
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if ws.parsed_kind() == WorkspaceKind::Personal {
        return Err(AppError::Conflict {
            code: "personal_workspace_protected",
            text: "Personal workspaces cannot be deleted.".into(),
            details: None,
        });
    }
    if ws.parsed_kind() == WorkspaceKind::App || ws.owner_app_id != TASKS_APP_ID {
        return Err(AppError::Conflict {
            code: "integration_workspace_protected",
            text: "App integration workspaces are required by connected apps and cannot be deleted."
                .into(),
            details: None,
        });
    }
    if role != Some(WorkspaceMemberRole::Owner) {
        return Err(AppError::Forbidden(
            "Only a workspace owner can delete this workspace.".into(),
        ));
    }

    ws_dal::delete_workspace(db, &ws.id).await?;
    Ok(())
}

pub async fn list_members(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<WorkspaceMember>, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    ws_dal::list_members(db, &ws.id).await
}

pub async fn add_member(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    member_user_uuid: &str,
    raw_role: &str,
) -> Result<WorkspaceMember, AppError> {
    let (ws, caller_role) =
        load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if ws.parsed_kind() == WorkspaceKind::Personal {
        return Err(AppError::bad_request(
            "Personal workspaces cannot have additional members.",
        ));
    }
    require_admin_or_owner(&ws, ctx, caller_role)?;

    let parsed_uuid =
        Uuid::parse_str(member_user_uuid.trim()).map_err(|_| AppError::Validation {
            text: "Field 'user_uuid_id' must be a valid UUID.".into(),
            details: Some(serde_json::json!({ "field": "user_uuid_id" })),
        })?;
    let role = parse_member_role(raw_role.trim()).ok_or_else(|| AppError::Validation {
        text: "Field 'member_role' must be owner, admin, member, or viewer.".into(),
        details: Some(serde_json::json!({ "field": "member_role" })),
    })?;

    if role == WorkspaceMemberRole::Owner
        && ctx.caller_app_id == TASKS_APP_ID
        && caller_role != Some(WorkspaceMemberRole::Owner)
    {
        return Err(AppError::Forbidden(
            "Only a workspace owner can add another owner.".into(),
        ));
    }

    ws_dal::add_member(db, &ws.id, &parsed_uuid.hyphenated().to_string(), role).await
}

pub async fn update_member_role(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    member_user_uuid: &str,
    raw_role: &str,
) -> Result<WorkspaceMember, AppError> {
    let (ws, caller_role) =
        load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if ws.parsed_kind() == WorkspaceKind::Personal {
        return Err(AppError::bad_request(
            "Personal workspace ownership cannot be modified.",
        ));
    }
    require_admin_or_owner(&ws, ctx, caller_role)?;

    let new_role = parse_member_role(raw_role.trim()).ok_or_else(|| AppError::Validation {
        text: "Field 'member_role' must be owner, admin, member, or viewer.".into(),
        details: Some(serde_json::json!({ "field": "member_role" })),
    })?;

    let target_role = ws_dal::get_member_role(db, &ws.id, member_user_uuid)
        .await?
        .ok_or_else(|| AppError::not_found("Workspace member was not found."))?;

    if ctx.caller_app_id == TASKS_APP_ID && caller_role != Some(WorkspaceMemberRole::Owner) {
        if target_role == WorkspaceMemberRole::Owner {
            return Err(AppError::Forbidden(
                "Admins cannot modify a workspace owner.".into(),
            ));
        }
        if new_role == WorkspaceMemberRole::Owner {
            return Err(AppError::Forbidden(
                "Admins cannot promote a member to owner.".into(),
            ));
        }
    }

    if target_role == WorkspaceMemberRole::Owner
        && new_role != WorkspaceMemberRole::Owner
        && ws.parsed_kind() == WorkspaceKind::Team
        && ws_dal::count_owners(db, &ws.id).await? <= 1
    {
        return Err(AppError::Conflict {
            code: "last_owner_protected",
            text: "Cannot demote the last owner of a team workspace.".into(),
            details: None,
        });
    }

    ws_dal::update_member_role(db, &ws.id, member_user_uuid, new_role)
        .await?
        .ok_or_else(|| AppError::not_found("Workspace member was not found."))
}

pub async fn remove_member(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    member_user_uuid: &str,
) -> Result<(), AppError> {
    let (ws, caller_role) =
        load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if ws.parsed_kind() == WorkspaceKind::Personal {
        return Err(AppError::bad_request(
            "Personal workspace owner cannot be removed.",
        ));
    }
    require_admin_or_owner(&ws, ctx, caller_role)?;

    let target_role = ws_dal::get_member_role(db, &ws.id, member_user_uuid)
        .await?
        .ok_or_else(|| AppError::not_found("Workspace member was not found."))?;

    if ctx.caller_app_id == TASKS_APP_ID
        && caller_role != Some(WorkspaceMemberRole::Owner)
        && target_role == WorkspaceMemberRole::Owner
    {
        return Err(AppError::Forbidden(
            "Admins cannot remove a workspace owner.".into(),
        ));
    }

    if target_role == WorkspaceMemberRole::Owner
        && ws.parsed_kind() == WorkspaceKind::Team
        && ws_dal::count_owners(db, &ws.id).await? <= 1
    {
        return Err(AppError::Conflict {
            code: "last_owner_protected",
            text: "Cannot remove the last owner of a team workspace.".into(),
            details: None,
        });
    }

    ws_dal::remove_member(db, &ws.id, member_user_uuid).await?;
    Ok(())
}

pub async fn create_invite(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    input: CreateInviteInput,
) -> Result<CreatedWorkspaceInvite, AppError> {
    let (ws, caller_role) =
        load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if ws.parsed_kind() == WorkspaceKind::Personal {
        return Err(AppError::bad_request(
            "Personal workspaces do not support invite links.",
        ));
    }
    require_admin_or_owner(&ws, ctx, caller_role)?;

    let target_role =
        parse_member_role(input.target_member_role.trim()).ok_or_else(|| AppError::Validation {
            text: "Field 'target_member_role' must be admin, member, or viewer.".into(),
            details: Some(serde_json::json!({ "field": "target_member_role" })),
        })?;
    if target_role == WorkspaceMemberRole::Owner {
        return Err(AppError::Validation {
            text: "Invite links cannot grant owner role directly.".into(),
            details: Some(serde_json::json!({ "field": "target_member_role" })),
        });
    }

    if let Some(max_uses) = input.max_uses
        && max_uses <= 0
    {
        return Err(AppError::Validation {
            text: "Field 'max_uses' must be greater than 0.".into(),
            details: Some(serde_json::json!({ "field": "max_uses" })),
        });
    }

    let expires_at = match input.expires_at {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            chrono::DateTime::parse_from_rfc3339(trimmed).map_err(|_| AppError::Validation {
                text: "Field 'expires_at' must be a valid RFC 3339 timestamp.".into(),
                details: Some(serde_json::json!({ "field": "expires_at" })),
            })?;
            Some(trimmed.to_owned())
        }
        _ => None,
    };

    let created_by = ctx
        .user_uuid_id
        .clone()
        .unwrap_or_else(|| ctx.attribution_key());
    let raw_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let token_hash = sha256_hex(&raw_token);

    let invite = ws_dal::create_invite(
        db,
        &ws.id,
        &token_hash,
        target_role,
        &created_by,
        input.max_uses,
        expires_at,
    )
    .await?;

    Ok(CreatedWorkspaceInvite {
        invite,
        invite_token: raw_token,
    })
}

pub async fn list_invites(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<WorkspaceInvite>, AppError> {
    let (ws, caller_role) =
        load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    require_admin_or_owner(&ws, ctx, caller_role)?;
    ws_dal::list_invites(db, &ws.id).await
}

pub async fn revoke_invite(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    invite_id: &str,
) -> Result<(), AppError> {
    let (ws, caller_role) =
        load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, caller_role)?;
    if !ws_dal::revoke_invite(db, &ws.id, invite_id).await? {
        return Err(AppError::not_found("Workspace invite was not found."));
    }
    Ok(())
}

pub async fn accept_invite(
    db: &Db,
    ctx: &RequestContext,
    raw_token: &str,
) -> Result<AcceptedInvite, AppError> {
    if ctx.actor.actor_type != ActorType::Human {
        return Err(AppError::Forbidden(
            "Only authenticated human accounts can accept workspace invites.".into(),
        ));
    }
    let Some(user_uuid) = ctx.user_uuid_id.as_deref() else {
        return Err(AppError::Unauthorized(
            "A verified user identity is required to accept an invite.".into(),
        ));
    };
    let trimmed = raw_token.trim();
    if trimmed.is_empty() {
        return Err(AppError::bad_request("Invite token must not be empty."));
    }
    let token_hash = sha256_hex(trimmed);
    ws_dal::accept_invite(db, &token_hash, user_uuid, &ctx.caller_app_id).await
}

// --- List Groups and Lists ---

pub async fn list_groups(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<ListGroup>, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    lists_dal::list_groups(db, &ws.id).await
}

pub async fn create_list_group(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: Option<String>,
    name: &str,
    position: Option<i64>,
) -> Result<ListGroup, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let name = validate_non_empty("name", name)?;
    lists_dal::create_list_group(db, &ws.id, project_id, &name, position.unwrap_or(0)).await
}

pub async fn update_list_group(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    group_id: &str,
    name: Option<String>,
    position: Option<i64>,
) -> Result<ListGroup, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = lists_dal::get_list_group(db, &ws.id, group_id)
        .await?
        .ok_or_else(|| AppError::not_found("List group was not found."))?;
    let name = match name {
        Some(raw) => validate_non_empty("name", &raw)?,
        None => existing.name,
    };
    let position = position.unwrap_or(existing.position);
    lists_dal::update_list_group(db, &ws.id, group_id, &name, position)
        .await?
        .ok_or_else(|| AppError::not_found("List group was not found."))
}

pub async fn delete_list_group(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    group_id: &str,
) -> Result<(), AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if !lists_dal::delete_list_group(db, &ws.id, group_id).await? {
        return Err(AppError::not_found("List group was not found."));
    }
    Ok(())
}

pub async fn list_lists(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<TaskList>, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    lists_dal::list_lists(db, &ws.id).await
}

pub struct CreateListInput {
    pub project_id: Option<String>,
    pub list_group_id: Option<String>,
    pub name: String,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

pub struct UpdateListInput {
    pub project_id: Option<Option<String>>,
    pub list_group_id: Option<Option<String>>,
    pub name: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

pub async fn create_list(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    input: CreateListInput,
) -> Result<TaskList, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let name = validate_non_empty("name", &input.name)?;
    let visibility = match input.visibility {
        Some(raw) => validate_visibility(&raw)?,
        None => "private".to_owned(),
    };
    if let Some(gid) = &input.list_group_id
        && lists_dal::get_list_group(db, &ws.id, gid).await?.is_none()
    {
        return Err(AppError::Validation {
            text: "List group does not belong to this workspace.".into(),
            details: Some(serde_json::json!({ "field": "list_group_id" })),
        });
    }
    lists_dal::create_list(
        db,
        &ws.id,
        input.project_id,
        input.list_group_id,
        &name,
        &visibility,
        input.position.unwrap_or(0),
    )
    .await
}

pub async fn update_list(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    list_id: &str,
    input: UpdateListInput,
) -> Result<TaskList, AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = lists_dal::get_list(db, &ws.id, list_id)
        .await?
        .ok_or_else(|| AppError::not_found("List was not found."))?;
    let next_project = match input.project_id {
        Some(maybe_pid) => {
            if let Some(pid) = &maybe_pid
                && structured_dal::get_project(db, &ws.id, pid).await?.is_none()
            {
                return Err(AppError::Validation {
                    text: "Project does not belong to this workspace.".into(),
                    details: Some(serde_json::json!({ "field": "project_id" })),
                });
            }
            if existing.project_id.is_none() && maybe_pid.is_some() {
                let is_integration_ws =
                    ws.parsed_kind() == WorkspaceKind::App || ws.owner_app_id != TASKS_APP_ID;
                let is_personal_ws = ws.parsed_kind() == WorkspaceKind::Personal;
                if is_personal_ws || is_integration_ws {
                    let all_lists = lists_dal::list_lists(db, &ws.id).await?;
                    let top_level_count =
                        all_lists.iter().filter(|l| l.project_id.is_none()).count();
                    let lower = existing.name.trim().to_lowercase();
                    let is_default = top_level_count <= 1
                        || (is_personal_ws && lower == "tasks")
                        || (is_integration_ws
                            && (lower == "annotations" || lower.starts_with("annotations ")));
                    if is_default {
                        return Err(AppError::Conflict {
                            code: "integration_list_protected",
                            text: "Default and app-integration lists must remain standalone in their workspace."
                                .into(),
                            details: None,
                        });
                    }
                }
            }
            maybe_pid
        }
        None => existing.project_id,
    };
    let next_group = match input.list_group_id {
        Some(maybe_gid) => {
            if let Some(gid) = &maybe_gid
                && lists_dal::get_list_group(db, &ws.id, gid).await?.is_none()
            {
                return Err(AppError::Validation {
                    text: "List group does not belong to this workspace.".into(),
                    details: Some(serde_json::json!({ "field": "list_group_id" })),
                });
            }
            maybe_gid
        }
        None => existing.list_group_id,
    };
    let name = match input.name {
        Some(raw) => validate_non_empty("name", &raw)?,
        None => existing.name,
    };
    let visibility = match input.visibility {
        Some(raw) => validate_visibility(&raw)?,
        None => existing.visibility,
    };
    let position = input.position.unwrap_or(existing.position);

    lists_dal::update_list(
        db,
        &ws.id,
        list_id,
        next_project,
        next_group,
        &name,
        &visibility,
        position,
    )
    .await?
    .ok_or_else(|| AppError::not_found("List was not found."))
}

pub async fn delete_list(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    list_id: &str,
) -> Result<(), AppError> {
    let (ws, _) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = lists_dal::get_list(db, &ws.id, list_id)
        .await?
        .ok_or_else(|| AppError::not_found("List was not found."))?;
    let is_integration_ws =
        ws.parsed_kind() == WorkspaceKind::App || ws.owner_app_id != TASKS_APP_ID;
    let is_personal_ws = ws.parsed_kind() == WorkspaceKind::Personal;
    if existing.project_id.is_none() && (is_personal_ws || is_integration_ws) {
        let all_lists = lists_dal::list_lists(db, &ws.id).await?;
        let top_level_count = all_lists.iter().filter(|l| l.project_id.is_none()).count();
        let normalized_name = existing.name.trim().to_ascii_lowercase();
        let is_default_personal_inbox = is_personal_ws && normalized_name == "tasks";
        let is_integration_default_list = is_integration_ws
            && (normalized_name == "annotations" || normalized_name.starts_with("annotations "));
        if top_level_count <= 1 || is_default_personal_inbox || is_integration_default_list {
            return Err(AppError::Conflict {
                code: "integration_list_protected",
                text: "Default or app-integration lists cannot be deleted.".into(),
                details: None,
            });
        }
    }
    if !lists_dal::delete_list(db, &ws.id, list_id).await? {
        return Err(AppError::not_found("List was not found."));
    }
    Ok(())
}
