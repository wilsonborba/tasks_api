use std::{collections::HashMap, sync::Arc};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{logs::STREAM_BUFFER_CAPACITY, settings::Settings},
    dal::{
        local::db::Db,
        remote::{couchdb::MemoryDocumentStore, fsm::MemoryMediaStore, redis_cache::MemoryCache},
    },
    presentation::api::{AppState, router},
};

const USER_A: &str = "11111111-1111-4111-8111-111111111111";
const USER_B: &str = "22222222-2222-4222-8222-222222222222";
const CERT_KEY: &str = "cert-test-key";

struct Harness {
    app: Router,
    db: Arc<Db>,
    docs: Arc<MemoryDocumentStore>,
}

async fn setup() -> Harness {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(MemoryCache::new());
    let media = Arc::new(MemoryMediaStore::new());

    let settings = Settings::from_map(&HashMap::from([(
        "SERVICE_APP_KEYS".into(),
        format!(r#"{{"certifications":"{CERT_KEY}"}}"#),
    )]));
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::with_stores(
        settings,
        logs_tx,
        db.clone(),
        docs.clone(),
        cache,
        media,
    ));

    Harness {
        app: router(state),
        db,
        docs,
    }
}

async fn json_req(
    app: &Router,
    method: &str,
    path: &str,
    user: Option<&str>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(u) = user {
        builder = builder.header("x-uuid", u);
    }
    if let Some(b) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {b}"));
    }
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    (status, json)
}

