//! Read-only Plane Slim to Tasks v2 state mapping and idempotent import pipeline (T2.4.B, T2.8.C, T2.9.B).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use crate::{
    core::{error::AppError, utils::normalize_uuid_canonical},
    dal::{
        local::{
            db::Db,
            drafts as drafts_dal,
            plane_export::{ExportedContainer, ExportedIssue, ExportedState, PlaneSlimSnapshot},
            schemas,
            tasks::{self as tasks_dal, NewTaskRow},
            workspaces as ws_dal,
        },
        remote::couchdb::{DocumentStore, save_validated_document},
    },
    domain::models::auth::{Actor, ActorType},
};

pub const ANNOTATIONS_APP_ID: &str = "annotations";
pub const PLANE_SLIM_SOURCE_APP: &str = "plane_slim";
pub const PLANE_SLIM_WORK_ITEM_RESOURCE: &str = "work_item";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportedCounts {
    pub containers: usize,
    pub projects: usize,
    pub states: usize,
    pub issues: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportedCounts {
    pub workspaces_ensured: usize,
    pub memberships_ensured: usize,
    pub lists_ensured: usize,
    pub workflow_flags_ensured: usize,
    pub tasks_created: usize,
    pub tasks_skipped_existing: usize,
    pub descriptions_stored: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MigrationReport {
    pub dry_run: bool,
    pub snapshot_checksum: String,
    pub exported_counts: ExportedCounts,
    pub imported_counts: ImportedCounts,
    pub status_breakdown: BTreeMap<String, usize>,
    pub legacy_source_verified_unmodified: bool,
}

/// Map legacy Plane state group and container state IDs onto the fixed 5 Asodya statuses
/// (`idea`, `todo`, `in_progress`, `completed`, `cancelled`) and optional workflow flag name.
pub fn map_plane_state(
    state: Option<&ExportedState>,
    container: Option<&ExportedContainer>,
    raw_state_id: Option<&str>,
) -> (&'static str, Option<String>) {
    if let (Some(c), Some(sid)) = (container, raw_state_id) {
        if sid == c.completed_state_id {
            return ("completed", None);
        }
        if c.cancelled_state_id.as_deref() == Some(sid) {
            return ("cancelled", None);
        }
        if c.in_progress_state_id.as_deref() == Some(sid) {
            return ("in_progress", None);
        }
        if sid == c.open_state_id {
            return ("todo", None);
        }
    }

    let Some(st) = state else {
        return ("todo", None);
    };

    let status = match st.group.trim().to_ascii_lowercase().as_str() {
        "completed" | "done" => "completed",
        "cancelled" | "canceled" => "cancelled",
        "started" | "in_progress" => "in_progress",
        "backlog" | "triage" | "idea" => "idea",
        _ => "todo",
    };

    let lower_name = st.name.trim().to_ascii_lowercase();
    let is_standard_name = matches!(
        lower_name.as_str(),
        "backlog"
            | "todo"
            | "open"
            | "in progress"
            | "done"
            | "completed"
            | "cancelled"
            | "canceled"
    );
    let workflow_flag = if !st.name.trim().is_empty() && !is_standard_name {
        Some(st.name.trim().to_owned())
    } else {
        None
    };

    (status, workflow_flag)
}

pub fn map_plane_priority(raw: &str) -> i32 {
    match raw.trim().to_ascii_lowercase().as_str() {
        "urgent" => 4,
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

fn deterministic_id(namespace: &str, key: &str) -> String {
    let digest = Sha256::digest(format!("{namespace}:{key}").as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest[..16]);
    b[6] = (b[6] & 0x0f) | 0x50;
    b[8] = (b[8] & 0x3f) | 0x80;
    Uuid::from_bytes(b).hyphenated().to_string()
}

fn normalize_iso_date(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.len() >= 10
        && let Ok(date) = chrono::NaiveDate::parse_from_str(&raw[..10], "%Y-%m-%d")
    {
        return Some(date.format("%Y-%m-%d").to_string());
    }
    None
}

fn strip_html_tags(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut idx = 0usize;
    let mut in_ignored = false;
    let lower = raw.to_ascii_lowercase();
    while idx < raw.len() {
        let ch = raw[idx..].chars().next()?;
        if ch == '<'
            && raw
                .as_bytes()
                .get(idx + 1)
                .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/' || *b == b'!')
            && let Some(rel_end) = raw[idx..].find('>')
        {
            let tag_end = idx + rel_end;
            let tag = &lower[idx..=tag_end];
            if tag.starts_with("<script") || tag.starts_with("<style") {
                in_ignored = true;
            } else if tag.starts_with("</script") || tag.starts_with("</style") {
                in_ignored = false;
            } else if matches!(tag, "</p>" | "<br>" | "<br/>" | "<br />" | "</li>")
                && !out.ends_with('\n')
            {
                out.push('\n');
            }
            idx = tag_end + 1;
            continue;
        }
        if !in_ignored && (!ch.is_control() || ch == '\n' || ch == '\t') {
            out.push(ch);
        }
        idx += ch.len_utf8();
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn extract_description(issue: &ExportedIssue) -> Option<String> {
    if let Some(stripped) = issue
        .description_stripped
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(stripped.to_owned());
    }
    issue.description_html.as_deref().and_then(strip_html_tags)
}

fn topo_order_issues(issues: &[ExportedIssue]) -> Vec<&ExportedIssue> {
    let by_id: HashMap<&str, &ExportedIssue> = issues.iter().map(|i| (i.id.as_str(), i)).collect();
    let mut visited: HashSet<&str> = HashSet::with_capacity(issues.len());
    let mut out: Vec<&ExportedIssue> = Vec::with_capacity(issues.len());

    fn visit<'a>(
        issue: &'a ExportedIssue,
        by_id: &HashMap<&'a str, &'a ExportedIssue>,
        visited: &mut HashSet<&'a str>,
        visiting: &mut HashSet<&'a str>,
        out: &mut Vec<&'a ExportedIssue>,
    ) {
        if visited.contains(issue.id.as_str()) {
            return;
        }
        if !visiting.insert(issue.id.as_str()) {
            return;
        }
        if let Some(pid) = issue.parent_id.as_deref()
            && let Some(parent) = by_id.get(pid)
        {
            visit(parent, by_id, visited, visiting, out);
        }
        visiting.remove(issue.id.as_str());
        if visited.insert(issue.id.as_str()) {
            out.push(issue);
        }
    }

    let mut visiting = HashSet::new();
    for issue in issues {
        visit(issue, &by_id, &mut visited, &mut visiting, &mut out);
    }
    out
}

async fn ensure_owner_annotations_workspace(
    db: &Db,
    owner_user_uuid_id: &str,
) -> Result<(String, bool, bool), AppError> {
    let canonical_owner = normalize_uuid_canonical(owner_user_uuid_id);
    let slug = format!("annotations-{canonical_owner}");
    let ws_id = deterministic_id("plane_ws", &canonical_owner);
    let ins_ws = sqlx::query(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id, \
         allow_tasks_app_writes, allow_public_task_sharing, visibility) \
         VALUES ($1, $2, 'Annotations', 'team', $3, $4, TRUE, TRUE, 'private') \
         ON CONFLICT (slug) DO NOTHING",
    )
    .bind(&ws_id)
    .bind(&slug)
    .bind(ANNOTATIONS_APP_ID)
    .bind(&canonical_owner)
    .execute(&db.pool)
    .await?;

    let actual_ws_id: String = sqlx::query_scalar("SELECT id FROM workspaces WHERE slug = $1")
        .bind(&slug)
        .fetch_one(&db.pool)
        .await?;

    let ins_mem = sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_uuid_id, member_role) \
         VALUES ($1, $2, 'owner') ON CONFLICT (workspace_id, user_uuid_id) DO NOTHING",
    )
    .bind(&actual_ws_id)
    .bind(&canonical_owner)
    .execute(&db.pool)
    .await?;

    Ok((
        actual_ws_id,
        ins_ws.rows_affected() > 0,
        ins_mem.rows_affected() > 0,
    ))
}

async fn ensure_deterministic_list(
    db: &Db,
    workspace_id: &str,
    project_id: &str,
    name: &str,
) -> Result<(String, bool), AppError> {
    let list_id = deterministic_id("plane_list", &format!("{workspace_id}:{project_id}"));
    let clean_name = if name.trim().is_empty() {
        "Tasks"
    } else {
        name.trim()
    };
    let ins = sqlx::query(
        "INSERT INTO lists (id, workspace_id, name, visibility, position) \
         VALUES ($1, $2, $3, 'private', 0) ON CONFLICT (id) DO NOTHING",
    )
    .bind(&list_id)
    .bind(workspace_id)
    .bind(clean_name)
    .execute(&db.pool)
    .await?;
    Ok((list_id, ins.rows_affected() > 0))
}

async fn ensure_workflow_flag(
    db: &Db,
    workspace_id: &str,
    flag_name: &str,
    bound_status: &str,
) -> Result<(String, bool), AppError> {
    let flag_id = deterministic_id("plane_flag", &format!("{workspace_id}:{flag_name}"));
    let ins = sqlx::query(
        "INSERT INTO workflow_flags (id, workspace_id, name, bound_status, position) \
         VALUES ($1, $2, $3, $4, 0) ON CONFLICT (workspace_id, name) DO NOTHING",
    )
    .bind(&flag_id)
    .bind(workspace_id)
    .bind(flag_name)
    .bind(bound_status)
    .execute(&db.pool)
    .await?;
    let actual_id: String =
        sqlx::query_scalar("SELECT id FROM workflow_flags WHERE workspace_id = $1 AND name = $2")
            .bind(workspace_id)
            .bind(flag_name)
            .fetch_one(&db.pool)
            .await?;
    Ok((actual_id, ins.rows_affected() > 0))
}

async fn find_existing_migrated_task(
    db: &Db,
    plane_issue_id: &str,
) -> Result<Option<String>, AppError> {
    let row = sqlx::query(
        "SELECT task_id FROM external_resource_links \
         WHERE source_app = $1 AND resource_type = $2 AND resource_id = $3 LIMIT 1",
    )
    .bind(PLANE_SLIM_SOURCE_APP)
    .bind(PLANE_SLIM_WORK_ITEM_RESOURCE)
    .bind(plane_issue_id)
    .fetch_optional(&db.pool)
    .await?;
    row.map(|r| r.try_get("task_id").map_err(AppError::from))
        .transpose()
}

/// Validate snapshot integrity and execute (or dry-run) idempotent import into Tasks v2 stores.
pub async fn import_plane_snapshot(
    tasks_db: &Db,
    docs: &dyn DocumentStore,
    snapshot: &PlaneSlimSnapshot,
    dry_run: bool,
) -> Result<MigrationReport, AppError> {
    let expected_checksum = PlaneSlimSnapshot::compute_checksum(
        &snapshot.containers,
        &snapshot.projects,
        &snapshot.states,
        &snapshot.issues,
    )?;
    if snapshot.source_checksum != expected_checksum {
        return Err(AppError::Validation {
            text: "Snapshot checksum verification failed.".into(),
            details: Some(json!({
                "expected": expected_checksum,
                "actual": snapshot.source_checksum,
            })),
        });
    }

    let exported_counts = ExportedCounts {
        containers: snapshot.containers.len(),
        projects: snapshot.projects.len(),
        states: snapshot.states.len(),
        issues: snapshot.issues.len(),
    };

    let container_by_project: HashMap<&str, &ExportedContainer> = snapshot
        .containers
        .iter()
        .map(|c| (c.plane_project_id.as_str(), c))
        .collect();
    let state_by_id: HashMap<&str, &ExportedState> =
        snapshot.states.iter().map(|s| (s.id.as_str(), s)).collect();
    let project_name_by_id: HashMap<&str, &str> = snapshot
        .projects
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str()))
        .collect();

    let ordered_issues = topo_order_issues(&snapshot.issues);
    let mut status_breakdown = BTreeMap::new();
    for s in ["idea", "todo", "in_progress", "completed", "cancelled"] {
        status_breakdown.insert(s.to_owned(), 0);
    }

    if dry_run {
        for issue in &ordered_issues {
            let container = container_by_project.get(issue.project_id.as_str()).copied();
            let state = issue
                .state_id
                .as_deref()
                .and_then(|sid| state_by_id.get(sid).copied());
            let (status, _) = map_plane_state(state, container, issue.state_id.as_deref());
            *status_breakdown.entry(status.to_owned()).or_insert(0) += 1;
        }
        return Ok(MigrationReport {
            dry_run: true,
            snapshot_checksum: snapshot.source_checksum.clone(),
            exported_counts,
            imported_counts: ImportedCounts {
                workspaces_ensured: 0,
                memberships_ensured: 0,
                lists_ensured: 0,
                workflow_flags_ensured: 0,
                tasks_created: 0,
                tasks_skipped_existing: 0,
                descriptions_stored: 0,
            },
            status_breakdown,
            legacy_source_verified_unmodified: true,
        });
    }

    if schemas::get_latest_published(tasks_db, "system", "task_payload")
        .await?
        .is_none()
    {
        schemas::seed_system_schemas(tasks_db).await?;
    }

    let mut counts = ImportedCounts {
        workspaces_ensured: 0,
        memberships_ensured: 0,
        lists_ensured: 0,
        workflow_flags_ensured: 0,
        tasks_created: 0,
        tasks_skipped_existing: 0,
        descriptions_stored: 0,
    };

    let mut project_target: HashMap<String, (String, String, Option<String>)> = HashMap::new();
    let mut app_ws_id_cache: Option<String> = None;

    for proj in &snapshot.projects {
        let (ws_id, owner_uuid) = if let Some(c) = container_by_project.get(proj.id.as_str()) {
            let (ws_id, ws_created, mem_created) =
                ensure_owner_annotations_workspace(tasks_db, &c.owner_id).await?;
            if ws_created {
                counts.workspaces_ensured += 1;
            }
            if mem_created {
                counts.memberships_ensured += 1;
            }
            (ws_id, Some(normalize_uuid_canonical(&c.owner_id)))
        } else {
            let ws_id = if let Some(existing) = app_ws_id_cache.as_ref() {
                existing.clone()
            } else {
                let (ws, created) = ws_dal::ensure_app_workspace(
                    tasks_db,
                    ANNOTATIONS_APP_ID,
                    "Annotations",
                    true,
                    true,
                )
                .await?;
                if created {
                    counts.workspaces_ensured += 1;
                }
                app_ws_id_cache = Some(ws.id.clone());
                ws.id
            };
            (ws_id, None)
        };

        let list_name = project_name_by_id
            .get(proj.id.as_str())
            .copied()
            .unwrap_or("Tasks");
        let (list_id, list_created) =
            ensure_deterministic_list(tasks_db, &ws_id, &proj.id, list_name).await?;
        if list_created {
            counts.lists_ensured += 1;
        }
        project_target.insert(proj.id.clone(), (ws_id, list_id, owner_uuid));
    }

    let mut migrated_task_id_by_plane: HashMap<String, String> = HashMap::new();

    for issue in ordered_issues {
        let container = container_by_project.get(issue.project_id.as_str()).copied();
        let state = issue
            .state_id
            .as_deref()
            .and_then(|sid| state_by_id.get(sid).copied());
        let (status, workflow_flag_name) =
            map_plane_state(state, container, issue.state_id.as_deref());
        *status_breakdown.entry(status.to_owned()).or_insert(0) += 1;

        if let Some(existing_task_id) = find_existing_migrated_task(tasks_db, &issue.id).await? {
            migrated_task_id_by_plane.insert(issue.id.clone(), existing_task_id);
            counts.tasks_skipped_existing += 1;
            continue;
        }

        let (ws_id, list_id, owner_uuid) = match project_target.get(&issue.project_id) {
            Some(target) => target.clone(),
            None => {
                let ws_id = if let Some(existing) = app_ws_id_cache.as_ref() {
                    existing.clone()
                } else {
                    let (ws, created) = ws_dal::ensure_app_workspace(
                        tasks_db,
                        ANNOTATIONS_APP_ID,
                        "Annotations",
                        true,
                        true,
                    )
                    .await?;
                    if created {
                        counts.workspaces_ensured += 1;
                    }
                    app_ws_id_cache = Some(ws.id.clone());
                    ws.id
                };
                let (list_id, list_created) =
                    ensure_deterministic_list(tasks_db, &ws_id, &issue.project_id, "Tasks").await?;
                if list_created {
                    counts.lists_ensured += 1;
                }
                (ws_id, list_id, None)
            }
        };

        let workflow_flag_id = if let Some(flag_name) = workflow_flag_name {
            let (fid, flag_created) =
                ensure_workflow_flag(tasks_db, &ws_id, &flag_name, status).await?;
            if flag_created {
                counts.workflow_flags_ensured += 1;
            }
            Some(fid)
        } else {
            None
        };

        let parent_task_id = issue
            .parent_id
            .as_deref()
            .and_then(|pid| migrated_task_id_by_plane.get(pid).cloned());

        let actor = match owner_uuid {
            Some(u) => Actor {
                actor_type: ActorType::Human,
                actor_id: u,
                on_behalf_of_user_uuid_id: None,
            },
            None => Actor {
                actor_type: ActorType::App,
                actor_id: PLANE_SLIM_SOURCE_APP.to_owned(),
                on_behalf_of_user_uuid_id: None,
            },
        };

        let task_id = deterministic_id("plane_issue", &issue.id);
        let clean_title = if issue.name.trim().is_empty() {
            format!("Task {}", issue.sequence_id)
        } else {
            issue.name.trim().to_owned()
        };
        let completed_at = if status == "completed" {
            issue
                .completed_at
                .clone()
                .or_else(|| Some(issue.updated_at.clone()))
        } else {
            None
        };

        let new_row = NewTaskRow {
            id: task_id.clone(),
            workspace_id: ws_id.clone(),
            project_id: None,
            list_id: Some(list_id),
            parent_task_id,
            task_key: None,
            title: clean_title,
            owner_app_id: ANNOTATIONS_APP_ID.to_owned(),
            created_via_app_id: ANNOTATIONS_APP_ID.to_owned(),
            actor,
            task_kind: "todo".to_owned(),
            status: status.to_owned(),
            workflow_flag_id: workflow_flag_id.clone(),
            priority: map_plane_priority(&issue.priority),
            is_important: issue.priority.trim().eq_ignore_ascii_case("urgent"),
            my_day_date: None,
            horizon: None,
            horizon_key: None,
            start_date: normalize_iso_date(issue.start_date.as_deref()),
            due_date: normalize_iso_date(issue.target_date.as_deref()),
            position: issue.sequence_id,
            couch_doc_id: None,
            schema_name: None,
            schema_version: None,
            completed_at,
        };

        if let Some(desc) = extract_description(issue) {
            let doc_id = format!("task:{task_id}:r1");
            let payload = json!({ "description": desc });
            save_validated_document(
                tasks_db,
                docs,
                "system",
                "task_payload",
                &doc_id,
                "task_payload",
                payload,
                move |doc| async move {
                    let row = NewTaskRow {
                        couch_doc_id: Some(doc.id),
                        schema_name: Some(doc.schema_name),
                        schema_version: Some(doc.schema_version),
                        ..new_row
                    };
                    tasks_dal::insert_task(tasks_db, &row).await?;
                    Ok(())
                },
            )
            .await?;
            counts.descriptions_stored += 1;
        } else {
            tasks_dal::insert_task(tasks_db, &new_row).await?;
        }

        if let Some(fid) = workflow_flag_id {
            sqlx::query("UPDATE tasks SET workflow_flag_id = $1 WHERE id = $2")
                .bind(&fid)
                .bind(&task_id)
                .execute(&tasks_db.pool)
                .await?;
        }

        drafts_dal::insert_external_resource_link(
            tasks_db,
            &task_id,
            PLANE_SLIM_SOURCE_APP,
            PLANE_SLIM_WORK_ITEM_RESOURCE,
            &issue.id,
        )
        .await?;

        migrated_task_id_by_plane.insert(issue.id.clone(), task_id);
        counts.tasks_created += 1;
    }

    Ok(MigrationReport {
        dry_run: false,
        snapshot_checksum: snapshot.source_checksum.clone(),
        exported_counts,
        imported_counts: counts,
        status_breakdown,
        legacy_source_verified_unmodified: true,
    })
}
