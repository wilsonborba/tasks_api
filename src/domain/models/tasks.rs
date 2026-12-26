//! Domain models for tasks, subtasks, thin list projections, smart views, and attachments.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::models::auth::ActorType;

pub const TASK_STATUSES: &[&str] = &["idea", "todo", "in_progress", "completed", "cancelled"];
pub const TASK_KINDS: &[&str] = &["todo", "work_item"];
pub const TASK_HORIZONS: &[&str] = &["day", "week", "month", "quarter", "semester", "year"];
pub const REMINDER_KINDS: &[&str] = &["notification", "alarm"];
pub const REMINDER_STATUSES: &[&str] = &["pending", "fired", "snoozed", "dismissed"];

/// Scheduled notification or alarm attached to a task.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskReminder {
    pub id: String,
    pub task_id: String,
    pub remind_at: String,
    pub kind: String,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Checklist item stored inside the schema-validated CouchDB `task_payload` document.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChecklistItem {
    pub id: String,
    pub title: String,
    pub completed: bool,
}

/// Thin card projection returned on list and smart-view endpoints (no CouchDB fetch).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskSummary {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub task_key: Option<String>,
    pub title: String,
    pub owner_app_id: String,
    pub created_via_app_id: String,
    pub actor_type: ActorType,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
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
    pub next_due_at: Option<String>,
    pub position: i64,
    pub visibility: String,
    pub revision: i64,
    pub has_body: bool,
    #[serde(skip_serializing)]
    pub couch_doc_id: Option<String>,
    pub schema_name: Option<String>,
    pub schema_version: Option<i64>,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Full task representation hydrated with CouchDB body on `GET /tasks/{task_id}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskDetail {
    #[serde(flatten)]
    pub summary: TaskSummary,
    pub description: Option<String>,
    pub checklist: Vec<ChecklistItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_fields: Option<Value>,
}

/// Cursor-paginated slice of thin task card projections.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskPage {
    pub items: Vec<TaskSummary>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestions: Option<Vec<TaskSummary>>,
}

/// Built-in Microsoft To Do smart view modes (T2.7.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartView {
    All,
    MyDay,
    Important,
    Planned,
    AssignedToMe,
    Inbox,
    Completed,
}

impl SmartView {
    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("all") => Some(Self::All),
            Some("my_day") => Some(Self::MyDay),
            Some("important") => Some(Self::Important),
            Some("planned") => Some(Self::Planned),
            Some("assigned_to_me") => Some(Self::AssignedToMe),
            Some("inbox") => Some(Self::Inbox),
            Some("completed") => Some(Self::Completed),
            Some(_) => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::All => "all",
            Self::MyDay => "my_day",
            Self::Important => "important",
            Self::Planned => "planned",
            Self::AssignedToMe => "assigned_to_me",
            Self::Inbox => "inbox",
            Self::Completed => "completed",
        }
    }
}

/// Public-safe attachment metadata (`fsm_key` is kept server-side only).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub workspace_id: String,
    pub task_id: Option<String>,
    #[serde(skip_serializing)]
    pub fsm_key: String,
    pub filename: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub actor_type: ActorType,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
    pub created_at: String,
}

/// Minimal public-safe subtask card exposed only when `public_include_subtasks = true`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicSubtaskView {
    pub title: String,
    pub status: String,
    pub is_completed: bool,
}

/// Strict minimal allowlist projection exposed by `GET /public/tasks/{public_share_id}` and preview (T2.25).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PublicTaskView {
    pub public_share_id: String,
    pub title: String,
    pub status: String,
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_flag_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtasks: Option<Vec<PublicSubtaskView>>,
}

/// Visibility state returned to authenticated workspace writers on `PATCH /tasks/{task_id}/visibility`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskVisibilityState {
    pub task_id: String,
    pub visibility: String,
    pub public_share_id: Option<String>,
    pub public_include_description: bool,
    pub public_include_subtasks: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_view: Option<PublicTaskView>,
}

pub fn parse_actor_type(raw: &str) -> Option<ActorType> {
    match raw {
        "human" => Some(ActorType::Human),
        "agent" => Some(ActorType::Agent),
        "app" => Some(ActorType::App),
        _ => None,
    }
}
