//! Authentication, actor attribution, and request context models (T2.6, T2.16.B).

use std::{collections::BTreeMap, future::Future, pin::Pin};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::core::error::AppError;

pub const TASKS_APP_ID: &str = "tasks";

/// Kind of actor performing an operation in Tasks.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActorType {
    Human,
    Agent,
    App,
}

impl ActorType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Agent => "agent",
            Self::App => "app",
        }
    }
}

/// Polymorphic actor attribution attached to tasks, comments, and activity logs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Actor {
    pub actor_type: ActorType,
    pub actor_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_behalf_of_user_uuid_id: Option<String>,
}

impl Actor {
    pub fn human(user_uuid_id: impl Into<String>) -> Self {
        Self {
            actor_type: ActorType::Human,
            actor_id: user_uuid_id.into(),
            on_behalf_of_user_uuid_id: None,
        }
    }

    pub fn app(app_id: impl Into<String>) -> Self {
        Self {
            actor_type: ActorType::App,
            actor_id: app_id.into(),
            on_behalf_of_user_uuid_id: None,
        }
    }

    pub fn agent(agent_id: impl Into<String>, on_behalf_of_user_uuid_id: Option<String>) -> Self {
        Self {
            actor_type: ActorType::Agent,
            actor_id: agent_id.into(),
            on_behalf_of_user_uuid_id,
        }
    }

    /// Canonical attribution string (Area 21 uses `app:{app_id}` for pure A2A calls).
    pub fn attribution_key(&self) -> String {
        match self.actor_type {
            ActorType::Human => self.actor_id.clone(),
            ActorType::App => format!("app:{}", self.actor_id),
            ActorType::Agent => format!("agent:{}", self.actor_id),
        }
    }
}

/// Workspace RBAC role distinct from personal focus `user_roles` (Rule 25).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMemberRole {
    Owner,
    Admin,
    Member,
    Viewer,
}

impl WorkspaceMemberRole {
    pub fn can_write(&self) -> bool {
        matches!(self, Self::Owner | Self::Admin | Self::Member)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Member => "member",
            Self::Viewer => "viewer",
        }
    }
}

/// Verified caller identity and actor context extracted per HTTP request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RequestContext {
    pub caller_app_id: String,
    pub user_uuid_id: Option<String>,
    pub actor: Actor,
    pub agent_workspace_id: Option<String>,
    pub agent_member_role: Option<WorkspaceMemberRole>,
}

impl RequestContext {
    pub fn is_pure_a2a(&self) -> bool {
        self.actor.actor_type == ActorType::App && self.user_uuid_id.is_none()
    }

    pub fn attribution_key(&self) -> String {
        self.actor.attribution_key()
    }
}

/// Constant-time key ring storing SHA-256 digests of registered `SERVICE_APP_KEYS`.
#[derive(Clone, Default)]
pub struct ServiceKeyRing {
    entries: Vec<(String, [u8; 32])>,
}

impl ServiceKeyRing {
    pub fn new(keys: &BTreeMap<String, String>) -> Self {
        let entries = keys
            .iter()
            .filter(|(app_id, key)| !app_id.trim().is_empty() && !key.is_empty())
            .map(|(app_id, key)| (app_id.clone(), sha256_digest(key)))
            .collect();
        Self { entries }
    }

    /// Identify the registered app owning `presented`, scanning every entry in constant time.
    pub fn identify(&self, presented: &str) -> Option<&str> {
        if presented.is_empty() {
            return None;
        }
        let candidate = sha256_digest(presented);
        let mut matched: Option<&str> = None;
        for (app_id, known) in &self.entries {
            if bool::from(known.ct_eq(&candidate)) && matched.is_none() {
                matched = Some(app_id.as_str());
            }
        }
        matched
    }

    /// Registered app IDs (never exposes key material).
    pub fn app_ids(&self) -> Vec<&str> {
        self.entries.iter().map(|(id, _)| id.as_str()).collect()
    }
}

fn sha256_digest(raw: &str) -> [u8; 32] {
    Sha256::digest(raw.as_bytes()).into()
}

/// Verified workspace agent identity returned by Phase 4 `workspace_agents` lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedAgent {
    pub agent_id: String,
    pub workspace_id: String,
    pub member_role: WorkspaceMemberRole,
}

pub type AgentAuthFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<AuthenticatedAgent>, AppError>> + Send + 'a>>;

/// Pluggable workspace agent token authenticator (implemented against DB in Phase 4).
pub trait AgentAuthenticator: Send + Sync {
    fn authenticate(&self, token: &str) -> AgentAuthFuture<'_>;
}

/// Default Phase 1 agent authenticator rejecting unknown tokens until Phase 4 enables DB lookup.
#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledAgentAuthenticator;

impl AgentAuthenticator for DisabledAgentAuthenticator {
    fn authenticate(&self, _token: &str) -> AgentAuthFuture<'_> {
        Box::pin(async { Ok(None) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_key_ring_verifies_in_constant_time_and_rejects_unknown() {
        let keys = BTreeMap::from([
            ("annotations".into(), "fixture-ann-secret".into()),
            ("certifications".into(), "fixture-cert-secret".into()),
            ("empty".into(), String::new()),
        ]);
        let ring = ServiceKeyRing::new(&keys);
        assert_eq!(ring.identify("fixture-ann-secret"), Some("annotations"));
        assert_eq!(ring.identify("fixture-cert-secret"), Some("certifications"));
        assert_eq!(ring.identify("fixture-ann-secre"), None);
        assert_eq!(ring.identify(""), None);
        assert_eq!(ring.app_ids(), vec!["annotations", "certifications"]);
    }

    #[test]
    fn actor_attribution_keys_match_area_21_rules() {
        let app_actor = Actor::app("certifications");
        assert_eq!(app_actor.attribution_key(), "app:certifications");

        let human_actor = Actor::human("550e8400-e29b-41d4-a716-446655440000");
        assert_eq!(
            human_actor.attribution_key(),
            "550e8400-e29b-41d4-a716-446655440000"
        );

        let agent_actor = Actor::agent(
            "11111111-1111-1111-1111-111111111111",
            Some("550e8400-e29b-41d4-a716-446655440000".into()),
        );
        assert_eq!(
            agent_actor.attribution_key(),
            "agent:11111111-1111-1111-1111-111111111111"
        );
    }
}
