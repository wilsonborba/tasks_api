//! Cross-app boundary isolation and task provenance policy (T2.6.C, T2.6.E, T2.6.F, T2.6.I).

use crate::{
    core::{error::AppError, utils::uuids_match},
    domain::models::auth::{ActorType, RequestContext, TASKS_APP_ID, WorkspaceMemberRole},
};

/// Workspace category aligned with T2.6.A to T2.6.C.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceKind {
    Personal,
    App,
    Team,
}

/// Operation class checked against workspace boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessAction {
    Read,
    Write,
}

/// Minimal workspace policy descriptor evaluated before reading or writing tasks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePolicyTarget {
    pub workspace_id: String,
    pub kind: WorkspaceKind,
    pub owner_user_uuid_id: Option<String>,
    pub owner_app_id: String,
    pub allow_tasks_app_writes: bool,
    pub user_member_role: Option<WorkspaceMemberRole>,
}

/// Two-field provenance recorded on task creation (T2.6.I).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskProvenance {
    pub owner_app_id: String,
    pub created_via_app_id: String,
}

/// Enforce cross-app isolation, unified `tasks` access, and workspace-bounded agent access.
pub fn authorize_workspace_access(
    ctx: &RequestContext,
    target: &WorkspacePolicyTarget,
    action: AccessAction,
) -> Result<(), AppError> {
    if ctx.actor.actor_type == ActorType::Agent {
        if ctx.agent_workspace_id.as_deref() != Some(target.workspace_id.as_str()) {
            return Err(AppError::Forbidden(
                "Agent token is restricted to its assigned workspace.".into(),
            ));
        }
        if action == AccessAction::Write
            && !ctx.agent_member_role.is_some_and(|role| role.can_write())
        {
            return Err(AppError::Forbidden(
                "Agent role does not permit writes in this workspace.".into(),
            ));
        }
        return Ok(());
    }

    if ctx.caller_app_id != TASKS_APP_ID {
        if !matches!(target.kind, WorkspaceKind::App | WorkspaceKind::Team)
            || target.owner_app_id != ctx.caller_app_id
        {
            return Err(AppError::Forbidden(
                "Calling app may access only app or team workspaces owned by its app_id.".into(),
            ));
        }
        return Ok(());
    }

    let Some(user_uuid) = ctx.user_uuid_id.as_deref() else {
        return Err(AppError::Unauthorized(
            "A verified user identity is required for unified tasks access.".into(),
        ));
    };

    match target.kind {
        WorkspaceKind::Personal => {
            if !target
                .owner_user_uuid_id
                .as_deref()
                .is_some_and(|owner| uuids_match(owner, user_uuid))
            {
                return Err(AppError::Forbidden(
                    "User does not own this personal workspace.".into(),
                ));
            }
        }
        WorkspaceKind::Team => {
            let role = if target
                .owner_user_uuid_id
                .as_deref()
                .is_some_and(|owner| uuids_match(owner, user_uuid))
            {
                Some(WorkspaceMemberRole::Owner)
            } else {
                target.user_member_role
            };
            let Some(role) = role else {
                return Err(AppError::Forbidden(
                    "User does not have permission for this workspace.".into(),
                ));
            };
            if action == AccessAction::Write && !role.can_write() {
                return Err(AppError::Forbidden(
                    "Member role does not permit writes in this workspace.".into(),
                ));
            }
        }
        WorkspaceKind::App => {
            let Some(role) = target.user_member_role else {
                return Err(AppError::Forbidden(
                    "User does not have permission for this workspace.".into(),
                ));
            };
            if action == AccessAction::Write {
                if !role.can_write() {
                    return Err(AppError::Forbidden(
                        "Member role does not permit writes in this workspace.".into(),
                    ));
                }
                if !target.allow_tasks_app_writes {
                    return Err(AppError::Forbidden(
                        "Writes from the tasks app are disabled for this app workspace.".into(),
                    ));
                }
            }
        }
    }

    Ok(())
}

