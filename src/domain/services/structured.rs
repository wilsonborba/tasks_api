//! Domain services for Projects, Sections, Workflow Flags, Tags, and Auto-Versioned Workspace Custom Field Schemas.

use serde_json::json;

use crate::{
    core::error::AppError,
    dal::{
        local::{db::Db, lists as lists_dal, schemas, structured as dal, tasks as tasks_dal},
        remote::redis_cache::CacheStore,
    },
    domain::{
        models::{
            auth::RequestContext,
            structured::{CustomFieldSchema, Project, Section, Tag, WorkflowFlag},
            tasks::TASK_STATUSES,
        },
        services::{
            guardrail::{SchemaField, check_fields},
            policy::AccessAction,
            tasks::invalidate_task_caches,
            workspaces::{load_authorized_workspace, require_admin_or_owner},
        },
    },
};

pub const CUSTOM_FIELDS_SCHEMA_NAME: &str = "work_item_custom_fields";

pub struct CreateProjectInput {
    pub name: String,
    pub key_prefix: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

pub struct UpdateProjectInput {
    pub name: Option<String>,
    pub key_prefix: Option<Option<String>>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

pub struct CreateSectionInput {
    pub name: String,
    pub list_group_id: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

pub struct UpdateSectionInput {
    pub name: Option<String>,
    pub visibility: Option<String>,
    pub position: Option<i64>,
}

pub struct CreateWorkflowFlagInput {
    pub name: String,
    pub bound_status: Option<String>,
    pub position: Option<i64>,
}

pub struct UpdateWorkflowFlagInput {
    pub name: Option<String>,
    pub bound_status: Option<Option<String>>,
    pub position: Option<i64>,
}

fn validate_non_empty(field: &str, raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Validation {
            text: format!("Field '{field}' must not be empty."),
            details: Some(json!({ "field": field })),
        });
    }
    Ok(trimmed.to_owned())
}

fn validate_visibility(raw: &str) -> Result<String, AppError> {
    match raw.trim() {
        "private" | "public" => Ok(raw.trim().to_owned()),
        _ => Err(AppError::Validation {
            text: "Field 'visibility' must be 'private' or 'public'.".into(),
            details: Some(json!({ "field": "visibility" })),
        }),
    }
}

fn normalize_key_prefix(raw: &str) -> Result<String, AppError> {
    let upper = raw.trim().to_ascii_uppercase();
    let valid = (2..=10).contains(&upper.len())
        && upper.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && upper.chars().all(|c| c.is_ascii_alphanumeric());
    if !valid {
        return Err(AppError::Validation {
            text: "Field 'key_prefix' must be 2 to 10 uppercase letters or digits starting with a letter.".into(),
            details: Some(json!({ "field": "key_prefix" })),
        });
    }
    Ok(upper)
}

fn validate_bound_status(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if !TASK_STATUSES.contains(&trimmed) {
        return Err(AppError::Validation {
            text: format!(
                "Field 'bound_status' must be one of: {}.",
                TASK_STATUSES.join(", ")
            ),
            details: Some(json!({ "field": "bound_status" })),
        });
    }
    Ok(trimmed.to_owned())
}

pub fn schema_cache_key(workspace_id: &str) -> String {
    format!("schema:{workspace_id}:{CUSTOM_FIELDS_SCHEMA_NAME}")
}

pub async fn list_projects(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<Project>, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    dal::list_projects(db, workspace_id).await
}

pub async fn get_project(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: &str,
) -> Result<Project, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    dal::get_project(db, workspace_id, project_id)
        .await?
        .ok_or_else(|| AppError::not_found("Project was not found."))
}

pub async fn create_project(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    input: CreateProjectInput,
) -> Result<Project, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let name = validate_non_empty("name", &input.name)?;
    let key_prefix = input
        .key_prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_key_prefix)
        .transpose()?;
    let visibility = match input.visibility.as_deref() {
        Some(v) => validate_visibility(v)?,
        None => "private".to_owned(),
    };
    dal::create_project(
        db,
        workspace_id,
        key_prefix,
        &name,
        &visibility,
        input.position.unwrap_or(0),
    )
    .await
}

pub async fn update_project(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: &str,
    input: UpdateProjectInput,
) -> Result<Project, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = dal::get_project(db, workspace_id, project_id)
        .await?
        .ok_or_else(|| AppError::not_found("Project was not found."))?;
    let name = match input.name {
        Some(n) => validate_non_empty("name", &n)?,
        None => existing.name,
    };
    let key_prefix = match input.key_prefix {
        Some(Some(kp)) => Some(normalize_key_prefix(&kp)?),
        Some(None) => None,
        None => existing.key_prefix,
    };
    let visibility = match input.visibility {
        Some(v) => validate_visibility(&v)?,
        None => existing.visibility,
    };
    dal::update_project(
        db,
        workspace_id,
        project_id,
        key_prefix,
        &name,
        &visibility,
        input.position.unwrap_or(existing.position),
    )
    .await?
    .ok_or_else(|| AppError::not_found("Project was not found."))
}

