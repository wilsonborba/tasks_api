use std::{collections::HashMap, sync::Arc};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::State,
    http::{Request, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tower::ServiceExt;

use tasks_api::{
    core::{
        error::AppError, logs::STREAM_BUFFER_CAPACITY, response::json_envelope, settings::Settings,
    },
    dal::default_store_hooks,
    domain::{
        models::auth::{
            AgentAuthFuture, AgentAuthenticator, AuthenticatedAgent, WorkspaceMemberRole,
        },
        services::policy::{
            AccessAction, WorkspaceKind, WorkspacePolicyTarget, authorize_workspace_access,
            task_provenance,
        },
    },
    presentation::api::{AppState, auth::AuthContext, request_log},
};

struct StubAgentAuth;

impl AgentAuthenticator for StubAgentAuth {
    fn authenticate(&self, token: &str) -> AgentAuthFuture<'_> {
        let token = token.to_owned();
        Box::pin(async move {
            if token == "fixture-agent-token" {
                Ok(Some(AuthenticatedAgent {
                    agent_id: "agent-0001".into(),
                    workspace_id: "ws-team-1".into(),
                    member_role: WorkspaceMemberRole::Member,
                }))
            } else {
                Ok(None)
            }
        })
    }
}

fn test_settings() -> Settings {
    Settings::from_map(&HashMap::from([
        (
            "SERVICE_APP_KEYS".into(),
            r#"{"annotations":"fixture-ann-secret","certifications":"fixture-cert-secret"}"#.into(),
        ),
        (
            "DATABASE_URL".into(),
            "postgres://tasks_user:fixture-db@127.0.0.1:5432/tasks_db".into(),
        ),
    ]))
}

fn test_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/whoami", get(whoami_handler))
        .route("/workspaces/{target}/read", get(read_workspace_handler))
        .route("/workspaces/{target}/tasks", post(create_task_handler))
        .layer(axum::middleware::from_fn(request_log))
        .with_state(state)
}

async fn whoami_handler(AuthContext(ctx): AuthContext) -> Response {
    json_envelope(
        StatusCode::OK,
        "identity_resolved",
        "Request identity resolved.",
        None,
        json!({
            "caller_app_id": ctx.caller_app_id,
            "user_uuid_id": ctx.user_uuid_id,
            "actor": ctx.actor,
            "attribution_key": ctx.attribution_key(),
            "is_pure_a2a": ctx.is_pure_a2a(),
            "agent_workspace_id": ctx.agent_workspace_id,
            "agent_member_role": ctx.agent_member_role,
        }),
    )
}

fn target_workspace(name: &str) -> WorkspacePolicyTarget {
    match name {
        "annotations" => WorkspacePolicyTarget {
            workspace_id: "ws-ann".into(),
            kind: WorkspaceKind::App,
            owner_user_uuid_id: None,
            owner_app_id: "annotations".into(),
            allow_tasks_app_writes: true,
            user_member_role: Some(WorkspaceMemberRole::Member),
        },
        "certifications-ro" => WorkspacePolicyTarget {
            workspace_id: "ws-cert-ro".into(),
            kind: WorkspaceKind::App,
            owner_user_uuid_id: None,
            owner_app_id: "certifications".into(),
            allow_tasks_app_writes: false,
            user_member_role: Some(WorkspaceMemberRole::Member),
        },
        "certifications-rw" => WorkspacePolicyTarget {
            workspace_id: "ws-cert-rw".into(),
            kind: WorkspaceKind::App,
            owner_user_uuid_id: None,
            owner_app_id: "certifications".into(),
            allow_tasks_app_writes: true,
            user_member_role: Some(WorkspaceMemberRole::Member),
        },
        "certifications-team" => WorkspacePolicyTarget {
            workspace_id: "ws-cert-team".into(),
            kind: WorkspaceKind::Team,
            owner_user_uuid_id: None,
            owner_app_id: "certifications".into(),
            allow_tasks_app_writes: true,
            user_member_role: Some(WorkspaceMemberRole::Member),
        },
        "team-viewer" => WorkspacePolicyTarget {
            workspace_id: "ws-team-viewer".into(),
            kind: WorkspaceKind::Team,
            owner_user_uuid_id: None,
            owner_app_id: "tasks".into(),
            allow_tasks_app_writes: false,
            user_member_role: Some(WorkspaceMemberRole::Viewer),
        },
        "personal" => WorkspacePolicyTarget {
            workspace_id: "ws-personal".into(),
            kind: WorkspaceKind::Personal,
            owner_user_uuid_id: Some("550e8400-e29b-41d4-a716-446655440000".into()),
            owner_app_id: "tasks".into(),
            allow_tasks_app_writes: false,
            user_member_role: None,
        },
        _ => WorkspacePolicyTarget {
            workspace_id: "ws-team-1".into(),
            kind: WorkspaceKind::Team,
            owner_user_uuid_id: None,
            owner_app_id: "tasks".into(),
            allow_tasks_app_writes: false,
            user_member_role: Some(WorkspaceMemberRole::Member),
        },
    }
}

