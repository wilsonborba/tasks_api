//! Domain models for Phase 5 planning modules (Cycles, Milestones, Saved Views) and events/webhooks.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::models::{auth::ActorType, tasks::TaskSummary};

pub const CYCLE_STATES: &[&str] = &["planned", "active", "completed"];
pub const MILESTONE_STATES: &[&str] = &["open", "completed", "archived"];
pub const SAVED_VIEW_TYPES: &[&str] = &["list", "board", "calendar", "timeline"];
pub const SAVED_VIEW_SORT_FIELDS: &[&str] = &[
    "position",
    "due_date",
    "priority",
    "created_at",
    "updated_at",
    "title",
];
pub const SAVED_VIEW_SORT_ORDERS: &[&str] = &["asc", "desc"];
pub const SAVED_VIEW_GROUP_FIELDS: &[&str] = &["status", "workflow_flag"];
pub const SAVED_VIEW_DATE_FIELDS: &[&str] = &["due_date", "start_date", "my_day_date"];

/// Task progress rollup shared by Cycles (Sprints) and Milestones (Modules).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanningRollup {
    pub total_tasks: i64,
    pub completed_tasks: i64,
    pub in_progress_tasks: i64,
    pub completion_percent: f64,
}

impl PlanningRollup {
    pub fn compute(total_tasks: i64, completed_tasks: i64, in_progress_tasks: i64) -> Self {
        let completion_percent = if total_tasks <= 0 {
            0.0
        } else {
            ((completed_tasks as f64 / total_tasks as f64) * 10_000.0).round() / 100.0
        };
        Self {
            total_tasks,
            completed_tasks,
            in_progress_tasks,
            completion_percent,
        }
    }
}

/// Sprint / Cycle header with aggregated task rollup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Cycle {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub start_date: String,
    pub end_date: String,
    pub state: String,
    pub rollup: PlanningRollup,
    pub created_at: String,
    pub updated_at: String,
}

/// Module / Milestone header with aggregated task rollup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Milestone {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub target_date: String,
    pub state: String,
    pub rollup: PlanningRollup,
    pub created_at: String,
    pub updated_at: String,
}

/// Saved View relational header (PostgreSQL/SQLite).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedViewHeader {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub name: String,
    pub view_type: String,
    #[serde(skip_serializing)]
    pub couch_doc_id: String,
    pub schema_name: String,
    pub schema_version: i64,
    pub created_by_actor_type: ActorType,
    pub created_by_actor_id: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Saved View header hydrated with its CouchDB `saved_view_payload` preset.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedViewDetail {
    #[serde(flatten)]
    pub header: SavedViewHeader,
    pub spec: Value,
}

/// Typed filter section parsed from validated `saved_view_payload`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedViewFilters {
    pub status: Option<String>,
    pub project_id: Option<String>,
    pub list_id: Option<String>,
    pub workflow_flag_id: Option<String>,
    pub tag_id: Option<String>,
    pub cycle_id: Option<String>,
    pub milestone_id: Option<String>,
    pub horizon: Option<String>,
    pub horizon_key: Option<String>,
    pub task_kind: Option<String>,
    pub is_important: Option<bool>,
    pub assigned_only: Option<bool>,
    pub due_before: Option<String>,
    pub due_after: Option<String>,
}

/// Typed saved view specification stored in CouchDB under `saved_view_payload`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedViewSpec {
    #[serde(default)]
    pub filters: Option<SavedViewFilters>,
    pub sort_by: Option<String>,
    pub sort_order: Option<String>,
    pub group_by: Option<String>,
    pub date_field: Option<String>,
    pub page_size: Option<i64>,
    pub include_completed: Option<bool>,
    pub include_subtasks: Option<bool>,
}

/// One column in an executed `board` saved view.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BoardColumn {
    pub key: String,
    pub label: String,
    pub count: usize,
    pub items: Vec<TaskSummary>,
}

/// One dated bucket in an executed `calendar` saved view.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CalendarBucket {
    pub date: String,
    pub items: Vec<TaskSummary>,
}

/// One dated span item in an executed `timeline` saved view.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimelineItem {
    pub task: TaskSummary,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
}

/// Thin projection payload returned by `GET /workspaces/{workspace_id}/views/{view_id}/execute`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "view_type", rename_all = "snake_case")]
pub enum SavedViewExecution {
    List {
        view_id: String,
        workspace_id: String,
        name: String,
        total_count: usize,
        items: Vec<TaskSummary>,
        next_cursor: Option<String>,
        has_more: bool,
    },
    Board {
        view_id: String,
        workspace_id: String,
        name: String,
        total_count: usize,
        group_by: String,
        columns: Vec<BoardColumn>,
    },
    Calendar {
        view_id: String,
        workspace_id: String,
        name: String,
        total_count: usize,
        date_field: String,
        buckets: Vec<CalendarBucket>,
        undated: Vec<TaskSummary>,
    },
    Timeline {
        view_id: String,
        workspace_id: String,
        name: String,
        total_count: usize,
        items: Vec<TimelineItem>,
        unscheduled: Vec<TaskSummary>,
    },
}

/// Workspace realtime/webhook event envelope.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceEvent {
    pub event_id: String,
    pub workspace_id: String,
    pub event_type: String,
    pub resource_type: String,
    pub resource_id: String,
    pub actor_type: ActorType,
    pub actor_id: String,
    pub on_behalf_of_user_uuid_id: Option<String>,
    pub occurred_at: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

/// Public-safe workspace webhook view (never exposes `signing_secret`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceWebhookView {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub url: String,
    pub events: Vec<String>,
    pub is_active: bool,
    pub created_by_user_uuid_id: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Returned once when a webhook is created so the owner can copy the HMAC signing secret.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatedWorkspaceWebhook {
    pub webhook: WorkspaceWebhookView,
    pub signing_secret: String,
}

/// Internal webhook delivery target containing the signing key (never serialized).
#[derive(Debug, Clone)]
pub struct WebhookTarget {
    pub id: String,
    pub workspace_id: String,
    pub url: String,
    pub signing_secret: String,
}

/// Recorded webhook delivery attempt summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebhookDeliveryRecord {
    pub id: String,
    pub webhook_id: String,
    pub workspace_id: String,
    pub event_id: String,
    pub event_type: String,
    pub attempt_count: i64,
    pub status: String,
    pub response_status: Option<i64>,
    pub error_message: Option<String>,
    pub delivered_at: String,
}
