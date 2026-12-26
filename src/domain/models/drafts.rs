//! Domain models for synchronized `ai_task_drafts` and proposal payloads (T2.12).

use serde::{Deserialize, Serialize};

use crate::domain::models::tasks::TaskDetail;

pub const DRAFT_STATUSES: &[&str] = &["pending_review", "applied", "discarded", "expired"];
pub const SIMPLE_DRAFT_KIND: &str = "simple_tasks";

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
