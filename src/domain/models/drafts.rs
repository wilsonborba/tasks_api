//! Domain models for synchronized `ai_task_drafts`, closed-catalog snapshots, and proposal payloads (T2.12).

use serde::{Deserialize, Serialize};

use crate::domain::models::tasks::TaskDetail;

pub const DRAFT_STATUSES: &[&str] = &["pending_review", "applied", "discarded", "expired"];
pub const SIMPLE_DRAFT_KIND: &str = "simple_tasks";

/// One 1-level proposed child subtask nested inside a `DraftTaskItem` (schema v3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DraftSubtaskItem {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_due_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
}

/// One ranked closed-catalog candidate suggestion surfaced as a 1-click chip in Drafts UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DraftLinkCandidate {
    pub entity_type: String,
    pub entity_id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breadcrumb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_id: Option<String>,
    pub score: f64,
}

/// One proposed task item stored inside the schema-validated CouchDB `ai_draft_payload` document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DraftTaskItem {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_start_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_due_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_important: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtasks: Vec<DraftSubtaskItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_list_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_list_group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_parent_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub role_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goal_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link_candidates: Vec<DraftLinkCandidate>,
}

/// Read-only closed-catalog workspace entry for deterministic semantic entity linking.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiCatalogWorkspace {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub kind: String,
    pub owner_app_id: String,
    pub updated_at: String,
}

/// Read-only closed-catalog project entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiCatalogProject {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<String>,
    pub updated_at: String,
}

/// Read-only closed-catalog list group entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiCatalogListGroup {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub name: String,
    pub updated_at: String,
}

/// Read-only closed-catalog list entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiCatalogList {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_group_name: Option<String>,
    pub name: String,
    pub updated_at: String,
}

/// Read-only closed-catalog focus role entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiCatalogRole {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub created_at: String,
}

/// Read-only closed-catalog active goal entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiCatalogGoal {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_role_id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon_key: Option<String>,
    pub updated_at: String,
}

/// Read-only open parent task candidate for optional semantic parent suggestions (never auto-attached).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiCatalogParentTask {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_name: Option<String>,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    pub updated_at: String,
}

/// Complete read-only closed-catalog snapshot for one authenticated user (`GET /drafts/catalog`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiCatalogSnapshot {
    pub workspaces: Vec<AiCatalogWorkspace>,
    pub projects: Vec<AiCatalogProject>,
    pub list_groups: Vec<AiCatalogListGroup>,
    pub lists: Vec<AiCatalogList>,
    pub roles: Vec<AiCatalogRole>,
    pub goals: Vec<AiCatalogGoal>,
    pub parent_tasks: Vec<AiCatalogParentTask>,
}

/// One paginated search match returned by `GET /tasks/search` for the On-Demand Parent Task Picker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSearchItem {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<String>,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    pub subtask_count: i64,
}

/// Paginated task search response for `GET /tasks/search`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSearchPage {
    pub items: Vec<TaskSearchItem>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

/// External resource link attaching a created task back to an originating note or item.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalResourceLink {
    pub id: String,
    pub task_id: String,
    pub source_app: String,
    pub resource_type: String,
    pub resource_id: String,
    pub created_at: String,
}

/// Operational header of an AI task draft stored in PostgreSQL/SQLite.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiDraftSummary {
    pub id: String,
    pub owner_app_id: String,
    pub user_uuid_id: String,
    pub source_note_id: Option<String>,
    pub status: String,
    #[serde(skip_serializing)]
    pub couch_doc_id: String,
    pub schema_name: String,
    pub schema_version: i64,
    pub expires_at: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Hydrated AI draft detail combining operational header with CouchDB proposal items.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AiDraftDetail {
    #[serde(flatten)]
    pub summary: AiDraftSummary,
    pub draft_kind: String,
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_excerpt: Option<String>,
    pub items: Vec<DraftTaskItem>,
}

/// Result returned when applying part or all of a pending draft into real tasks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApplyDraftResult {
    pub draft: AiDraftSummary,
    pub created_tasks: Vec<TaskDetail>,
    pub external_links: Vec<ExternalResourceLink>,
}
