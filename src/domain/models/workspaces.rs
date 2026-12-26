//! Domain models for workspaces, RBAC members, shareable invites, list groups, and lists.

use serde::{Deserialize, Serialize};

use crate::domain::{
    models::auth::WorkspaceMemberRole,
    services::policy::{WorkspaceKind, WorkspacePolicyTarget},
};

pub const DEFAULT_INBOX_LIST_NAME: &str = "Tasks";

/// Workspace record (`personal`, `app`, or `team`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Workspace {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub kind: String,
    pub owner_app_id: String,
    pub owner_user_uuid_id: Option<String>,
    pub allow_tasks_app_writes: bool,
    pub allow_public_task_sharing: bool,
    pub visibility: String,
    pub created_at: String,
    pub updated_at: String,
}

impl Workspace {
    pub fn parsed_kind(&self) -> WorkspaceKind {
        match self.kind.as_str() {
            "personal" => WorkspaceKind::Personal,
            "app" => WorkspaceKind::App,
            _ => WorkspaceKind::Team,
        }
    }

    pub fn to_policy_target(
        &self,
        user_member_role: Option<WorkspaceMemberRole>,
    ) -> WorkspacePolicyTarget {
        WorkspacePolicyTarget {
            workspace_id: self.id.clone(),
            kind: self.parsed_kind(),
            owner_user_uuid_id: self.owner_user_uuid_id.clone(),
            owner_app_id: self.owner_app_id.clone(),
            allow_tasks_app_writes: self.allow_tasks_app_writes,
            user_member_role,
        }
    }
}

/// Workspace membership record with RBAC `member_role`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceMember {
    pub workspace_id: String,
    pub user_uuid_id: String,
    pub member_role: WorkspaceMemberRole,
    pub created_at: String,
}

/// Public-safe invite metadata (never includes `token_hash` or plaintext `invite_token`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceInvite {
    pub id: String,
    pub workspace_id: String,
    pub target_member_role: WorkspaceMemberRole,
    pub created_by_user_uuid_id: String,
    pub max_uses: Option<i64>,
    pub use_count: i64,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
}

/// One-time creation payload returning the opaque `invite_token` alongside invite metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatedWorkspaceInvite {
    pub invite: WorkspaceInvite,
    pub invite_token: String,
}

/// Result returned when an authenticated user accepts a shareable invite link.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptedInvite {
    pub workspace: Workspace,
    pub member: WorkspaceMember,
}

/// Collapsible list group inside a workspace or project.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListGroup {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub position: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Task list (including auto-created default `Tasks` inbox list).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskList {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub list_group_id: Option<String>,
    pub name: String,
    pub visibility: String,
    pub position: i64,
    pub created_at: String,
    pub updated_at: String,
}

pub fn parse_member_role(raw: &str) -> Option<WorkspaceMemberRole> {
    match raw {
        "owner" => Some(WorkspaceMemberRole::Owner),
        "admin" => Some(WorkspaceMemberRole::Admin),
        "member" => Some(WorkspaceMemberRole::Member),
        "viewer" => Some(WorkspaceMemberRole::Viewer),
        _ => None,
    }
}

pub fn member_role_str(role: WorkspaceMemberRole) -> &'static str {
    match role {
        WorkspaceMemberRole::Owner => "owner",
        WorkspaceMemberRole::Admin => "admin",
        WorkspaceMemberRole::Member => "member",
        WorkspaceMemberRole::Viewer => "viewer",
    }
}
