//! Seed system payload schema definitions (T2.8.F).

use crate::domain::services::guardrail::SchemaField;

pub const SYSTEM_SCOPE_ID: &str = "system";

/// Static seed definition for one system schema version 1.
#[derive(Debug, Clone)]
pub struct SeedSchema {
    pub scope_id: &'static str,
    pub schema_name: &'static str,
    pub version: i64,
    pub description: &'static str,
    pub fields: Vec<SchemaField>,
}

fn field(path: &str, field_type: &str, required: bool, description: &str) -> SchemaField {
    SchemaField {
        path: path.to_owned(),
        field_type: field_type.to_owned(),
        required,
        description: Some(description.to_owned()),
    }
}

/// Core system payload schemas (`task_payload`, `schedule_spec`, `goal_payload`, `ai_draft_payload`).
pub fn system_seed_schemas() -> Vec<SeedSchema> {
    vec![
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "task_payload",
            version: 1,
            description: "Task detail body, checklist items, and notes.",
            fields: vec![
                field("description", "string", false, "Task description text"),
                field("checklist", "array", false, "Ordered checklist items"),
                field(
                    "checklist[].id",
                    "string",
                    true,
                    "Checklist item identifier",
                ),
                field("checklist[].title", "string", true, "Checklist item text"),
                field(
                    "checklist[].completed",
                    "boolean",
                    true,
                    "Checklist completion flag",
                ),
                field(
                    "estimate_minutes",
                    "integer",
                    false,
                    "Estimated effort in minutes",
                ),
                field("labels", "array", false, "Optional label strings"),
            ],
        },
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "schedule_spec",
            version: 1,
            description: "Unified flexible schedule rule payload (T2.19).",
            fields: vec![
                field(
                    "mode",
                    "string",
                    true,
                    "none, single, interval, custom_dates, or custom_cycle",
                ),
                field("start_at", "datetime", false, "Anchor timestamp"),
                field("every_n", "integer", false, "Interval step count"),
                field(
                    "unit",
                    "string",
                    false,
                    "day, week, month, semester, or year",
                ),
                field("weekdays", "array", false, "Selected weekday numbers"),
                field(
                    "month_days",
                    "array",
                    false,
                    "Selected day-of-month numbers",
                ),
                field("custom_dates", "array", false, "Explicit ISO date list"),
                field(
                    "cycle_offsets",
                    "array",
                    false,
                    "Variable-gap day offset sequence",
                ),
                field(
                    "advance_mode",
                    "string",
                    false,
                    "calendar or after_completion",
                ),
                field(
                    "repeat_yearly",
                    "boolean",
                    false,
                    "Repeat custom dates each year",
                ),
            ],
        },
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "schedule_spec",
            version: 2,
            description: "Unified flexible schedule rule payload with variable cycle loop state (T2.19).",
            fields: vec![
                field(
                    "mode",
                    "string",
                    true,
                    "none, single, interval, custom_dates, or custom_cycle",
                ),
                field("start_at", "datetime", false, "Anchor timestamp"),
                field("every_n", "integer", false, "Interval step count"),
                field(
                    "unit",
                    "string",
                    false,
                    "day, week, month, semester, or year",
                ),
                field("weekdays", "array", false, "Selected weekday numbers"),
                field(
                    "month_days",
                    "array",
                    false,
                    "Selected day-of-month numbers",
                ),
                field("custom_dates", "array", false, "Explicit ISO date list"),
                field(
                    "cycle_offsets",
                    "array",
                    false,
                    "Variable-gap day offset sequence",
                ),
                field(
                    "advance_mode",
                    "string",
                    false,
                    "calendar or after_completion",
                ),
                field(
                    "repeat_yearly",
                    "boolean",
                    false,
                    "Repeat custom dates each year",
                ),
                field(
                    "loop_mode",
                    "string",
                    false,
                    "restart or hold_last for custom_cycle",
                ),
                field(
                    "cycle_index",
                    "integer",
                    false,
                    "Current 0-based index in cycle_offsets",
                ),
            ],
        },
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "goal_payload",
            version: 1,
            description: "Strategic goal vision, success criteria, and milestones (T2.14).",
            fields: vec![
                field("vision", "string", false, "Long-form goal vision"),
                field(
                    "success_criteria",
                    "string",
                    false,
                    "Measurable outcome criteria",
                ),
                field("milestones", "array", false, "Goal milestone checkpoints"),
                field("milestones[].title", "string", true, "Milestone title"),
                field(
                    "milestones[].target_date",
                    "date",
                    false,
                    "Target completion date",
                ),
                field(
                    "milestones[].completed",
                    "boolean",
                    true,
                    "Milestone completion flag",
                ),
            ],
        },
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "ai_draft_payload",
            version: 1,
            description: "Synchronized AI-extracted task proposal payload (T2.12).",
            fields: vec![
                field("title", "string", true, "Proposed task title"),
                field("description", "string", false, "Proposed task description"),
                field(
                    "suggested_start_date",
                    "date",
                    false,
                    "Suggested start date (YYYY-MM-DD)",
                ),
                field(
                    "suggested_due_date",
                    "date",
                    false,
                    "Suggested due date (YYYY-MM-DD)",
                ),
                field(
                    "source_excerpt",
                    "string",
                    false,
                    "Excerpt from source note",
                ),
                field("confidence", "float", false, "Extraction confidence score"),
                field(
                    "model_id",
                    "string",
                    true,
                    "Explicit Cortex model identifier",
                ),
            ],
        },
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "ai_draft_payload",
            version: 2,
            description: "Multi-item synchronized AI-extracted task proposal payload (T2.12).",
            fields: vec![
                field(
                    "draft_kind",
                    "string",
                    true,
                    "Capability kind (simple_tasks or gated complex mode)",
                ),
                field(
                    "model_id",
                    "string",
                    true,
                    "Explicit Cortex model identifier",
                ),
                field(
                    "source_excerpt",
                    "string",
                    false,
                    "Optional shared excerpt from source note",
                ),
                field("items", "array", true, "Proposed task items"),
                field("items[].title", "string", true, "Proposed task title"),
                field(
                    "items[].description",
                    "string",
                    false,
                    "Proposed task description",
                ),
                field(
                    "items[].suggested_start_date",
                    "date",
                    false,
                    "Suggested start date (YYYY-MM-DD)",
                ),
                field(
                    "items[].suggested_due_date",
                    "date",
                    false,
                    "Suggested due date (YYYY-MM-DD)",
                ),
                field(
                    "items[].source_excerpt",
                    "string",
                    false,
                    "Item-specific excerpt from source note",
                ),
                field(
                    "items[].confidence",
                    "float",
                    false,
                    "Extraction confidence score",
                ),
                field("items[].priority", "integer", false, "Suggested priority"),
                field(
                    "items[].is_important",
                    "boolean",
                    false,
                    "Suggested importance flag",
                ),
            ],
        },
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "ai_draft_payload",
            version: 3,
            description: "Multi-item synchronized AI task proposal payload with 1-level subtasks and closed-catalog links.",
            fields: vec![
                field(
                    "draft_kind",
                    "string",
                    true,
                    "Capability kind (simple_tasks or gated complex mode)",
                ),
                field(
                    "model_id",
                    "string",
                    true,
                    "Explicit Cortex model identifier",
                ),
                field(
                    "source_excerpt",
                    "string",
                    false,
                    "Optional shared excerpt from source note",
                ),
                field("items", "array", true, "Proposed task items"),
                field("items[].title", "string", true, "Proposed task title"),
                field(
                    "items[].description",
                    "string",
                    false,
                    "Proposed task description",
                ),
                field(
                    "items[].suggested_start_date",
                    "date",
                    false,
                    "Suggested start date (YYYY-MM-DD)",
                ),
                field(
                    "items[].suggested_due_date",
                    "date",
                    false,
                    "Suggested due date (YYYY-MM-DD)",
                ),
                field(
                    "items[].source_excerpt",
                    "string",
                    false,
                    "Item-specific excerpt from source note",
                ),
                field(
                    "items[].confidence",
                    "float",
                    false,
                    "Extraction confidence score",
                ),
                field("items[].priority", "integer", false, "Suggested priority"),
                field(
                    "items[].is_important",
                    "boolean",
                    false,
                    "Suggested importance flag",
                ),
                field(
                    "items[].subtasks",
                    "array",
                    false,
                    "Optional 1-level proposed child subtasks",
                ),
                field(
                    "items[].subtasks[].title",
                    "string",
                    true,
                    "Proposed child subtask title",
                ),
                field(
                    "items[].subtasks[].description",
                    "string",
                    false,
                    "Proposed child subtask description",
                ),
                field(
                    "items[].subtasks[].suggested_due_date",
                    "date",
                    false,
                    "Proposed child subtask due date (YYYY-MM-DD)",
                ),
                field(
                    "items[].subtasks[].priority",
                    "integer",
                    false,
                    "Proposed child subtask priority",
                ),
                field(
                    "items[].target_workspace_id",
                    "string",
                    false,
                    "Existing target workspace ID",
                ),
                field(
                    "items[].target_project_id",
                    "string",
                    false,
                    "Existing target project ID",
                ),
                field(
                    "items[].target_list_id",
                    "string",
                    false,
                    "Existing target list ID",
                ),
                field(
                    "items[].target_list_group_id",
                    "string",
                    false,
                    "Existing target list group ID",
                ),
                field(
                    "items[].target_parent_task_id",
                    "string",
                    false,
                    "Existing target parent task ID",
                ),
                field(
                    "items[].role_ids",
                    "array",
                    false,
                    "Existing user role IDs to bind on apply",
                ),
                field(
                    "items[].goal_ids",
                    "array",
                    false,
                    "Existing goal IDs to link on apply",
                ),
                field(
                    "items[].link_confidence",
                    "float",
                    false,
                    "Top semantic entity-linking confidence score",
                ),
                field(
                    "items[].link_reason",
                    "string",
                    false,
                    "Short explanation of closed-catalog match",
                ),
                field(
                    "items[].link_candidates",
                    "array",
                    false,
                    "Top ranked closed-catalog candidates for 1-click UI triage",
                ),
                field(
                    "items[].link_candidates[].entity_type",
                    "string",
                    true,
                    "Entity type (workspace, project, list, list_group, role, goal, parent_task)",
                ),
                field(
                    "items[].link_candidates[].entity_id",
                    "string",
                    true,
                    "Existing canonical entity ID",
                ),
                field(
                    "items[].link_candidates[].label",
                    "string",
                    true,
                    "Display label of existing entity",
                ),
                field(
                    "items[].link_candidates[].breadcrumb",
                    "string",
                    false,
                    "Optional parent path context",
                ),
                field(
                    "items[].link_candidates[].workspace_id",
                    "string",
                    false,
                    "Owning workspace ID when container-scoped",
                ),
                field(
                    "items[].link_candidates[].project_id",
                    "string",
                    false,
                    "Owning project ID when project-scoped",
                ),
                field(
                    "items[].link_candidates[].list_id",
                    "string",
                    false,
                    "Owning list ID when list-scoped",
                ),
                field(
                    "items[].link_candidates[].score",
                    "float",
                    true,
                    "Hybrid semantic + lexical match score (0.0 to 1.0)",
                ),
            ],
        },
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "comment_payload",
            version: 1,
            description: "Structured collaboration comment body and optional mention targets.",
            fields: vec![
                field("body", "string", true, "Comment body text"),
                field("mentions", "array", false, "Optional mentioned actor keys"),
            ],
        },
        SeedSchema {
            scope_id: SYSTEM_SCOPE_ID,
            schema_name: "saved_view_payload",
            version: 1,
            description: "Structured saved view query, sort, and grouping preset (T2.7.D).",
            fields: vec![
                field("filters", "object", false, "Structured task filter rules"),
                field("filters.status", "string", false, "Core status filter"),
                field("filters.project_id", "string", false, "Project filter"),
                field("filters.list_id", "string", false, "List or section filter"),
                field(
                    "filters.workflow_flag_id",
                    "string",
                    false,
                    "Workflow flag filter",
                ),
                field("filters.tag_id", "string", false, "Tag filter"),
                field("filters.cycle_id", "string", false, "Cycle filter"),
                field("filters.milestone_id", "string", false, "Milestone filter"),
                field("filters.horizon", "string", false, "Horizon filter"),
                field("filters.horizon_key", "string", false, "Horizon key filter"),
                field(
                    "filters.task_kind",
                    "string",
                    false,
                    "Task kind (todo or work_item)",
                ),
                field(
                    "filters.is_important",
                    "boolean",
                    false,
                    "Importance filter",
                ),
                field(
                    "filters.assigned_only",
                    "boolean",
                    false,
                    "Only return tasks assigned to the caller",
                ),
                field(
                    "filters.due_before",
                    "date",
                    false,
                    "Upper bound on due_date (YYYY-MM-DD)",
                ),
                field(
                    "filters.due_after",
                    "date",
                    false,
                    "Lower bound on due_date (YYYY-MM-DD)",
                ),
                field(
                    "sort_by",
                    "string",
                    false,
                    "position, due_date, priority, created_at, updated_at, or title",
                ),
                field("sort_order", "string", false, "asc or desc"),
                field(
                    "group_by",
                    "string",
                    false,
                    "Board column grouping field (status or workflow_flag)",
                ),
                field(
                    "date_field",
                    "string",
                    false,
                    "Calendar date field (due_date, start_date, or my_day_date)",
                ),
                field("page_size", "integer", false, "List page size (1 to 100)"),
                field(
                    "include_completed",
                    "boolean",
                    false,
                    "Whether completed and cancelled tasks are included",
                ),
                field(
                    "include_subtasks",
                    "boolean",
                    false,
                    "Whether child subtasks are included",
                ),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::guardrail::check_fields;

    #[test]
    fn all_seed_schemas_pass_guardrail_definition_checks() {
        let seeds = system_seed_schemas();
        assert_eq!(seeds.len(), 8);
        for seed in seeds {
            let errs = check_fields(&seed.fields);
            assert!(
                errs.is_empty(),
                "seed schema {} had errors: {:?}",
                seed.schema_name,
                errs
            );
        }
    }
}
