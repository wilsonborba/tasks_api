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
    dal::local::db::Db,
    presentation::api::{AppState, router, sanitize_logged_path},
};

const USER_A: &str = "11111111-1111-4111-8111-111111111111";
const USER_B: &str = "22222222-2222-4222-8222-222222222222";
const USER_C: &str = "33333333-3333-4333-8333-333333333333";
const USER_D: &str = "44444444-4444-4444-8444-444444444444";
const USER_E: &str = "55555555-5555-4555-8555-555555555555";
const USER_F: &str = "66666666-6666-4666-8666-666666666666";
const USER_G: &str = "77777777-7777-4777-8777-777777777777";

async fn setup_app() -> (Router, broadcast::Sender<String>) {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();

    let settings = Settings::from_map(&HashMap::from([
        (
            "SERVICE_APP_KEYS".into(),
            r#"{"annotations":"fixture-ann-key","certifications":"fixture-cert-key"}"#.into(),
        ),
        ("DATABASE_URL".into(), "sqlite::memory:".into()),
    ]));
    let logs_tx = logs::init(&settings);
    let state = Arc::new(AppState::with_db(settings, logs_tx.clone(), db));
    (router(state), logs_tx)
}

async fn req_json(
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
    let body = match body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 65_536).await.unwrap();
    let json_val: Value = serde_json::from_slice(&bytes).unwrap();
    (status, json_val)
}

