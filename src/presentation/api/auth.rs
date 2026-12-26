//! Axum request identity extractor for gateway `x-uuid`, LAN `SERVICE_APP_KEYS`, and agent hooks.

use std::sync::Arc;

use axum::{
    extract::{FromRef, FromRequestParts},
    http::{HeaderMap, header, request::Parts},
};
use uuid::Uuid;

use crate::{
    core::error::AppError,
    domain::models::auth::{
        Actor, AgentAuthenticator, RequestContext, ServiceKeyRing, TASKS_APP_ID,
    },
    presentation::api::AppState,
};

pub const HEADER_USER_UUID: &str = "x-uuid";
pub const HEADER_ON_BEHALF_OF_UUID: &str = "x-on-behalf-of-uuid";
pub const HEADER_ON_BEHALF_OF_USER_UUID: &str = "x-on-behalf-of-user-uuid";

/// Axum extractor enforcing verified caller identity on protected routes.
#[derive(Debug, Clone)]
pub struct AuthContext(pub RequestContext);

impl<S> FromRequestParts<S> for AuthContext
where
    S: Send + Sync,
    Arc<AppState>: FromRef<S>,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let state = Arc::<AppState>::from_ref(state);
        let ctx = extract_request_context(
            &parts.headers,
            &state.service_keys,
            state.agent_auth.as_ref(),
        )
        .await?;
        Ok(Self(ctx))
    }
}

/// Extract and validate `RequestContext` from request headers.
pub async fn extract_request_context(
    headers: &HeaderMap,
    service_keys: &ServiceKeyRing,
    agent_auth: &dyn AgentAuthenticator,
) -> Result<RequestContext, AppError> {
    if let Some(auth_header) = headers.get(header::AUTHORIZATION) {
        let raw_auth = auth_header.to_str().map_err(|_| {
            AppError::Unauthorized("Authorization header is not valid text.".into())
        })?;
        let token = parse_bearer_token(raw_auth)?;

        if let Some(app_id) = service_keys.identify(token) {
            let user_uuid_id = optional_uuid_header(headers, HEADER_USER_UUID)?;
            let actor = match &user_uuid_id {
                Some(uuid) => Actor::human(uuid.clone()),
                None => Actor::app(app_id),
            };
            return Ok(RequestContext {
                caller_app_id: app_id.to_owned(),
                user_uuid_id,
                actor,
                agent_workspace_id: None,
                agent_member_role: None,
            });
        }

        if let Some(agent) = agent_auth.authenticate(token).await? {
            let on_behalf_of = match optional_uuid_header(headers, HEADER_ON_BEHALF_OF_USER_UUID)? {
                Some(v) => Some(v),
                None => optional_uuid_header(headers, HEADER_ON_BEHALF_OF_UUID)?,
            };
            return Ok(RequestContext {
                caller_app_id: TASKS_APP_ID.to_owned(),
                user_uuid_id: None,
                actor: Actor::agent(agent.agent_id, on_behalf_of),
                agent_workspace_id: Some(agent.workspace_id),
                agent_member_role: Some(agent.member_role),
            });
        }

        return Err(AppError::Unauthorized(
            "Bearer credential is invalid.".into(),
        ));
    }

    let user_uuid = required_uuid_header(headers, HEADER_USER_UUID)?;
    Ok(RequestContext {
        caller_app_id: TASKS_APP_ID.to_owned(),
        user_uuid_id: Some(user_uuid.clone()),
        actor: Actor::human(user_uuid),
        agent_workspace_id: None,
        agent_member_role: None,
    })
}

fn parse_bearer_token(raw: &str) -> Result<&str, AppError> {
    let trimmed = raw.trim();
    let (scheme, token) = trimmed.split_once(char::is_whitespace).ok_or_else(|| {
        AppError::Unauthorized("Authorization header must use Bearer format.".into())
    })?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Err(AppError::Unauthorized(
            "Authorization header must use Bearer scheme.".into(),
        ));
    }
    let token = token.trim();
    if token.is_empty() {
        return Err(AppError::Unauthorized(
            "Bearer token must not be empty.".into(),
        ));
    }
    Ok(token)
}

fn required_uuid_header(headers: &HeaderMap, name: &str) -> Result<String, AppError> {
    optional_uuid_header(headers, name)?.ok_or_else(|| {
        AppError::Unauthorized(format!("Missing required authentication header: {name}."))
    })
}

fn optional_uuid_header(headers: &HeaderMap, name: &str) -> Result<Option<String>, AppError> {
    let Some(raw_value) = headers.get(name) else {
        return Ok(None);
    };
    let raw_str = raw_value
        .to_str()
        .map_err(|_| AppError::Unauthorized(format!("Header {name} is not valid text.")))?
        .trim();
    if raw_str.is_empty() {
        return Err(AppError::Unauthorized(format!(
            "Header {name} must not be empty."
        )));
    }
    let parsed = Uuid::parse_str(raw_str)
        .map_err(|_| AppError::Unauthorized(format!("Header {name} must be a valid UUID.")))?;
    Ok(Some(parsed.hyphenated().to_string()))
}
