//! Runtime settings loaded from environment variables and optional `.env`.

use std::collections::{BTreeMap, HashMap};

use crate::core::utils::normalize_url;

pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 8115;
pub const DEFAULT_COUCHDB_DATABASE: &str = "tasks_docs";
pub const DEFAULT_FSM_APP_NAME: &str = "tasks";
pub const DEFAULT_DRAFT_TTL_DAYS: u64 = 7;
pub const DEFAULT_GITHUB_RELEASE_API_URL: &str =
    "https://api.github.com/repos/wilsonborba/tasks/releases";

/// Parsed store configuration status derived from runtime settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreConfigStatus {
    pub postgres: bool,
    pub couchdb: bool,
    pub redis: bool,
    pub fsm: bool,
}

/// Runtime settings for the Tasks API service.
#[derive(Debug, Clone)]
pub struct Settings {
    pub host: String,
    pub port: u16,
    pub development: bool,
    pub database_url: String,
    pub couchdb_url: String,
    pub couchdb_database: String,
    pub couchdb_user: Option<String>,
    pub couchdb_password: Option<String>,
    pub redis_url: String,
    pub fsm_url: String,
    pub fsm_app_name: String,
    pub fsm_app_key: Option<String>,
    pub service_app_keys: BTreeMap<String, String>,
    pub draft_ttl_days: u64,
    pub allow_complex_ai_drafts: bool,
    pub github_release_api_url: String,
    raw_secrets: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::from_map(&HashMap::new())
    }
}

impl Settings {
    /// Load settings from `.env` (unless skipped for isolated tests) and process environment.
    pub fn load() -> Self {
        let skip_dotenv = std::env::var("TEST_SQLITE_PATH")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
            || std::env::var("TASKS_SKIP_DOTENV")
                .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
                .unwrap_or(false);
        if !skip_dotenv {
            let _ = dotenvy::dotenv();
        }
        let vars: HashMap<String, String> = std::env::vars().collect();
        Self::from_map(&vars)
    }

    /// Construct settings from an explicit key-value map without reading process environment.
    pub fn from_map(vars: &HashMap<String, String>) -> Self {
        let host = non_empty(vars, "HOST").unwrap_or_else(|| DEFAULT_HOST.to_owned());
        let port = non_empty(vars, "PORT")
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_PORT);

        let development = match non_empty(vars, "DEVELOPMENT")
            .or_else(|| non_empty(vars, "DEVELOPMENT_MODE"))
            .map(|v| v.to_ascii_lowercase())
            .as_deref()
        {
            Some("true" | "1" | "yes" | "on") => true,
            Some("false" | "0" | "no" | "off") => false,
            _ => !matches!(
                non_empty(vars, "ENVIRONMENT")
                    .map(|v| v.to_ascii_lowercase())
                    .as_deref(),
                Some("production" | "prod")
            ),
        };

        let database_url = non_empty(vars, "DATABASE_URL")
            .map(|v| normalize_url(&v))
            .unwrap_or_default();
        let couchdb_url = non_empty(vars, "COUCHDB_URL")
            .map(|v| normalize_url(&v))
            .unwrap_or_default();
        let couchdb_database = non_empty(vars, "COUCHDB_DATABASE")
            .unwrap_or_else(|| DEFAULT_COUCHDB_DATABASE.to_owned());
        let couchdb_user = non_empty(vars, "COUCHDB_USER");
        let couchdb_password = non_empty(vars, "COUCHDB_PASSWORD");
        let redis_url = non_empty(vars, "REDIS_URL")
            .map(|v| normalize_redis_url(&v))
            .unwrap_or_default();
        let fsm_url = non_empty(vars, "FSM_URL")
            .map(|v| normalize_url(&v))
            .unwrap_or_default();
        let fsm_app_name =
            non_empty(vars, "FSM_APP_NAME").unwrap_or_else(|| DEFAULT_FSM_APP_NAME.to_owned());
        let fsm_app_key = non_empty(vars, "FSM_APP_KEY");
        let service_app_keys = parse_service_app_keys(vars.get("SERVICE_APP_KEYS"));
        let draft_ttl_days = non_empty(vars, "DRAFT_TTL_DAYS")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&d| d > 0)
            .unwrap_or(DEFAULT_DRAFT_TTL_DAYS);
        let allow_complex_ai_drafts = matches!(
            non_empty(vars, "ALLOW_COMPLEX_AI_DRAFTS")
                .map(|v| v.to_ascii_lowercase())
                .as_deref(),
            Some("true" | "1" | "yes" | "on")
        );
        let github_release_api_url = vars
            .get("TASKS_GITHUB_RELEASE_API_URL")
            .map(|v| v.trim().to_owned())
            .unwrap_or_else(|| DEFAULT_GITHUB_RELEASE_API_URL.to_owned());

        let mut raw_secrets = Vec::new();
        for (key, value) in vars {
            let upper = key.to_ascii_uppercase();
            if value.len() >= 3
                && (upper.contains("PASSWORD")
                    || upper.contains("SECRET")
                    || upper.contains("TOKEN")
                    || upper.ends_with("_KEY")
                    || upper == "DATABASE_URL"
                    || upper == "REDIS_URL")
            {
                raw_secrets.push(value.clone());
            }
        }
        for val in service_app_keys.values() {
            if val.len() >= 3 {
                raw_secrets.push(val.clone());
            }
        }
        if let Some(pwd) = &couchdb_password
            && pwd.len() >= 3
        {
            raw_secrets.push(pwd.clone());
        }
        if let Some(key) = &fsm_app_key
            && key.len() >= 3
        {
            raw_secrets.push(key.clone());
        }
        for url in [&database_url, &redis_url, &couchdb_url] {
            if let Some(secret) = extract_url_password(url)
                && secret.len() >= 3
            {
                raw_secrets.push(secret);
            }
        }
        raw_secrets.sort_by_key(|v| std::cmp::Reverse(v.len()));
        raw_secrets.dedup();

        Self {
            host,
            port,
            development,
            database_url,
            couchdb_url,
            couchdb_database,
            couchdb_user,
            couchdb_password,
            redis_url,
            fsm_url,
            fsm_app_name,
            fsm_app_key,
            service_app_keys,
            draft_ttl_days,
            allow_complex_ai_drafts,
            github_release_api_url,
            raw_secrets,
        }
    }

    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn development(&self) -> bool {
        self.development
    }

    pub fn secret_values(&self) -> &[String] {
        &self.raw_secrets
    }

    /// Evaluate whether store connection settings are syntactically configured.
    pub fn store_configuration(&self) -> StoreConfigStatus {
        let postgres = self.database_url.starts_with("postgres://")
            || self.database_url.starts_with("postgresql://")
            || self.database_url.starts_with("sqlite:");
        let couchdb = (self.couchdb_url.starts_with("http://")
            || self.couchdb_url.starts_with("https://"))
            && !self.couchdb_database.is_empty();
        let redis =
            self.redis_url.starts_with("redis://") || self.redis_url.starts_with("rediss://");
        let fsm = (self.fsm_url.starts_with("http://") || self.fsm_url.starts_with("https://"))
            && !self.fsm_app_name.is_empty();

        StoreConfigStatus {
            postgres,
            couchdb,
            redis,
            fsm,
        }
    }
}