#[tokio::test]
async fn personal_workspace_auto_creates_idempotently_with_default_tasks_list() {
    let (app, _) = setup_app().await;

    let (s1, b1) = req_json(&app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    assert_eq!(s1, StatusCode::OK);
    let list1 = b1["data"]["workspaces"].as_array().unwrap();
    assert_eq!(list1.len(), 1);
    assert_eq!(list1[0]["kind"], "personal");
    assert_eq!(list1[0]["owner_app_id"], "tasks");
    assert_eq!(list1[0]["owner_user_uuid_id"], USER_A);
    let ws_id = list1[0]["id"].as_str().unwrap().to_owned();

    // Idempotent second call keeps same workspace ID.
    let (s2, b2) = req_json(&app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    assert_eq!(s2, StatusCode::OK);
    let list2 = b2["data"]["workspaces"].as_array().unwrap();
    assert_eq!(list2.len(), 1);
    assert_eq!(list2[0]["id"], ws_id);

    // Default "Tasks" inbox list exists automatically.
    let (sl, bl) = req_json(
        &app,
        "GET",
        &format!("/workspaces/{ws_id}/lists"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sl, StatusCode::OK);
    let lists = bl["data"]["lists"].as_array().unwrap();
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0]["name"], "Tasks");

    // Personal workspace cannot be deleted.
    let (sd, bd) = req_json(
        &app,
        "DELETE",
        &format!("/workspaces/{ws_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sd, StatusCode::CONFLICT);
    assert_eq!(bd["message"]["code"], "personal_workspace_protected");
}

#[tokio::test]
async fn app_workspace_provisioning_and_cross_app_isolation() {
    let (app, _) = setup_app().await;

    // Trigger personal workspace for USER_A.
    let (_, personal_body) =
        req_json(&app, "GET", "/workspaces", &[("x-uuid", USER_A)], None).await;
    let personal_id = personal_body["data"]["workspaces"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Provision app workspaces for certifications and annotations.
    let (sc, bc) = req_json(
        &app,
        "POST",
        "/workspaces",
        &[("authorization", "Bearer fixture-cert-key")],
        Some(json!({
            "name": "Certifications",
            "kind": "app",
            "allow_tasks_app_writes": false,
            "allow_public_task_sharing": false
        })),
    )
    .await;
    assert_eq!(sc, StatusCode::CREATED);
    assert_eq!(bc["data"]["workspace"]["kind"], "app");
    assert_eq!(bc["data"]["workspace"]["owner_app_id"], "certifications");
    let cert_id = bc["data"]["workspace"]["id"].as_str().unwrap().to_owned();

    // Certifications can also create an app-scoped team workspace.
    let (sct, bct) = req_json(
        &app,
        "POST",
        "/workspaces",
        &[
            ("authorization", "Bearer fixture-cert-key"),
            ("x-uuid", USER_A),
        ],
        Some(json!({ "name": "Cert Team", "kind": "team" })),
    )
    .await;
    assert_eq!(sct, StatusCode::CREATED);
    assert_eq!(bct["data"]["workspace"]["owner_app_id"], "certifications");
    assert_eq!(bct["data"]["workspace"]["kind"], "team");

    let (sa, ba) = req_json(
        &app,
        "POST",
        "/workspaces",
        &[("authorization", "Bearer fixture-ann-key")],
        Some(json!({ "name": "Annotations", "kind": "app" })),
    )
    .await;
    assert_eq!(sa, StatusCode::CREATED);
    let ann_id = ba["data"]["workspace"]["id"].as_str().unwrap().to_owned();

    // Certifications listing sees only certifications workspaces (2), never annotations or personal.
    let (s_list, b_list) = req_json(
        &app,
        "GET",
        "/workspaces",
        &[("authorization", "Bearer fixture-cert-key")],
        None,
    )
    .await;
    assert_eq!(s_list, StatusCode::OK);
    let cert_list = b_list["data"]["workspaces"].as_array().unwrap();
    assert_eq!(cert_list.len(), 2);
    assert!(
        cert_list
            .iter()
            .all(|w| w["owner_app_id"] == "certifications")
    );

    // Certifications blocked from reading/writing annotations or personal workspaces.
    for (method, path) in [
        ("GET", format!("/workspaces/{ann_id}")),
        ("GET", format!("/workspaces/{personal_id}")),
        ("GET", format!("/workspaces/{ann_id}/lists")),
        ("POST", format!("/workspaces/{ann_id}/lists")),
        ("DELETE", format!("/workspaces/{ann_id}")),
    ] {
        let (st, _) = req_json(
            &app,
            method,
            &path,
            &[
                ("authorization", "Bearer fixture-cert-key"),
                ("x-uuid", USER_A),
            ],
            if method == "POST" {
                Some(json!({ "name": "Hijack" }))
            } else {
                None
            },
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "expected 403 on {method} {path}");
    }

    // Certifications can read and create lists inside its own app workspace.
    let (sl, bl) = req_json(
        &app,
        "POST",
        &format!("/workspaces/{cert_id}/lists"),
        &[("authorization", "Bearer fixture-cert-key")],
        Some(json!({ "name": "Exam Prep" })),
    )
    .await;
    assert_eq!(sl, StatusCode::CREATED);
    assert_eq!(bl["data"]["list"]["name"], "Exam Prep");
}

#[tokio::test]
async fn team_workspace_rbac_and_list_group_crud() {
    let (app, _) = setup_app().await;

    // USER_A creates team workspace -> becomes owner with default Tasks list.
    let (sc, bc) = req_json(
        &app,
        "POST",
        "/workspaces",
        &[("x-uuid", USER_A)],
        Some(json!({ "name": "Core Engineering", "kind": "team" })),
    )
    .await;
    assert_eq!(sc, StatusCode::CREATED);
    let ws_id = bc["data"]["workspace"]["id"].as_str().unwrap().to_owned();
    assert_eq!(bc["data"]["workspace"]["owner_app_id"], "tasks");

    // Add USER_B (viewer), USER_C (admin), USER_D (member).
    for (uid, role) in [(USER_B, "viewer"), (USER_C, "admin"), (USER_D, "member")] {
        let (st, _) = req_json(
            &app,
            "POST",
            &format!("/workspaces/{ws_id}/members"),
            &[("x-uuid", USER_A)],
            Some(json!({ "user_uuid_id": uid, "member_role": role })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    // Viewer can read, cannot write lists/groups or workspace settings.
    let (sr, _) = req_json(
        &app,
        "GET",
        &format!("/workspaces/{ws_id}/lists"),
        &[("x-uuid", USER_B)],
        None,
    )
    .await;
    assert_eq!(sr, StatusCode::OK);

    let (sw, _) = req_json(
        &app,
        "POST",
        &format!("/workspaces/{ws_id}/lists"),
        &[("x-uuid", USER_B)],
        Some(json!({ "name": "Blocked Viewer List" })),
    )
    .await;
    assert_eq!(sw, StatusCode::FORBIDDEN);

    // Member cannot change workspace settings or remove an admin/owner.
    let (sm_patch, _) = req_json(
        &app,
        "PATCH",
        &format!("/workspaces/{ws_id}"),
        &[("x-uuid", USER_D)],
        Some(json!({ "name": "Renamed by member" })),
    )
    .await;
    assert_eq!(sm_patch, StatusCode::FORBIDDEN);

    let (sm_del, _) = req_json(
        &app,
        "DELETE",
        &format!("/workspaces/{ws_id}/members/{USER_C}"),
        &[("x-uuid", USER_D)],
        None,
    )
    .await;
    assert_eq!(sm_del, StatusCode::FORBIDDEN);

    // Admin cannot demote/remove owner or delete workspace.
    let (sa_demote, _) = req_json(
        &app,
        "PATCH",
        &format!("/workspaces/{ws_id}/members/{USER_A}"),
        &[("x-uuid", USER_C)],
        Some(json!({ "member_role": "member" })),
    )
    .await;
    assert_eq!(sa_demote, StatusCode::FORBIDDEN);

    let (sa_del_ws, _) = req_json(
        &app,
        "DELETE",
        &format!("/workspaces/{ws_id}"),
        &[("x-uuid", USER_C)],
        None,
    )
    .await;
    assert_eq!(sa_del_ws, StatusCode::FORBIDDEN);

    // Last owner cannot be removed or demoted.
    let (s_last, b_last) = req_json(
        &app,
        "DELETE",
        &format!("/workspaces/{ws_id}/members/{USER_A}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(s_last, StatusCode::CONFLICT);
    assert_eq!(b_last["message"]["code"], "last_owner_protected");

    // Member can create/update/delete list groups and lists.
    let (sg, bg) = req_json(
        &app,
        "POST",
        &format!("/workspaces/{ws_id}/list-groups"),
        &[("x-uuid", USER_D)],
        Some(json!({ "name": "Backend Group", "position": 1 })),
    )
    .await;
    assert_eq!(sg, StatusCode::CREATED);
    let group_id = bg["data"]["list_group"]["id"].as_str().unwrap().to_owned();

    let (sl, bl) = req_json(
        &app,
        "POST",
        &format!("/workspaces/{ws_id}/lists"),
        &[("x-uuid", USER_D)],
        Some(json!({
            "name": "Sprint Backlog",
            "list_group_id": group_id,
            "position": 2
        })),
    )
    .await;
    assert_eq!(sl, StatusCode::CREATED);
    let list_id = bl["data"]["list"]["id"].as_str().unwrap().to_owned();
    assert_eq!(bl["data"]["list"]["list_group_id"], group_id);

    // Detach list_group_id using explicit null and rename.
    let (su, bu) = req_json(
        &app,
        "PATCH",
        &format!("/workspaces/{ws_id}/lists/{list_id}"),
        &[("x-uuid", USER_D)],
        Some(json!({ "name": "Backlog", "list_group_id": null })),
    )
    .await;
    assert_eq!(su, StatusCode::OK);
    assert_eq!(bu["data"]["list"]["name"], "Backlog");
    assert_eq!(bu["data"]["list"]["list_group_id"], Value::Null);

    let (sd_list, _) = req_json(
        &app,
        "DELETE",
        &format!("/workspaces/{ws_id}/lists/{list_id}"),
        &[("x-uuid", USER_D)],
        None,
    )
    .await;
    assert_eq!(sd_list, StatusCode::OK);

    let (sd_group, _) = req_json(
        &app,
        "DELETE",
        &format!("/workspaces/{ws_id}/list-groups/{group_id}"),
        &[("x-uuid", USER_D)],
        None,
    )
    .await;
    assert_eq!(sd_group, StatusCode::OK);
}

#[tokio::test]
async fn invite_links_handle_accept_max_uses_revoke_and_expiry() {
    let (app, _) = setup_app().await;

    let (_, bc) = req_json(
        &app,
        "POST",
        "/workspaces",
        &[("x-uuid", USER_A)],
        Some(json!({ "name": "Invite Team", "kind": "team" })),
    )
    .await;
    let ws_id = bc["data"]["workspace"]["id"].as_str().unwrap().to_owned();

    // Create invite with max_uses = 2.
    let (si, bi) = req_json(
        &app,
        "POST",
        &format!("/workspaces/{ws_id}/invites"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "target_member_role": "member",
            "max_uses": 2
        })),
    )
    .await;
    assert_eq!(si, StatusCode::CREATED);
    let token = bi["data"]["invite_token"].as_str().unwrap().to_owned();
    assert!(!token.is_empty());

    // Listing invites never exposes the plaintext token or token_hash.
    let (sl, bl) = req_json(
        &app,
        "GET",
        &format!("/workspaces/{ws_id}/invites"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sl, StatusCode::OK);
    let listed_text = bl.to_string();
    assert!(!listed_text.contains(&token));
    assert!(bl["data"]["invites"][0].get("token_hash").is_none());

    // Two users accept successfully; third hits max_uses -> invite_exhausted.
    for uid in [USER_E, USER_F] {
        let (sa, ba) = req_json(
            &app,
            "POST",
            &format!("/invites/{token}/accept"),
            &[("x-uuid", uid)],
            None,
        )
        .await;
        assert_eq!(sa, StatusCode::OK);
        assert_eq!(ba["data"]["member"]["member_role"], "member");
        assert_eq!(ba["data"]["workspace"]["id"], ws_id);
    }

    let (sx, bx) = req_json(
        &app,
        "POST",
        &format!("/invites/{token}/accept"),
        &[("x-uuid", USER_G)],
        None,
    )
    .await;
    assert_eq!(sx, StatusCode::CONFLICT);
    assert_eq!(bx["message"]["code"], "invite_exhausted");

    // Revoked invite cannot be accepted.
    let (_, b_rev) = req_json(
        &app,
        "POST",
        &format!("/workspaces/{ws_id}/invites"),
        &[("x-uuid", USER_A)],
        Some(json!({ "target_member_role": "viewer" })),
    )
    .await;
    let rev_id = b_rev["data"]["invite"]["id"].as_str().unwrap().to_owned();
    let rev_token = b_rev["data"]["invite_token"].as_str().unwrap().to_owned();

    let (sd, _) = req_json(
        &app,
        "DELETE",
        &format!("/workspaces/{ws_id}/invites/{rev_id}"),
        &[("x-uuid", USER_A)],
        None,
    )
    .await;
    assert_eq!(sd, StatusCode::OK);

    let (sa_rev, ba_rev) = req_json(
        &app,
        "POST",
        &format!("/invites/{rev_token}/accept"),
        &[("x-uuid", USER_G)],
        None,
    )
    .await;
    assert_eq!(sa_rev, StatusCode::CONFLICT);
    assert_eq!(ba_rev["message"]["code"], "invite_revoked");

    // Expired invite cannot be accepted.
    let (_, b_exp) = req_json(
        &app,
        "POST",
        &format!("/workspaces/{ws_id}/invites"),
        &[("x-uuid", USER_A)],
        Some(json!({
            "target_member_role": "viewer",
            "expires_at": "2020-01-01T00:00:00Z"
        })),
    )
    .await;
    let exp_token = b_exp["data"]["invite_token"].as_str().unwrap().to_owned();
    let (sa_exp, ba_exp) = req_json(
        &app,
        "POST",
        &format!("/invites/{exp_token}/accept"),
        &[("x-uuid", USER_G)],
        None,
    )
    .await;
    assert_eq!(sa_exp, StatusCode::CONFLICT);
    assert_eq!(ba_exp["message"]["code"], "invite_expired");
}

#[tokio::test]
async fn invite_accept_enforces_cross_app_isolation_and_redacts_token_from_logs() {
    let (app, logs_tx) = setup_app().await;
    let mut logs_rx = logs_tx.subscribe();

    // Annotations creates an app-scoped team workspace and invite.
    let (sc, bc) = req_json(
        &app,
        "POST",
        "/workspaces",
        &[
            ("authorization", "Bearer fixture-ann-key"),
            ("x-uuid", USER_A),
        ],
        Some(json!({ "name": "Annotations Team", "kind": "team" })),
    )
    .await;
    assert_eq!(sc, StatusCode::CREATED);
    let ann_ws_id = bc["data"]["workspace"]["id"].as_str().unwrap().to_owned();

    let (si, bi) = req_json(
        &app,
        "POST",
        &format!("/workspaces/{ann_ws_id}/invites"),
        &[
            ("authorization", "Bearer fixture-ann-key"),
            ("x-uuid", USER_A),
        ],
        Some(json!({ "target_member_role": "member", "max_uses": 1 })),
    )
    .await;
    assert_eq!(si, StatusCode::CREATED);
    let ann_token = bi["data"]["invite_token"].as_str().unwrap().to_owned();

    // Certifications cannot redeem an invite belonging to an Annotations workspace.
    let (sc_bad, _) = req_json(
        &app,
        "POST",
        &format!("/invites/{ann_token}/accept"),
        &[
            ("authorization", "Bearer fixture-cert-key"),
            ("x-uuid", USER_G),
        ],
        None,
    )
    .await;
    assert_eq!(sc_bad, StatusCode::FORBIDDEN);

    // Invite use_count remained 0, so Annotations can still redeem it once.
    assert_eq!(
        sanitize_logged_path(&format!("/invites/{ann_token}/accept")),
        "/invites/[redacted]/accept"
    );

    let (sa_ok, ba_ok) = req_json(
        &app,
        "POST",
        &format!("/invites/{ann_token}/accept"),
        &[
            ("authorization", "Bearer fixture-ann-key"),
            ("x-uuid", USER_G),
        ],
        None,
    )
    .await;
    assert_eq!(sa_ok, StatusCode::OK);
    assert_eq!(ba_ok["data"]["workspace"]["id"], ann_ws_id);

    let mut logged_lines = Vec::new();
    while let Ok(line) = logs_rx.try_recv() {
        logged_lines.push(line);
    }
    let joined = logged_lines.join("\n");
    assert!(
        joined.contains("/invites/[redacted]/accept"),
        "expected redacted path in logs, got: {joined}"
    );
    assert!(
        !joined.contains(&ann_token),
        "raw invite token leaked into logs: {joined}"
    );
}

#[tokio::test]
async fn uuid_matching_is_hyphen_insensitive_across_dal_and_http() {
    let db = Arc::new(Db::connect("sqlite::memory:").unwrap());
    db.apply_sqlite_test_migrations().await.unwrap();

    let unhyphenated = "aaaaaaaa111142228333444444444444";
    let hyphenated = "aaaaaaaa-1111-4222-8333-444444444444";

    // Seed a legacy workspace and membership stored WITHOUT hyphens.
    sqlx::query(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id, \
         allow_tasks_app_writes, allow_public_task_sharing, visibility) \
         VALUES ('ws-legacy-anno', 'annotations-legacy', 'Annotations', 'team', 'annotations', $1, TRUE, TRUE, 'private')",
    )
    .bind(unhyphenated)
    .execute(&db.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_uuid_id, member_role) \
         VALUES ('ws-legacy-anno', $1, 'owner')",
    )
    .bind(unhyphenated)
    .execute(&db.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO tasks (id, workspace_id, title, owner_app_id, created_via_app_id, actor_type, actor_id, task_kind, status) \
         VALUES ('t-legacy-1', 'ws-legacy-anno', 'Legacy unhyphenated owner task', 'annotations', 'annotations', 'human', $1, 'todo', 'todo')",
    )
    .bind(unhyphenated)
    .execute(&db.pool)
    .await
    .unwrap();

    // Seed a team workspace stored WITH hyphens.
    sqlx::query(
        "INSERT INTO workspaces (id, slug, name, kind, owner_app_id, owner_user_uuid_id, \
         allow_tasks_app_writes, allow_public_task_sharing, visibility) \
         VALUES ('ws-hyphen-team', 'team-hyphen', 'Hyphen Team', 'team', 'tasks', $1, TRUE, TRUE, 'private')",
    )
    .bind(hyphenated)
    .execute(&db.pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_uuid_id, member_role) \
         VALUES ('ws-hyphen-team', $1, 'owner')",
    )
    .bind(hyphenated)
    .execute(&db.pool)
    .await
    .unwrap();

    // DAL list_for_user finds both workspaces whether queried hyphenated or unhyphenated.
    let via_hyphen = tasks_api::dal::local::workspaces::list_for_user(&db, hyphenated)
        .await
        .unwrap();
    let via_unhyphen = tasks_api::dal::local::workspaces::list_for_user(&db, unhyphenated)
        .await
        .unwrap();
    assert_eq!(via_hyphen.len(), 2);
    assert_eq!(via_unhyphen.len(), 2);

    let settings = Settings::from_map(&HashMap::from([(
        "DATABASE_URL".into(),
        "sqlite::memory:".into(),
    )]));
    let logs_tx = logs::init(&settings);
    let state = Arc::new(AppState::with_db(settings, logs_tx, db));
    let app = router(state);

    // Querying GET /workspaces and GET /tasks with hyphenated X-UUID resolves unhyphenated rows.
    let (sw_h, bw_h) = req_json(&app, "GET", "/workspaces", &[("x-uuid", hyphenated)], None).await;
    assert_eq!(sw_h, StatusCode::OK);
    let ws_ids_h: Vec<&str> = bw_h["data"]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap())
        .collect();
    assert!(ws_ids_h.contains(&"ws-legacy-anno"));
    assert!(ws_ids_h.contains(&"ws-hyphen-team"));

    let (sw_u, bw_u) =
        req_json(&app, "GET", "/workspaces", &[("x-uuid", unhyphenated)], None).await;
    assert_eq!(sw_u, StatusCode::OK);
    let ws_ids_u: Vec<&str> = bw_u["data"]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap())
        .collect();
    assert!(ws_ids_u.contains(&"ws-legacy-anno"));
    assert!(ws_ids_u.contains(&"ws-hyphen-team"));

    let (sg, _) = req_json(
        &app,
        "GET",
        "/workspaces/ws-legacy-anno",
        &[("x-uuid", hyphenated)],
        None,
    )
    .await;
    assert_eq!(sg, StatusCode::OK);

    let (st, bt) = req_json(&app, "GET", "/tasks", &[("x-uuid", hyphenated)], None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bt["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        bt["data"]["items"][0]["title"],
        "Legacy unhyphenated owner task"
    );
}

#[tokio::test]
async fn app_owner_team_workspace_creation_is_idempotent_across_uuid_formats() {
    let (app, _logs_tx) = setup_app().await;
    let hyphenless = "2117f5d504ce4d75ab516f313b81bdda";
    let hyphenated = "2117f5d5-04ce-4d75-ab51-6f313b81bdda";

    let (s1, b1) = req_json(
        &app,
        "POST",
        "/workspaces",
        &[
            ("authorization", "Bearer fixture-ann-key"),
            ("x-uuid", hyphenless),
        ],
        Some(json!({ "name": "Annotations", "kind": "team" })),
    )
    .await;
    assert_eq!(s1, StatusCode::CREATED, "{b1}");
    let ws_id = b1["data"]["workspace"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        b1["data"]["workspace"]["slug"],
        format!("annotations-{hyphenless}")
    );

    // Repeating with hyphenated or hyphenless X-UUID returns the existing workspace (200 OK).
    for uuid_variant in [hyphenless, hyphenated] {
        let (s2, b2) = req_json(
            &app,
            "POST",
            "/workspaces",
            &[
                ("authorization", "Bearer fixture-ann-key"),
                ("x-uuid", uuid_variant),
            ],
            Some(json!({ "name": "Annotations", "kind": "team" })),
        )
        .await;
        assert_eq!(s2, StatusCode::OK, "{b2}");
        assert_eq!(b2["data"]["workspace"]["id"], ws_id);
    }

    let (sl, bl) = req_json(&app, "GET", "/workspaces", &[("x-uuid", hyphenated)], None).await;
    assert_eq!(sl, StatusCode::OK);
    let ann_count = bl["data"]["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["owner_app_id"] == "annotations")
        .count();
    assert_eq!(ann_count, 1);
}