async fn read_workspace_handler(
    AuthContext(ctx): AuthContext,
    axum::extract::Path(target): axum::extract::Path<String>,
    State(_state): State<Arc<AppState>>,
) -> Result<Response, AppError> {
    let ws = target_workspace(&target);
    authorize_workspace_access(&ctx, &ws, AccessAction::Read)?;
    Ok(json_envelope(
        StatusCode::OK,
        "workspace_allowed",
        "Workspace read allowed.",
        None,
        json!({"workspace_id": ws.workspace_id}),
    ))
}

async fn create_task_handler(
    AuthContext(ctx): AuthContext,
    axum::extract::Path(target): axum::extract::Path<String>,
) -> Result<Response, AppError> {
    let ws = target_workspace(&target);
    let prov = task_provenance(&ctx, &ws)?;
    Ok(json_envelope(
        StatusCode::CREATED,
        "task_provenance_verified",
        "Task creation authorized.",
        None,
        json!({
            "owner_app_id": prov.owner_app_id,
            "created_via_app_id": prov.created_via_app_id,
        }),
    ))
}

fn build_state() -> Arc<AppState> {
    let settings = test_settings();
    let (logs_tx, _) = broadcast::channel(STREAM_BUFFER_CAPACITY);
    let hooks = default_store_hooks(&settings);
    Arc::new(AppState::with_hooks_and_agent_auth(
        settings,
        logs_tx,
        hooks,
        Arc::new(StubAgentAuth),
    ))
}