fn non_empty(vars: &HashMap<String, String>, key: &str) -> Option<String> {
    vars.get(key)
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn normalize_redis_url(raw: &str) -> String {
    let url = normalize_url(raw);
    url.strip_prefix("redis://default:")
        .map(|rest| format!("redis://:{rest}"))
        .unwrap_or(url)
}

fn extract_url_password(url: &str) -> Option<String> {
    let after_scheme = url.split_once("://")?.1;
    let authority = after_scheme.split('/').next()?;
    let userinfo = authority.rsplit_once('@')?.0;
    let password = userinfo.split_once(':')?.1;
    (!password.is_empty()).then(|| password.to_owned())
}

fn parse_service_app_keys(raw: Option<&String>) -> BTreeMap<String, String> {
    let Some(raw) = raw.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return BTreeMap::new();
    };
    serde_json::from_str::<BTreeMap<String, String>>(raw).unwrap_or_else(|err| {
        // Log only the parse error category, never the raw key payload.
        tracing::error!(
            module = "settings",
            "SERVICE_APP_KEYS is not valid JSON object ({}); ignoring it",
            err
        );
        BTreeMap::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_redis_normalization() {
        let vars = HashMap::from([
            ("HOST".into(), "127.0.0.1".into()),
            ("PORT".into(), "8115".into()),
            ("DEVELOPMENT".into(), "false".into()),
            (
                "REDIS_URL".into(),
                "redis://default:fixture-pass@127.0.0.1:6379/2".into(),
            ),
            (
                "DATABASE_URL".into(),
                "postgres://tasks_user:fixture-pass@127.0.0.1:5432/tasks_db".into(),
            ),
        ]);
        let settings = Settings::from_map(&vars);
        assert_eq!(settings.bind_addr(), "127.0.0.1:8115");
        assert!(!settings.development());
        assert_eq!(settings.redis_url, "redis://:fixture-pass@127.0.0.1:6379/2");
        let cfg = settings.store_configuration();
        assert!(cfg.postgres);
        assert!(cfg.redis);
        assert!(!cfg.couchdb);
        assert!(!cfg.fsm);
    }

    #[test]
    fn collects_secret_values_for_redaction() {
        let vars = HashMap::from([
            ("COUCHDB_PASSWORD".into(), "fixture-couch-pw".into()),
            ("FSM_APP_KEY".into(), "fixture-fsm-key".into()),
            (
                "SERVICE_APP_KEYS".into(),
                r#"{"annotations":"fixture-ann-key"}"#.into(),
            ),
        ]);
        let settings = Settings::from_map(&vars);
        assert!(
            settings
                .secret_values()
                .contains(&"fixture-couch-pw".to_owned())
        );
        assert!(
            settings
                .secret_values()
                .contains(&"fixture-fsm-key".to_owned())
        );
        assert!(
            settings
                .secret_values()
                .contains(&"fixture-ann-key".to_owned())
        );
    }
}
