//! Domain models for multi-assignees, task dependencies, comments, immutable activity logs, external resource links, and workspace agents.

use serde::{Deserialize, Serialize};

use crate::domain::models::auth::{ActorType, WorkspaceMemberRole};

pub const TASK_LINK_TYPES: &[&str] = &["blocks", "blocked_by", "relates_to", "duplicates"];

/// Registered workspace agent metadata (`token_hash` is never serialized).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceAgent {
    pub agent_id: String,
    pub workspace_id: String,
    pub name: String,
    pub owner_user_uuid_id: String,
    pub member_role: WorkspaceMemberRole,
    pub is_revoked: bool,
    pub revoked_at: Option<String>,
    pub created_at: String,
}

/// Returned ONLY once when registering an agent or rotating its token.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssuedWorkspaceAgent {
    pub agent: WorkspaceAgent,
    pub agent_token: String,
}

/// Polymorphic task assignee (`human`, `agent`, or `app`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskAssignee {
    pub task_id: String,
    pub actor_type: ActorType,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
    pub assigned_at: String,
}

/// Task dependency edge (`blocks`, `blocked_by`, `relates_to`, `duplicates`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskLink {
    pub source_task_id: String,
    pub target_task_id: String,
    pub link_type: String,
    pub created_at: String,
}

/// Task comment combining PostgreSQL attribution header with schema-validated CouchDB body.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    pub workspace_id: String,
    pub task_id: String,
    pub actor_type: ActorType,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    pub schema_name: String,
    pub schema_version: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Append-only audit entry in `activity_log` with full actor attribution.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActivityEntry {
    pub id: String,
    pub workspace_id: String,
    pub task_id: Option<String>,
    pub event_type: String,
    pub summary: String,
    pub actor_type: ActorType,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
    pub created_at: String,
}

/// External resource link with optional human label (`annotations` notes, `certifications` studies, etc.).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LabeledExternalLink {
    pub id: String,
    pub task_id: String,
    pub source_app: String,
    pub resource_type: String,
    pub resource_id: String,
    pub label: Option<String>,
    pub created_at: String,
}
