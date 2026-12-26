//! Domain models for structured Jira/ClickUp workflows: projects, sections, workflow flags, tags, and custom field schemas.

use serde::{Deserialize, Serialize};

use crate::domain::services::guardrail::SchemaField;

/// Structured project inside a workspace with optional unique `key_prefix` (e.g. `CERT`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub workspace_id: String,
    pub key_prefix: Option<String>,
    pub name: String,
    pub visibility: String,
    pub position: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Project section / structured list inside a project (`lists` row with `project_id`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Section {
    pub id: String,
    pub workspace_id: String,
    pub project_id: String,
    pub list_group_id: Option<String>,
    pub name: String,
    pub visibility: String,
    pub position: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Custom workflow flag (separate from `tags`), optionally bound to one of the 5 fixed core statuses.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkflowFlag {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub bound_status: Option<String>,
    pub position: i64,
    pub created_at: String,
}

/// Workspace tag attachable to tasks via `task_tags`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tag {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub created_at: String,
}

/// Published auto-versioned custom field schema for structured `work_item` payloads (T2.8.G).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomFieldSchema {
    pub workspace_id: String,
    pub schema_name: String,
    pub version: i64,
    pub status: String,
    pub description: Option<String>,
    pub fields: Vec<SchemaField>,
    pub published_at: Option<String>,
}