#[tokio::test]
async fn gateway_human_x_uuid_valid_missing_and_malformed() {
    let app = test_router(build_state());

    // Valid x-uuid
    let ok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/whoami")
                .header("x-uuid", "550E8400-E29B-41D4-A716-446655440000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_json: Value =
        serde_json::from_slice(&to_bytes(ok_resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(ok_json["data"]["caller_app_id"], "tasks");
    assert_eq!(
        ok_json["data"]["user_uuid_id"],
        "550e8400-e29b-41d4-a716-446655440000"
    );
    assert_eq!(ok_json["data"]["actor"]["actor_type"], "human");
    assert_eq!(
        ok_json["data"]["actor"]["actor_id"],
        "550e8400-e29b-41d4-a716-446655440000"
    );
    assert_eq!(ok_json["data"]["is_pure_a2a"], false);

    // Missing x-uuid -> 401 Option 2
    let missing_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/whoami")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_resp.status(), StatusCode::UNAUTHORIZED);
    let missing_json: Value =
        serde_json::from_slice(&to_bytes(missing_resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(missing_json["message"]["code"], "unauthorized");
    assert_eq!(missing_json["data"], Value::Null);

    // Malformed x-uuid -> 401 Option 2
    let bad_resp = app
        .oneshot(
            Request::builder()
                .uri("/whoami")
                .header("x-uuid", "not-a-uuid")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);
    let bad_json: Value =
        serde_json::from_slice(&to_bytes(bad_resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(bad_json["message"]["code"], "unauthorized");
    assert_eq!(bad_json["data"], Value::Null);
}

#[tokio::test]
async fn lan_app_bearer_keys_handle_pure_a2a_forwarded_user_and_invalid_tokens() {
    let app = test_router(build_state());

    // Pure A2A without x-uuid
    let a2a_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/whoami")
                .header(header::AUTHORIZATION, "Bearer fixture-ann-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(a2a_resp.status(), StatusCode::OK);
    let a2a_json: Value =
        serde_json::from_slice(&to_bytes(a2a_resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(a2a_json["data"]["caller_app_id"], "annotations");
    assert_eq!(a2a_json["data"]["user_uuid_id"], Value::Null);
    assert_eq!(a2a_json["data"]["actor"]["actor_type"], "app");
    assert_eq!(a2a_json["data"]["actor"]["actor_id"], "annotations");
    assert_eq!(a2a_json["data"]["attribution_key"], "app:annotations");
    assert_eq!(a2a_json["data"]["is_pure_a2a"], true);

    // App + forwarded x-uuid
    let delegated_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/whoami")
                .header(header::AUTHORIZATION, "Bearer fixture-cert-secret")
                .header("x-uuid", "550e8400-e29b-41d4-a716-446655440000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(delegated_resp.status(), StatusCode::OK);
    let delegated_json: Value =
        serde_json::from_slice(&to_bytes(delegated_resp.into_body(), 16_384).await.unwrap())
            .unwrap();
    assert_eq!(delegated_json["data"]["caller_app_id"], "certifications");
    assert_eq!(
        delegated_json["data"]["user_uuid_id"],
        "550e8400-e29b-41d4-a716-446655440000"
    );
    assert_eq!(delegated_json["data"]["actor"]["actor_type"], "human");
    assert_eq!(delegated_json["data"]["is_pure_a2a"], false);

    // Invalid bearer token -> 401 without leaking any configured secret
    let invalid_resp = app
        .oneshot(
            Request::builder()
                .uri("/whoami")
                .header(header::AUTHORIZATION, "Bearer wrong-key")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid_resp.status(), StatusCode::UNAUTHORIZED);
    let invalid_body = to_bytes(invalid_resp.into_body(), 16_384).await.unwrap();
    let invalid_text = String::from_utf8_lossy(&invalid_body);
    assert!(!invalid_text.contains("fixture-ann-secret"));
    assert!(!invalid_text.contains("fixture-cert-secret"));
    let invalid_json: Value = serde_json::from_slice(&invalid_body).unwrap();
    assert_eq!(invalid_json["message"]["code"], "unauthorized");
    assert_eq!(invalid_json["data"], Value::Null);
}

#[tokio::test]
async fn workspace_agent_hook_resolves_agent_actor_and_delegation() {
    let app = test_router(build_state());

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/whoami")
                .header(header::AUTHORIZATION, "Bearer fixture-agent-token")
                .header(
                    "x-on-behalf-of-uuid",
                    "550e8400-e29b-41d4-a716-446655440000",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&to_bytes(resp.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(body["data"]["actor"]["actor_type"], "agent");
    assert_eq!(body["data"]["actor"]["actor_id"], "agent-0001");
    assert_eq!(
        body["data"]["actor"]["on_behalf_of_user_uuid_id"],
        "550e8400-e29b-41d4-a716-446655440000"
    );
    assert_eq!(body["data"]["agent_workspace_id"], "ws-team-1");
    assert_eq!(body["data"]["agent_member_role"], "member");
}

#[tokio::test]
async fn cross_app_isolation_and_tasks_unified_access_policy() {
    let app = test_router(build_state());

    // certifications blocked from reading or writing annotations or personal workspaces
    for (method, path) in [
        ("GET", "/workspaces/annotations/read"),
        ("POST", "/workspaces/annotations/tasks"),
        ("GET", "/workspaces/personal/read"),
        ("POST", "/workspaces/personal/tasks"),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::AUTHORIZATION, "Bearer fixture-cert-secret")
                    .header("x-uuid", "550e8400-e29b-41d4-a716-446655440000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "expected 403 for {method} {path}"
        );
        let body: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 16_384).await.unwrap()).unwrap();
        assert_eq!(body["message"]["code"], "forbidden");
    }

    // certifications allowed on its own app and app-scoped team workspaces
    let cert_own = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/workspaces/certifications-ro/tasks")
                .header(header::AUTHORIZATION, "Bearer fixture-cert-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cert_own.status(), StatusCode::CREATED);
    let cert_json: Value =
        serde_json::from_slice(&to_bytes(cert_own.into_body(), 16_384).await.unwrap()).unwrap();
    assert_eq!(cert_json["data"]["owner_app_id"], "certifications");
    assert_eq!(cert_json["data"]["created_via_app_id"], "certifications");

    let cert_team_own = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/workspaces/certifications-team/tasks")
                .header(header::AUTHORIZATION, "Bearer fixture-cert-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cert_team_own.status(), StatusCode::CREATED);
    let cert_team_json: Value =
        serde_json::from_slice(&to_bytes(cert_team_own.into_body(), 16_384).await.unwrap())
            .unwrap();
    assert_eq!(cert_team_json["data"]["owner_app_id"], "certifications");
    assert_eq!(
        cert_team_json["data"]["created_via_app_id"],
        "certifications"
    );

    // Human viewer on a team workspace can read but is rejected on write with 403
    let viewer_read = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/workspaces/team-viewer/read")
                .header("x-uuid", "550e8400-e29b-41d4-a716-446655440000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_read.status(), StatusCode::OK);

    let viewer_write = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/workspaces/team-viewer/tasks")
                .header("x-uuid", "550e8400-e29b-41d4-a716-446655440000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_write.status(), StatusCode::FORBIDDEN);

    // tasks unified access: can read certifications-ro, blocked from writing when allow_tasks_app_writes=false
    let tasks_read = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/workspaces/certifications-ro/read")
                .header("x-uuid", "550e8400-e29b-41d4-a716-446655440000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tasks_read.status(), StatusCode::OK);

    let tasks_write_denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/workspaces/certifications-ro/tasks")
                .header("x-uuid", "550e8400-e29b-41d4-a716-446655440000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tasks_write_denied.status(), StatusCode::FORBIDDEN);

    // tasks unified write allowed when allow_tasks_app_writes=true -> provenance records both apps
    let tasks_write_ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/workspaces/certifications-rw/tasks")
                .header("x-uuid", "550e8400-e29b-41d4-a716-446655440000")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tasks_write_ok.status(), StatusCode::CREATED);
    let tasks_json: Value =
        serde_json::from_slice(&to_bytes(tasks_write_ok.into_body(), 16_384).await.unwrap())
            .unwrap();
    assert_eq!(tasks_json["data"]["owner_app_id"], "certifications");
    assert_eq!(tasks_json["data"]["created_via_app_id"], "tasks");
}