/// Authorize task creation and derive `(owner_app_id, created_via_app_id)` provenance (T2.6.I).
pub fn task_provenance(
    ctx: &RequestContext,
    target: &WorkspacePolicyTarget,
) -> Result<TaskProvenance, AppError> {
    authorize_workspace_access(ctx, target, AccessAction::Write)?;
    Ok(TaskProvenance {
        owner_app_id: target.owner_app_id.clone(),
        created_via_app_id: ctx.caller_app_id.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::auth::Actor;

    fn app_ctx(app_id: &str, user_uuid: Option<&str>) -> RequestContext {
        let actor = match user_uuid {
            Some(uuid) => Actor::human(uuid),
            None => Actor::app(app_id),
        };
        RequestContext {
            caller_app_id: app_id.into(),
            user_uuid_id: user_uuid.map(str::to_owned),
            actor,
            agent_workspace_id: None,
            agent_member_role: None,
        }
    }

    fn workspace(
        kind: WorkspaceKind,
        owner_app_id: &str,
        allow_tasks_app_writes: bool,
        user_member_role: Option<WorkspaceMemberRole>,
    ) -> WorkspacePolicyTarget {
        WorkspacePolicyTarget {
            workspace_id: "ws-1".into(),
            kind,
            owner_user_uuid_id: (kind == WorkspaceKind::Personal).then(|| "u-1".into()),
            owner_app_id: owner_app_id.into(),
            allow_tasks_app_writes,
            user_member_role,
        }
    }

    #[test]
    fn non_tasks_app_allows_own_app_and_team_workspaces_only() {
        let cert_ctx = app_ctx("certifications", Some("u-1"));
        let cert_app_ws = workspace(WorkspaceKind::App, "certifications", false, None);
        let cert_team_ws = workspace(WorkspaceKind::Team, "certifications", false, None);
        let ann_app_ws = workspace(
            WorkspaceKind::App,
            "annotations",
            true,
            Some(WorkspaceMemberRole::Owner),
        );
        let ann_team_ws = workspace(
            WorkspaceKind::Team,
            "annotations",
            true,
            Some(WorkspaceMemberRole::Member),
        );
        let personal_ws = workspace(
            WorkspaceKind::Personal,
            "tasks",
            true,
            Some(WorkspaceMemberRole::Owner),
        );

        assert!(authorize_workspace_access(&cert_ctx, &cert_app_ws, AccessAction::Read).is_ok());
        assert!(authorize_workspace_access(&cert_ctx, &cert_app_ws, AccessAction::Write).is_ok());
        assert!(authorize_workspace_access(&cert_ctx, &cert_team_ws, AccessAction::Read).is_ok());
        assert!(authorize_workspace_access(&cert_ctx, &cert_team_ws, AccessAction::Write).is_ok());

        assert!(authorize_workspace_access(&cert_ctx, &ann_app_ws, AccessAction::Read).is_err());
        assert!(authorize_workspace_access(&cert_ctx, &ann_app_ws, AccessAction::Write).is_err());
        assert!(authorize_workspace_access(&cert_ctx, &ann_team_ws, AccessAction::Read).is_err());
        assert!(authorize_workspace_access(&cert_ctx, &ann_team_ws, AccessAction::Write).is_err());
        assert!(authorize_workspace_access(&cert_ctx, &personal_ws, AccessAction::Read).is_err());
        assert!(authorize_workspace_access(&cert_ctx, &personal_ws, AccessAction::Write).is_err());
    }

    #[test]
    fn tasks_unified_access_obeys_roles_ownership_and_allow_tasks_app_writes() {
        let tasks_ctx = app_ctx("tasks", Some("u-1"));
        let cert_writable = workspace(
            WorkspaceKind::App,
            "certifications",
            true,
            Some(WorkspaceMemberRole::Member),
        );
        let cert_readonly = workspace(
            WorkspaceKind::App,
            "certifications",
            false,
            Some(WorkspaceMemberRole::Member),
        );
        let cert_viewer = workspace(
            WorkspaceKind::App,
            "certifications",
            true,
            Some(WorkspaceMemberRole::Viewer),
        );
        let team_viewer = workspace(
            WorkspaceKind::Team,
            "tasks",
            false,
            Some(WorkspaceMemberRole::Viewer),
        );
        let team_member = workspace(
            WorkspaceKind::Team,
            "tasks",
            false,
            Some(WorkspaceMemberRole::Member),
        );
        let personal_ws = workspace(WorkspaceKind::Personal, "tasks", false, None);

        assert!(authorize_workspace_access(&tasks_ctx, &cert_readonly, AccessAction::Read).is_ok());
        assert!(
            authorize_workspace_access(&tasks_ctx, &cert_readonly, AccessAction::Write).is_err()
        );
        assert!(authorize_workspace_access(&tasks_ctx, &cert_viewer, AccessAction::Read).is_ok());
        assert!(authorize_workspace_access(&tasks_ctx, &cert_viewer, AccessAction::Write).is_err());

        assert!(authorize_workspace_access(&tasks_ctx, &team_viewer, AccessAction::Read).is_ok());
        assert!(authorize_workspace_access(&tasks_ctx, &team_viewer, AccessAction::Write).is_err());
        assert!(authorize_workspace_access(&tasks_ctx, &team_member, AccessAction::Write).is_ok());

        let prov = task_provenance(&tasks_ctx, &cert_writable).unwrap();
        assert_eq!(prov.owner_app_id, "certifications");
        assert_eq!(prov.created_via_app_id, "tasks");

        let personal_prov = task_provenance(&tasks_ctx, &personal_ws).unwrap();
        assert_eq!(personal_prov.owner_app_id, "tasks");
        assert_eq!(personal_prov.created_via_app_id, "tasks");
    }

    #[test]
    fn agent_actor_is_bounded_to_workspace_and_role() {
        let agent_viewer = RequestContext {
            caller_app_id: "tasks".into(),
            user_uuid_id: None,
            actor: Actor::agent("agent-1", Some("u-1".into())),
            agent_workspace_id: Some("ws-1".into()),
            agent_member_role: Some(WorkspaceMemberRole::Viewer),
        };
        let ws1 = workspace(WorkspaceKind::Team, "tasks", false, None);
        let mut ws2 = ws1.clone();
        ws2.workspace_id = "ws-2".into();

        assert!(authorize_workspace_access(&agent_viewer, &ws1, AccessAction::Read).is_ok());
        assert!(authorize_workspace_access(&agent_viewer, &ws1, AccessAction::Write).is_err());
        assert!(authorize_workspace_access(&agent_viewer, &ws2, AccessAction::Read).is_err());
    }
}
