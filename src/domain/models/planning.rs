//! Domain models for private personal focus roles (`user_roles`), bindings, and Goals (`goals`, `goal_links`).

use serde::{Deserialize, Serialize};

use crate::domain::models::tasks::TaskSummary;

pub const ROLE_TARGET_TYPES: &[&str] = &["workspace", "project", "list", "task"];
pub const GOAL_TARGET_TYPES: &[&str] = &["project", "list", "task"];

/// User-private personal focus role (distinct from workspace `member_role` RBAC).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserRole {
    pub id: String,
    pub user_uuid_id: String,
    pub name: String,
    pub description: Option<String>,
    pub created_at: String,
}

/// User-private binding attaching a `user_role_id` to a workspace, project, list, or task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserRoleBinding {
    pub user_uuid_id: String,
    pub target_type: String,
    pub target_id: String,
    pub user_role_id: String,
    pub created_at: String,
}

/// Milestone entry stored inside the schema-validated CouchDB `goal_payload` document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GoalMilestone {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_date: Option<String>,
    pub completed: bool,
}

/// Computed progress rollup for a Goal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GoalProgress {
    pub progress_percent: f64,
    pub linked_tasks_total: i64,
    pub linked_tasks_completed: i64,
    pub child_goals_count: i64,
}

/// Summary projection of a Goal including computed progress.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GoalSummary {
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
    pub has_body: bool,
    #[serde(skip_serializing)]
    pub couch_doc_id: Option<String>,
    pub schema_name: Option<String>,
    pub schema_version: Option<i64>,
    pub progress: GoalProgress,
    pub created_at: String,
    pub updated_at: String,
}

/// Full Goal detail hydrated with CouchDB vision, success criteria, and milestones.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GoalDetail {
    #[serde(flatten)]
    pub summary: GoalSummary,
    pub vision: Option<String>,
    pub success_criteria: Option<String>,
    pub milestones: Vec<GoalMilestone>,
}

/// Link attaching a Goal to a Project, List, or Task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GoalLink {
    pub goal_id: String,
    pub target_type: String,
    pub target_id: String,
    pub created_at: String,
}

/// Tasks and goals grouped by the caller's effective personal focus role.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RolePlanningBucket {
    pub role_key: String,
    pub user_role: Option<UserRole>,
    pub tasks: Vec<TaskSummary>,
    pub goals: Vec<GoalSummary>,
}