pub async fn delete_project(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: &str,
) -> Result<(), AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if !dal::delete_project(db, workspace_id, project_id).await? {
        return Err(AppError::not_found("Project was not found."));
    }
    Ok(())
}

pub async fn list_sections(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: &str,
) -> Result<Vec<Section>, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    if dal::get_project(db, workspace_id, project_id)
        .await?
        .is_none()
    {
        return Err(AppError::not_found("Project was not found."));
    }
    dal::list_sections(db, workspace_id, project_id).await
}

pub async fn create_section(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: &str,
    input: CreateSectionInput,
) -> Result<Section, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if dal::get_project(db, workspace_id, project_id)
        .await?
        .is_none()
    {
        return Err(AppError::not_found("Project was not found."));
    }
    if let Some(gid) = input.list_group_id.as_deref()
        && lists_dal::get_list_group(db, workspace_id, gid)
            .await?
            .is_none()
    {
        return Err(AppError::Validation {
            text: "List group does not belong to this workspace.".into(),
            details: Some(json!({ "field": "list_group_id" })),
        });
    }
    let name = validate_non_empty("name", &input.name)?;
    let visibility = match input.visibility.as_deref() {
        Some(v) => validate_visibility(v)?,
        None => "private".to_owned(),
    };
    dal::create_section(
        db,
        workspace_id,
        project_id,
        input.list_group_id,
        &name,
        &visibility,
        input.position.unwrap_or(0),
    )
    .await
}

pub async fn update_section(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: &str,
    section_id: &str,
    input: UpdateSectionInput,
) -> Result<Section, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = dal::get_section(db, workspace_id, project_id, section_id)
        .await?
        .ok_or_else(|| AppError::not_found("Section was not found."))?;
    let name = match input.name {
        Some(n) => validate_non_empty("name", &n)?,
        None => existing.name,
    };
    let visibility = match input.visibility {
        Some(v) => validate_visibility(&v)?,
        None => existing.visibility,
    };
    dal::update_section(
        db,
        workspace_id,
        project_id,
        section_id,
        &name,
        &visibility,
        input.position.unwrap_or(existing.position),
    )
    .await?
    .ok_or_else(|| AppError::not_found("Section was not found."))
}

pub async fn delete_section(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    project_id: &str,
    section_id: &str,
) -> Result<(), AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if !dal::delete_section(db, workspace_id, project_id, section_id).await? {
        return Err(AppError::not_found("Section was not found."));
    }
    Ok(())
}

pub async fn list_workflow_flags(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<WorkflowFlag>, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    dal::list_workflow_flags(db, workspace_id).await
}

pub async fn create_workflow_flag(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    input: CreateWorkflowFlagInput,
) -> Result<WorkflowFlag, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let name = validate_non_empty("name", &input.name)?;
    let bound_status = input
        .bound_status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(validate_bound_status)
        .transpose()?;
    dal::create_workflow_flag(
        db,
        workspace_id,
        &name,
        bound_status,
        input.position.unwrap_or(0),
    )
    .await
}

pub async fn update_workflow_flag(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    flag_id: &str,
    input: UpdateWorkflowFlagInput,
) -> Result<WorkflowFlag, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let existing = dal::get_workflow_flag(db, workspace_id, flag_id)
        .await?
        .ok_or_else(|| AppError::not_found("Workflow flag was not found."))?;
    let name = match input.name {
        Some(n) => validate_non_empty("name", &n)?,
        None => existing.name,
    };
    let bound_status = match input.bound_status {
        Some(Some(s)) => Some(validate_bound_status(&s)?),
        Some(None) => None,
        None => existing.bound_status,
    };
    dal::update_workflow_flag(
        db,
        workspace_id,
        flag_id,
        &name,
        bound_status,
        input.position.unwrap_or(existing.position),
    )
    .await?
    .ok_or_else(|| AppError::not_found("Workflow flag was not found."))
}

pub async fn delete_workflow_flag(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    flag_id: &str,
) -> Result<(), AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if !dal::delete_workflow_flag(db, workspace_id, flag_id).await? {
        return Err(AppError::not_found("Workflow flag was not found."));
    }
    Ok(())
}

