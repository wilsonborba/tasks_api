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
    core::{logs, settings::Settings},
    dal::{
        local::db::Db,
        remote::{couchdb::MemoryDocumentStore, fsm::MemoryMediaStore, redis_cache::MemoryCache},
    },
    presentation::api::{AppState, router},
};

const USER_A: &str = "11111111-1111-4111-8111-111111111111";
const USER_B: &str = "22222222-2222-4222-8222-222222222222";

struct Harness {
    app: Router,
    db: Arc<Db>,
    settings: Settings,
}

async fn setup() -> Harness {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();
    let docs = Arc::new(MemoryDocumentStore::new());
    let cache = Arc::new(MemoryCache::new());
    let media = Arc::new(MemoryMediaStore::new());

    let settings = Settings::from_map(&HashMap::new());
    let _ = logs::init(&settings);
    let (logs_tx, _) = broadcast::channel(logs::STREAM_BUFFER_CAPACITY);
    let state = Arc::new(AppState::with_stores(
        settings.clone(),
        logs_tx,
        db.clone(),
        docs,
        cache,
        media,
    ));

    Harness {
        app: router(state),
        db,
        settings,
    }
}

async fn json_req(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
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
async fn workspace_agents_token_lifecycle_role_boundaries_and_delegation_work() {
    let h = setup().await;

    // Create Workspace A (owner USER_A) and Workspace B (owner USER_B).
    let (st, ws_a_json) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        &[("x-uuid", USER_A)],
        Some(json!({ "name": "Agent Ops WS", "kind": "team" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ws_a = ws_a_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, ws_b_json) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        &[("x-uuid", USER_B)],
        Some(json!({ "name": "Other Company WS", "kind": "team" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ws_b = ws_b_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Register Agent A (member), Agent B (member), and Viewer Agent (viewer).
    let (st, reg_a) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/agents"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "agent_id": "agent-alpha",
            "name": "Planner Bot",
            "member_role": "member"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let token_a = reg_a["data"]["agent_token"].as_str().unwrap().to_owned();
    assert!(token_a.starts_with("agt_agent-alpha."));

    // Stored token_hash must NEVER equal the plaintext token and logs redactor strips `agt_...`.
    let stored_hash: String = sqlx::query_scalar(
        "SELECT token_hash FROM workspace_agents WHERE agent_id = 'agent-alpha'",
    )
    .fetch_one(&h.db.pool)
    .await
    .unwrap();
    assert_ne!(stored_hash, token_a);
    assert!(stored_hash.contains('$'));
    let redacted =
        logs::Redactor::new(&h.settings).clean(&format!("Authorization: Bearer {token_a}"));
    assert!(!redacted.contains(&token_a));

    let (st, reg_b) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/agents"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "agent_id": "agent-beta",
            "name": "Reviewer Bot",
            "member_role": "member"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let _token_b = reg_b["data"]["agent_token"].as_str().unwrap().to_owned();

    let (st, reg_v) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/agents"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "agent_id": "agent-viewer",
            "name": "Readonly Observer",
            "member_role": "viewer"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let token_v = reg_v["data"]["agent_token"].as_str().unwrap().to_owned();

    // Agent A creates a task in its own name and assigns Agent B.
    let bearer_a = format!("Bearer {token_a}");
    let (st, task_1_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/tasks"),
        &[("authorization", &bearer_a)],
        Some(json!({ "title": "Agent A autonomous task" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let task_1 = task_1_json["data"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(task_1_json["data"]["task"]["actor_type"], "agent");
    assert_eq!(task_1_json["data"]["task"]["actor_id"], "agent-alpha");
    assert_eq!(
        task_1_json["data"]["task"]["on_behalf_of_user_uuid_id"],
        Value::Null
    );

    let (st, assign_b) = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{task_1}/assignees"),
        &[("authorization", &bearer_a)],
        Some(json!({ "actor_type": "agent", "actor_id": "agent-beta" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(assign_b["data"]["assignee"]["actor_type"], "agent");
    assert_eq!(assign_b["data"]["assignee"]["actor_id"], "agent-beta");

    // Agent A creates a task on behalf of USER_A via `x-on-behalf-of-uuid`.
    let (st, task_2_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/tasks"),
        &[
            ("authorization", &bearer_a),
            ("x-on-behalf-of-uuid", USER_A),
        ],
        Some(json!({ "title": "Delegated human task" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(task_2_json["data"]["task"]["actor_type"], "agent");
    assert_eq!(task_2_json["data"]["task"]["actor_id"], "agent-alpha");
    assert_eq!(
        task_2_json["data"]["task"]["on_behalf_of_user_uuid_id"],
        USER_A
    );

    // Role boundaries (403):
    // - Viewer agent can read tasks but cannot write tasks.
    let bearer_v = format!("Bearer {token_v}");
    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_a}/tasks"),
        &[("authorization", &bearer_v)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/tasks"),
        &[("authorization", &bearer_v)],
        Some(json!({ "title": "Viewer denied" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // - Agent A cannot access Workspace B (403) and cannot register/escalate agents (403).
    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_b}/tasks"),
        &[("authorization", &bearer_a)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/agents"),
        &[("authorization", &bearer_a)],
        Some(json!({ "name": "Rogue Sub-Agent", "member_role": "owner" })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Rotate Agent A token -> old token rejected 401, new token accepted.
    let (st, rot_a) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/agents/agent-alpha/rotate"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let token_a2 = rot_a["data"]["agent_token"].as_str().unwrap().to_owned();
    assert_ne!(token_a2, token_a);

    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_a}/tasks"),
        &[("authorization", &bearer_a)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let bearer_a2 = format!("Bearer {token_a2}");
    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_a}/tasks"),
        &[("authorization", &bearer_a2)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Revoke Agent A -> token immediately returns 401 and assigning Agent A is rejected 422.
    let (st, rev_res) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_a}/agents/agent-alpha/revoke"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rev_res["data"]["agent"]["is_revoked"], true);

    let (st, _) = json_req(
        &h.app,
        "GET",
        &format!("/workspaces/{ws_a}/tasks"),
        &[("authorization", &bearer_a2)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{task_1}/assignees"),
        &[("x-uuid", USER_A)],
        Some(json!({ "actor_type": "agent", "actor_id": "agent-alpha" })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn dependencies_comments_activity_log_and_external_links_work() {
    let h = setup().await;

    let (_, ws_json) = json_req(
        &h.app,
        "POST",
        "/workspaces",
        &[("x-uuid", USER_A)],
        Some(json!({ "name": "Collab WS", "kind": "team" })),
    )
    .await;
    let ws_id = ws_json["data"]["workspace"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, reg_a) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/agents"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "agent_id": "collab-bot",
            "name": "Collab Bot",
            "member_role": "member"
        })),
    )
    .await;
    let bearer_bot = format!("Bearer {}", reg_a["data"]["agent_token"].as_str().unwrap());

    let (_, t1_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Root Task" })),
    )
    .await;
    let t1 = t1_json["data"]["task"]["id"].as_str().unwrap().to_owned();

    let (_, t2_json) = json_req(
        &h.app,
        "POST",
        &format!("/workspaces/{ws_id}/tasks"),
        &[("x-uuid", USER_A)],
        Some(json!({ "title": "Blocked Task" })),
    )
    .await;
    let t2 = t2_json["data"]["task"]["id"].as_str().unwrap().to_owned();

    // Dependencies CRUD + self-link 422 + duplicate 409.
    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{t1}/links"),
        &[("x-uuid", USER_A)],
        Some(json!({ "target_task_id": t1, "link_type": "blocks" })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{t1}/links"),
        &[("x-uuid", USER_A)],
        Some(json!({ "target_task_id": t2, "link_type": "blocks" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _) = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{t1}/links"),
        &[("x-uuid", USER_A)],
        Some(json!({ "target_task_id": t2, "link_type": "blocks" })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (st, links_list) = json_req(
        &h.app,
        "GET",
        &format!("/tasks/{t2}/links"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(links_list["data"]["links"].as_array().unwrap().len(), 1);

    // Agent adds comment on behalf of USER_A -> PG + schema-validated CouchDB body.
    let (st, com_json) = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{t1}/comments"),
        &[
            ("authorization", &bearer_bot),
            ("x-on-behalf-of-uuid", USER_A),
        ],
        Some(json!({
            "body": "Checked dependency order for release.",
            "mentions": [USER_A]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let com_id = com_json["data"]["comment"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(com_json["data"]["comment"]["actor_type"], "agent");
    assert_eq!(com_json["data"]["comment"]["actor_id"], "collab-bot");
    assert_eq!(
        com_json["data"]["comment"]["on_behalf_of_user_uuid_id"],
        USER_A
    );
    assert_eq!(
        com_json["data"]["comment"]["schema_name"],
        "comment_payload"
    );

    let (st, _) = json_req(
        &h.app,
        "PATCH",
        &format!("/comments/{com_id}"),
        &[("x-uuid", USER_A)],
        Some(json!({ "body": "Updated review comment" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // External resource link with optional label.
    let (st, ext_json) = json_req(
        &h.app,
        "POST",
        &format!("/tasks/{t1}/external-links"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "source_app": "certifications",
            "resource_type": "study",
            "resource_id": "study-9001",
            "label": "ISO Audit Evidence"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ext_id = ext_json["data"]["external_link"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        ext_json["data"]["external_link"]["label"],
        "ISO Audit Evidence"
    );

    // Activity feed on task and workspace records all mutations with full actor attribution.
    let (st, act_task) = json_req(
        &h.app,
        "GET",
        &format!("/tasks/{t1}/activity"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let events: Vec<&str> = act_task["data"]["activity"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert!(events.contains(&"task_created"));
    assert!(events.contains(&"link_added"));
    assert!(events.contains(&"comment_added"));
    assert!(events.contains(&"comment_updated"));
    assert!(events.contains(&"external_link_added"));

    // Delete external link, comment, and dependency cleanly.
    let (st, _) = json_req(
        &h.app,
        "DELETE",
        &format!("/tasks/{t1}/external-links/{ext_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = json_req(
        &h.app,
        "DELETE",
        &format!("/comments/{com_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = json_req(
        &h.app,
        "DELETE",
        &format!("/tasks/{t1}/links/blocks/{t2}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}