#[tokio::test]
async fn focus_roles_privacy_and_four_level_inheritance_work() {
    let h = setup().await;

    // User A creates private focus roles; User B creates own role.
    let (st, role_work_json) = json_req(
        &h.app,
        "POST",
        "/roles",
        Some(USER_A),
        None,
        Some(json!({ "name": "Worker", "description": "Engineering focus" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let role_work_id = role_work_json["data"]["role"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, role_proj_json) = json_req(
        &h.app,
        "POST",
        "/roles",
        Some(USER_A),
        None,
        Some(json!({ "name": "Architect" })),
    )
    .await;
    let role_proj_id = role_proj_json["data"]["role"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, role_list_json) = json_req(
        &h.app,
        "POST",
        "/roles",
        Some(USER_A),
        None,
        Some(json!({ "name": "Sprinter" })),
    )
    .await;
    let role_list_id = role_list_json["data"]["role"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, role_task_json) = json_req(
        &h.app,
        "POST",
        "/roles",
        Some(USER_A),
        None,
        Some(json!({ "name": "Sportsman" })),
    )
    .await;
    let role_task_id = role_task_json["data"]["role"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, role_b_json) = json_req(
        &h.app,
        "POST",
        "/roles",
        Some(USER_B),
        None,
        Some(json!({ "name": "Mentor" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let role_b_id = role_b_json["data"]["role"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // User B cannot list, patch, or delete User A's roles, nor bind User A's role.
    let (st, b_roles) = json_req(&h.app, "GET", "/roles", Some(USER_B), None, None).await;
    assert_eq!(st, StatusCode::OK);
    let b_list = b_roles["data"]["roles"].as_array().unwrap();
    assert_eq!(b_list.len(), 1);
    assert_eq!(b_list[0]["name"], "Mentor");

    let (st, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/roles/{role_work_id}"),
        Some(USER_B),
        None,
        Some(json!({ "name": "Hijacked" })),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Create a shared Team workspace with both User A and User B.
    let (st, ws_json) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        Some(USER_A),
        None,
        Some(json!({ "name": "Shared Team", "kind": "team" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ws_id = ws_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/members"),
        Some(USER_A),
        None,
        Some(json!({ "user_uuid_id": USER_B, "member_role": "viewer" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // User B cannot bind User A's role to the shared workspace.
    let (st, _) = json_req(
        &h.app,
        "PUT",
        "/roles/bindings",
        Some(USER_B),
        None,
        Some(json!({
            "target_type": "workspace",
            "target_id": ws_id,
            "user_role_id": role_work_id,
        })),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Create a project row in the shared team workspace + lists + tasks to verify all 4 levels:
    // Workspace -> Project -> List -> Task.
    let project_id = "proj-001";
    sqlx::query("INSERT INTO projects (id, workspace_id, name, visibility) VALUES ($1, $2, 'Core', 'private')")
        .bind(project_id)
        .bind(&ws_id)
        .execute(&h.db.pool)
        .await
        .unwrap();

    let (_, list_a_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/lists"),
        Some(USER_A),
        None,
        Some(json!({ "name": "Sprint List" })),
    )
    .await;
    let list_a_id = list_a_json["data"]["list"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, t_ws_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({ "title": "WS task", "horizon": "week", "horizon_key": "2026-W52" })),
    )
    .await;
    let t_ws_id = t_ws_json["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (_, t_proj_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({ "title": "Proj task", "horizon": "week", "horizon_key": "2026-W52" })),
    )
    .await;
    let t_proj_id = t_proj_json["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    sqlx::query("UPDATE tasks SET project_id = $1 WHERE id = $2")
        .bind(project_id)
        .bind(&t_proj_id)
        .execute(&h.db.pool)
        .await
        .unwrap();

    let (_, t_list_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({
            "title": "List task",
            "list_id": list_a_id,
            "horizon": "week",
            "horizon_key": "2026-W52"
        })),
    )
    .await;
    let t_list_id = t_list_json["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    sqlx::query("UPDATE tasks SET project_id = $1 WHERE id = $2")
        .bind(project_id)
        .bind(&t_list_id)
        .execute(&h.db.pool)
        .await
        .unwrap();

    let (_, t_override_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({
            "title": "Task override",
            "list_id": list_a_id,
            "horizon": "week",
            "horizon_key": "2026-W52"
        })),
    )
    .await;
    let t_override_id = t_override_json["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Unbound personal task (horizon mismatch vs matching horizon for unassigned bucket).
    let (_, personal_ws_list) =
        json_req(&h.app, "GET", "/workspaces", Some(USER_A), None, None).await;
    let personal_ws_id = personal_ws_list["data"]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["kind"] == "personal")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, t_unassigned_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({
            "title": "Unbound week task",
            "horizon": "week",
            "horizon_key": "2026-W52"
        })),
    )
    .await;
    let t_unassigned_id = t_unassigned_json["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let _ = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({
            "title": "Different horizon month task",
            "horizon": "month",
            "horizon_key": "2026-12"
        })),
    )
    .await;

    // Bind User A's 4 roles across Workspace, Project, List, Task.
    for (tt, tid, rid) in [
        ("workspace", ws_id.as_str(), role_work_id.as_str()),
        ("project", project_id, role_proj_id.as_str()),
        ("list", list_a_id.as_str(), role_list_id.as_str()),
        ("task", t_override_id.as_str(), role_task_id.as_str()),
    ] {
        let (st, _) = json_req(
            &h.app,
            "PUT",
            "/roles/bindings",
            Some(USER_A),
            None,
            Some(json!({ "target_type": tt, "target_id": tid, "user_role_id": rid })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    // Bind User B's single role onto the workspace (User B must NOT see User A's bindings).
    let (st, _) = json_req(
        &h.app,
        "PUT",
        "/roles/bindings",
        Some(USER_B),
        None,
        Some(json!({ "target_type": "workspace", "target_id": ws_id, "user_role_id": role_b_id })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Verify User A's planning/by-role for 2026-W52 resolves every level accurately.
    let (st, plan_a) = json_req(
        &h.app,
        "GET",
        "/planning/by-role?horizon=week&horizon_key=2026-W52",
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let buckets_a = plan_a["data"]["buckets"].as_array().unwrap();
    let bucket_tasks = |key: &str| -> Vec<String> {
        buckets_a.iter().find(|b| b["role_key"] == key).unwrap()["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(bucket_tasks(&role_work_id), vec![t_ws_id]);
    assert_eq!(bucket_tasks(&role_proj_id), vec![t_proj_id]);
    assert_eq!(bucket_tasks(&role_list_id), vec![t_list_id]);
    assert_eq!(bucket_tasks(&role_task_id), vec![t_override_id.clone()]);
    assert_eq!(bucket_tasks("unassigned"), vec![t_unassigned_id]);

    // Verify User B only sees User B's own role ("Mentor") with all 4 team tasks under it.
    let (st, plan_b) = json_req(
        &h.app,
        "GET",
        "/planning/by-role?horizon=week&horizon_key=2026-W52",
        Some(USER_B),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let buckets_b = plan_b["data"]["buckets"].as_array().unwrap();
    assert_eq!(buckets_b.len(), 1);
    assert_eq!(buckets_b[0]["role_key"], role_b_id);
    assert_eq!(buckets_b[0]["tasks"].as_array().unwrap().len(), 4);

    // User B cannot see User A's bindings list.
    let (st, b_bindings) =
        json_req(&h.app, "GET", "/roles/bindings", Some(USER_B), None, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b_bindings["data"]["bindings"].as_array().unwrap().len(), 1);

    // Cleanly remove a binding.
    let (st, _) = json_req(
        &h.app,
        "DELETE",
        &format!("/roles/bindings/task/{t_override_id}"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn goals_hierarchy_guardrail_links_privacy_and_progress_rollup_work() {
    let h = setup().await;

    // Role belonging to User A.
    let (_, role_json) = json_req(
        &h.app,
        "POST",
        "/roles",
        Some(USER_A),
        None,
        Some(json!({ "name": "Founder" })),
    )
    .await;
    let role_a_id = role_json["data"]["role"]["id"].as_str().unwrap().to_owned();

    // 1. CouchDB guardrail validation rejects bad goal_payload BEFORE CouchDB write.
    let (st, err_json) = json_req(
        &h.app,
        "POST",
        "/goals",
        Some(USER_A),
        None,
        Some(json!({
            "title": "Invalid vision milestone date",
            "milestones": [{ "title": "M1", "target_date": "not-a-date", "completed": false }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err_json["message"]["code"], "validation_failed");
    assert_eq!(h.docs.len(), 0);

    // 2. Create Personal Top Goal (whole-life, user_role_id = null) with CouchDB vision payload.
    let (st, top_goal_json) = json_req(
        &h.app,
        "POST",
        "/goals",
        Some(USER_A),
        None,
        Some(json!({
            "title": "2027 Platform Vision",
            "horizon": "year",
            "horizon_key": "2027",
            "vision": "Unify tasks across all Asodya apps",
            "success_criteria": "100% phase rollout",
            "milestones": [
                { "title": "Phase 2 API", "target_date": "2027-02-01", "completed": true }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let top_goal_id = top_goal_json["data"]["goal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(top_goal_json["data"]["goal"]["has_body"], true);
    assert_eq!(top_goal_json["data"]["goal"]["schema_name"], "goal_payload");
    assert_eq!(h.docs.len(), 1);

    // User B cannot view User A's personal goal.
    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/goals/{top_goal_id}"),
        Some(USER_B),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 3. Multi-level Sub-Goals under Top Goal + numeric sub-goal + cycle protection.
    let (st, sub_exec_json) = json_req(
        &h.app,
        "POST",
        "/goals",
        Some(USER_A),
        None,
        Some(json!({
            "parent_goal_id": top_goal_id,
            "user_role_id": role_a_id,
            "title": "Execution Sub-Goal",
            "horizon": "quarter",
            "horizon_key": "2027-Q1"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sub_exec_id = sub_exec_json["data"]["goal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, sub_num_json) = json_req(
        &h.app,
        "POST",
        "/goals",
        Some(USER_A),
        None,
        Some(json!({
            "parent_goal_id": top_goal_id,
            "title": "Write 10 Architecture Docs",
            "target_value": 10.0,
            "current_value": 5.0,
            "unit": "docs"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(
        (sub_num_json["data"]["goal"]["progress"]["progress_percent"]
            .as_f64()
            .unwrap()
            - 50.0)
            .abs()
            < 0.01
    );

    // Cycle check: setting top_goal.parent_goal_id = sub_exec_id must fail with 422 goal_cycle.
    let (st, cycle_err) = json_req(
        &h.app,
        "PATCH",
        &format!("/goals/{top_goal_id}"),
        Some(USER_A),
        None,
        Some(json!({ "parent_goal_id": sub_exec_id })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(cycle_err["message"]["code"], "goal_cycle");

    // 4. Create Personal, Team, and App workspaces & tasks, and link them all to `sub_exec_id`.
    let (_, ws_list) = json_req(&h.app, "GET", "/workspaces", Some(USER_A), None, None).await;
    let personal_ws_id = ws_list["data"]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["kind"] == "personal")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, team_ws_json) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        Some(USER_A),
        None,
        Some(json!({ "name": "Team Exec", "kind": "team" })),
    )
    .await;
    let team_ws_id = team_ws_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{team_ws_id}/members"),
        Some(USER_A),
        None,
        Some(json!({ "user_uuid_id": USER_B, "member_role": "viewer" })),
    )
    .await;

    // App workspace owned by `certifications` where USER_A is a member.
    let (st, app_ws_json) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        Some(USER_A),
        Some(CERT_KEY),
        Some(json!({ "name": "Certs App WS", "kind": "app" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let app_ws_id = app_ws_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{app_ws_id}/members"),
        None,
        Some(CERT_KEY),
        Some(json!({ "user_uuid_id": USER_A, "member_role": "member" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (_, t_personal) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{personal_ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({ "title": "Personal completed task", "status": "completed" })),
    )
    .await;
    let t_personal_id = t_personal["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, team_list_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{team_ws_id}/lists"),
        Some(USER_A),
        None,
        Some(json!({ "name": "Team Goal List" })),
    )
    .await;
    let team_list_id = team_list_json["data"]["list"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{team_ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({ "title": "Team open task", "list_id": team_list_id, "status": "todo" })),
    )
    .await;
    let _ = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{team_ws_id}/tasks"),
        Some(USER_A),
        None,
        Some(json!({ "title": "Team done task", "list_id": team_list_id, "status": "completed" })),
    )
    .await;

    let app_proj_id = "cert-proj-1";
    sqlx::query("INSERT INTO projects (id, workspace_id, name, visibility) VALUES ($1, $2, 'Certs Audit', 'private')")
        .bind(app_proj_id)
        .bind(&app_ws_id)
        .execute(&h.db.pool)
        .await
        .unwrap();
    let (_, t_app) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{app_ws_id}/tasks"),
        Some(USER_A),
        Some(CERT_KEY),
        Some(json!({ "title": "App audit task", "status": "completed" })),
    )
    .await;
    let t_app_id = t_app["data"]["task"]["id"].as_str().unwrap().to_owned();
    sqlx::query("UPDATE tasks SET project_id = $1 WHERE id = $2")
        .bind(app_proj_id)
        .bind(&t_app_id)
        .execute(&h.db.pool)
        .await
        .unwrap();

    // Attach 1 personal task + 1 team list (2 tasks) + 1 app project (1 task) = 4 linked tasks (3 completed => 75%).
    for (tt, tid) in [
        ("task", t_personal_id.as_str()),
        ("list", team_list_id.as_str()),
        ("project", app_proj_id),
    ] {
        let (st, _) = json_req(
            &h.app,
            "POST",
            &format!("/goals/{sub_exec_id}/links"),
            Some(USER_A),
            None,
            Some(json!({ "target_type": tt, "target_id": tid })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    // Read Sub-Goal and Top Goal progress rollups:
    // sub_exec_id = 3/4 tasks = 75.0%
    // sub_num_id = 5/10 = 50.0%
    // top_goal_id = average of 2 child goals (75.0 + 50.0) / 2 = 62.5%
    let (st, sub_detail) = json_req(
        &h.app,
        "GET",
        &format!("/goals/{sub_exec_id}"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        sub_detail["data"]["goal"]["progress"]["linked_tasks_total"],
        4
    );
    assert_eq!(
        sub_detail["data"]["goal"]["progress"]["linked_tasks_completed"],
        3
    );
    assert!(
        (sub_detail["data"]["goal"]["progress"]["progress_percent"]
            .as_f64()
            .unwrap()
            - 75.0)
            .abs()
            < 0.01
    );

    let (st, top_detail) = json_req(
        &h.app,
        "GET",
        &format!("/goals/{top_goal_id}"),
        Some(USER_A),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        top_detail["data"]["goal"]["progress"]["child_goals_count"],
        2
    );
    assert!(
        (top_detail["data"]["goal"]["progress"]["progress_percent"]
            .as_f64()
            .unwrap()
            - 62.5)
            .abs()
            < 0.01
    );
    assert_eq!(
        top_detail["data"]["goal"]["vision"],
        "Unify tasks across all Asodya apps"
    );

    // 5. Team-scoped Goal privacy: User A attaches private `user_role_id`; User B (team viewer) sees `user_role_id: null` and cannot write.
    let (st, team_goal_json) = json_req(
        &h.app,
        "POST",
        "/goals",
        Some(USER_A),
        None,
        Some(json!({
            "workspace_id": team_ws_id,
            "user_role_id": role_a_id,
            "title": "Team Goal",
            "vision": "Private role stays hidden from User B"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let team_goal_id = team_goal_json["data"]["goal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(team_goal_json["data"]["goal"]["user_role_id"], role_a_id);

    let (st, team_goal_b) = json_req(
        &h.app,
        "GET",
        &format!("/goals/{team_goal_id}"),
        Some(USER_B),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(team_goal_b["data"]["goal"]["user_role_id"], Value::Null);

    // Cross-app boundary: `certifications` backend cannot link a personal `tasks` task to a team goal owned by `certifications` app.
    let (st, cert_goal_json) = json_req(
        &h.app,
        "POST",
        "/goals",
        Some(USER_A),
        Some(CERT_KEY),
        Some(json!({ "workspace_id": app_ws_id, "title": "Certs App Goal" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let cert_goal_id = cert_goal_json["data"]["goal"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/goals/{cert_goal_id}/links"),
        Some(USER_A),
        Some(CERT_KEY),
        Some(json!({ "target_type": "task", "target_id": t_personal_id })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}