pub async fn list_tags(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Vec<Tag>, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    dal::list_tags(db, workspace_id).await
}

pub async fn create_tag(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    name: String,
) -> Result<Tag, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    let name = validate_non_empty("name", &name)?;
    dal::create_tag(db, workspace_id, &name).await
}

pub async fn delete_tag(
    db: &Db,
    ctx: &RequestContext,
    workspace_id: &str,
    tag_id: &str,
) -> Result<(), AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    if !dal::delete_tag(db, workspace_id, tag_id).await? {
        return Err(AppError::not_found("Tag was not found."));
    }
    Ok(())
}

pub async fn list_task_tags(
    db: &Db,
    ctx: &RequestContext,
    task_id: &str,
) -> Result<Vec<Tag>, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Read).await?;
    dal::list_task_tags(db, task_id).await
}

pub async fn attach_task_tag(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    tag_id: Option<String>,
    tag_name: Option<String>,
) -> Result<Tag, AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;

    let tag = match tag_id {
        Some(tid) => dal::get_tag(db, &ws.id, &tid)
            .await?
            .ok_or_else(|| AppError::Validation {
                text: "Tag does not belong to this workspace.".into(),
                details: Some(json!({ "field": "tag_id" })),
            })?,
        None => {
            let name = tag_name.as_deref().ok_or_else(|| AppError::Validation {
                text: "Provide tag_id or name.".into(),
                details: Some(json!({ "field": "tag_id" })),
            })?;
            let name = validate_non_empty("name", name)?;
            match dal::get_tag_by_name(db, &ws.id, &name).await? {
                Some(existing) => existing,
                None => dal::create_tag(db, &ws.id, &name).await?,
            }
        }
    };

    dal::attach_task_tag(db, task_id, &tag.id).await?;
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(tag)
}

pub async fn detach_task_tag(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    task_id: &str,
    tag_id: &str,
) -> Result<(), AppError> {
    let task = tasks_dal::get_task(db, task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task was not found."))?;
    let (ws, _) =
        load_authorized_workspace(db, ctx, &task.workspace_id, AccessAction::Write).await?;
    if !dal::detach_task_tag(db, task_id, tag_id).await? {
        return Err(AppError::not_found("Task tag link was not found."));
    }
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;
    Ok(())
}

pub async fn get_custom_field_schema(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
) -> Result<Option<CustomFieldSchema>, AppError> {
    load_authorized_workspace(db, ctx, workspace_id, AccessAction::Read).await?;
    let key = schema_cache_key(workspace_id);
    if let Some(cache) = cache
        && let Some(cached) = cache.get(&key).await
        && let Ok(parsed) = serde_json::from_str::<CustomFieldSchema>(&cached)
    {
        return Ok(Some(parsed));
    }

    let schema = schemas::get_latest_published(db, workspace_id, CUSTOM_FIELDS_SCHEMA_NAME)
        .await?
        .map(|s| CustomFieldSchema {
            workspace_id: workspace_id.to_owned(),
            schema_name: s.schema_name,
            version: s.version,
            status: s.status,
            description: s.description,
            fields: s.fields,
            published_at: s.published_at,
        });
    if let (Some(cache), Some(s)) = (cache, &schema)
        && let Ok(json_str) = serde_json::to_string(s)
    {
        cache.set(&key, &json_str, 300).await;
    }
    Ok(schema)
}

pub async fn publish_custom_field_schema(
    db: &Db,
    cache: Option<&dyn CacheStore>,
    ctx: &RequestContext,
    workspace_id: &str,
    description: Option<String>,
    fields: Vec<SchemaField>,
) -> Result<CustomFieldSchema, AppError> {
    let (ws, role) = load_authorized_workspace(db, ctx, workspace_id, AccessAction::Write).await?;
    require_admin_or_owner(&ws, ctx, role)?;

    let def_errors = check_fields(&fields);
    if !def_errors.is_empty() {
        return Err(AppError::Validation {
            text: "Custom field schema definition is invalid.".into(),
            details: Some(json!({ "violations": def_errors })),
        });
    }

    let published = schemas::publish_next_version(
        db,
        workspace_id,
        CUSTOM_FIELDS_SCHEMA_NAME,
        description,
        fields,
    )
    .await?;

    if let Some(cache) = cache {
        cache.delete(&schema_cache_key(workspace_id)).await;
    }
    invalidate_task_caches(cache, &ws.id, &ws.owner_app_id).await;

    Ok(CustomFieldSchema {
        workspace_id: workspace_id.to_owned(),
        schema_name: published.schema_name,
        version: published.version,
        status: published.status,
        description: published.description,
        fields: published.fields,
        published_at: published.published_at,
    })
}
