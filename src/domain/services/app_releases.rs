//! Domain service for uploading, verifying, caching, and resolving Tasks
//! application releases (FSM primary + GitHub Releases fallback).

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use reqwest::header;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    core::error::AppError,
    dal::{local::app_releases as dal, local::db::Db, remote::fsm::MediaStore},
    domain::models::app_releases::{
        APP_RELEASE_ALBUM, AppReleaseRecord, CreateReleaseInput, GithubAssetMeta, NewAppRelease,
        ReleasePlatform,
    },
};

/// Maximum binary release artifact size (`256 MiB`).
pub const MAX_RELEASE_BYTES: usize = 256 * 1024 * 1024;

type GithubReleaseCache = HashMap<String, (Instant, Vec<GithubAssetMeta>)>;
static GITHUB_CACHE: OnceLock<Mutex<GithubReleaseCache>> = OnceLock::new();

#[derive(Deserialize)]
struct GithubReleaseResponse {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GithubReleaseAsset>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

#[derive(Deserialize)]
struct GithubReleaseAsset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

fn valid_version(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+_-".contains(&b))
}

fn valid_filename(value: &str, platform: ReleasePlatform) -> bool {
    !value.is_empty()
        && value.len() <= 180
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && platform
            .allowed_extensions()
            .iter()
            .any(|ext| value.ends_with(ext))
}

fn valid_magic(bytes: &[u8], platform: ReleasePlatform, filename: &str) -> bool {
    match platform {
        ReleasePlatform::Android | ReleasePlatform::Ios => {
            bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
        }
        ReleasePlatform::Macos => {
            if filename.ends_with(".dmg") {
                (bytes.len() >= 512 && &bytes[bytes.len() - 512..bytes.len() - 508] == b"koly")
                    || bytes.starts_with(b"koly")
                    || bytes.starts_with(&[0x78, 0x01])
                    || bytes.starts_with(&[0x78, 0x9c])
                    || bytes.starts_with(&[0x78, 0xda])
            } else {
                bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
            }
        }
        ReleasePlatform::LinuxX64 => bytes.starts_with(&[0x1f, 0x8b]),
    }
}

pub fn valid_hex_sha256(raw: &str) -> Option<String> {
    let hex = raw
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(raw.trim())
        .to_ascii_lowercase();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

pub fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

pub fn is_trusted_github_asset_url(url: &reqwest::Url, allow_loopback: bool) -> bool {
    if allow_loopback && url.scheme() == "http" && url.host_str().is_some_and(is_loopback_host) {
        return true;
    }
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| host == "github.com" || host.ends_with(".githubusercontent.com"))
}

pub fn trusted_redirect_policy(allow_loopback: bool) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= 6 {
            return attempt.error("too many redirects");
        }
        if is_trusted_github_asset_url(attempt.url(), allow_loopback) {
            attempt.follow()
        } else {
            attempt.error("untrusted redirect target")
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnsatisfiableRange;

/// Parses one satisfiable RFC 9110 `Range: bytes=` specification as an inclusive `(start, end)` pair.
pub fn parse_byte_range(
    headers: &axum::http::HeaderMap,
    size: u64,
) -> Result<Option<(u64, u64)>, UnsatisfiableRange> {
    let Some(value) = headers.get(axum::http::header::RANGE) else {
        return Ok(None);
    };
    let value = value.to_str().map_err(|_| UnsatisfiableRange)?.trim();
    let Some(spec) = value.strip_prefix("bytes=") else {
        return Ok(None);
    };
    if spec.contains(',') {
        return Ok(None);
    }
    let (first, last) = spec.split_once('-').ok_or(UnsatisfiableRange)?;
    let (first, last) = (first.trim(), last.trim());
    let pair = if first.is_empty() {
        let suffix: u64 = last.parse().map_err(|_| UnsatisfiableRange)?;
        if suffix == 0 || size == 0 {
            return Err(UnsatisfiableRange);
        }
        (size.saturating_sub(suffix), size - 1)
    } else if last.is_empty() {
        let start: u64 = first.parse().map_err(|_| UnsatisfiableRange)?;
        if start >= size {
            return Err(UnsatisfiableRange);
        }
        (start, size - 1)
    } else {
        let start: u64 = first.parse().map_err(|_| UnsatisfiableRange)?;
        let end: u64 = last.parse().map_err(|_| UnsatisfiableRange)?;
        if start > end || start >= size {
            return Err(UnsatisfiableRange);
        }
        (start, end.min(size - 1))
    };
    Ok(Some(pair))
}

pub async fn upload_and_create(
    db: &Db,
    media: &dyn MediaStore,
    input: CreateReleaseInput,
) -> Result<AppReleaseRecord, AppError> {
    let version = input.version.trim().to_owned();
    let filename = input.filename.trim().to_owned();
    if !valid_version(&version) {
        return Err(AppError::BadRequest {
            code: "invalid_version",
            text: "Release version uses 1 to 80 ASCII alphanumeric or .+_- characters.".into(),
            details: None,
        });
    }
    if !valid_filename(&filename, input.platform) {
        return Err(AppError::BadRequest {
            code: "invalid_filename",
            text: format!(
                "Filename must use safe ASCII characters and end with {}.",
                input.platform.allowed_extensions().join(" or ")
            ),
            details: None,
        });
    }
    if input.bytes.is_empty() || input.bytes.len() > MAX_RELEASE_BYTES {
        return Err(AppError::BadRequest {
            code: "invalid_release_size",
            text: "Release file must be non-empty and at most 256 MiB.".into(),
            details: None,
        });
    }
    if !valid_magic(&input.bytes, input.platform, &filename) {
        return Err(AppError::BadRequest {
            code: "invalid_release_format",
            text: format!("Uploaded bytes do not match expected format for {filename}."),
            details: None,
        });
    }
    if let Some(code) = input.version_code
        && code <= 0
    {
        return Err(AppError::BadRequest {
            code: "invalid_version_code",
            text: "version_code must be a positive integer.".into(),
            details: None,
        });
    }
    if let Some(notes) = &input.release_notes
        && notes.len() > 4000
    {
        return Err(AppError::BadRequest {
            code: "invalid_release_notes",
            text: "release_notes must be at most 4000 characters.".into(),
            details: None,
        });
    }
    if let Some(ch) = &input.channel
        && (ch.is_empty()
            || ch.len() > 64
            || !ch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
    {
        return Err(AppError::BadRequest {
            code: "invalid_channel",
            text: "channel must use 1 to 64 safe ASCII characters.".into(),
            details: None,
        });
    }
    if dal::version_exists(db, input.platform, &version).await? {
        return Err(AppError::Conflict {
            code: "duplicate_release_version",
            text: "A release with this platform and version already exists.".into(),
            details: None,
        });
    }

    let size_bytes = input.bytes.len() as u64;
    let mut hasher = Sha256::new();
    hasher.update(&input.bytes);
    let sha256 = format!("{:x}", hasher.finalize());

    let content_type = input.platform.content_type_for(&filename);
    let uploaded = media
        .upload(APP_RELEASE_ALBUM, &filename, content_type, input.bytes)
        .await?;

    let release_id = Uuid::new_v4().hyphenated().to_string();
    let new_row = NewAppRelease {
        release_id,
        platform: input.platform,
        version,
        fsm_key: uploaded.key.clone(),
        sha256,
        size_bytes,
        filename,
        activate: input.activate,
        version_code: input.version_code,
        release_notes: input.release_notes,
        channel: input.channel,
        created_by: input.created_by,
    };

    match dal::insert(db, &new_row).await {
        Ok(record) => Ok(record),
        Err(err) => {
            let _ = media.delete(&uploaded.key).await;
            Err(err)
        }
    }
}

pub async fn delete_release(
    db: &Db,
    media: Option<&dyn MediaStore>,
    platform: ReleasePlatform,
    release_id: &str,
) -> Result<(), AppError> {
    if let Some(fsm_key) = dal::delete(db, platform, release_id).await?
        && let Some(store) = media
    {
        let _ = store.delete(&fsm_key).await;
    }
    Ok(())
}

pub async fn github_assets(api_url: &str) -> Result<Vec<GithubAssetMeta>, AppError> {
    let api_url = api_url.trim();
    if api_url.is_empty() {
        return Ok(Vec::new());
    }
    let cache = GITHUB_CACHE.get_or_init(|| Mutex::new(GithubReleaseCache::new()));
    if let Ok(guard) = cache.lock()
        && let Some((at, assets)) = guard.get(api_url)
        && at.elapsed() < Duration::from_secs(300)
    {
        return Ok(assets.clone());
    }

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::limited(6))
        .user_agent("tasks-api/1.0")
        .build()
        .map_err(|_| AppError::Unavailable {
            text: "Could not initialize upstream release HTTP client.".into(),
            details: None,
        })?;

    let payload: serde_json::Value = client
        .get(api_url)
        .header(header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| AppError::Unavailable {
            text: "Upstream GitHub release lookup failed.".into(),
            details: None,
        })?
        .error_for_status()
        .map_err(|_| AppError::Unavailable {
            text: "Upstream GitHub release endpoint returned an error.".into(),
            details: None,
        })?
        .json()
        .await
        .map_err(|_| AppError::Unavailable {
            text: "Invalid GitHub release catalog response.".into(),
            details: None,
        })?;

    let releases: Vec<GithubReleaseResponse> = serde_json::from_value(if payload.is_array() {
        payload
    } else {
        serde_json::json!([payload])
    })
    .map_err(|_| AppError::Unavailable {
        text: "Malformed GitHub release payload.".into(),
        details: None,
    })?;

    let mut out = Vec::new();
    for release in releases.into_iter().take(100) {
        if release.draft {
            continue;
        }
        let version = release.tag_name.trim().trim_start_matches('v').to_owned();
        if version.is_empty() {
            continue;
        }
        let sums_url = release
            .assets
            .iter()
            .find(|a| a.name == "SHA256SUMS")
            .map(|a| a.browser_download_url.clone());
        let mut sum_by_name = HashMap::new();
        let needs_sums = release.assets.iter().any(|a| {
            ReleasePlatform::ALL
                .iter()
                .any(|p| p.matches_github_asset(&a.name))
                && a.digest.as_deref().and_then(valid_hex_sha256).is_none()
        });
        if needs_sums
            && let Some(url) = sums_url
            && let Ok(parsed) = reqwest::Url::parse(&url)
            && is_trusted_github_asset_url(
                &parsed,
                parsed.scheme() == "http" && parsed.host_str().is_some_and(is_loopback_host),
            )
            && let Ok(resp) = client.get(parsed).send().await
            && let Ok(text) = resp.text().await
        {
            for line in text.lines() {
                let mut parts = line.split_whitespace();
                if let (Some(hash), Some(name)) = (parts.next(), parts.next())
                    && let Some(clean) = valid_hex_sha256(hash)
                {
                    let fname = name.trim_start_matches("./").trim_start_matches('*');
                    sum_by_name.insert(fname.to_owned(), clean);
                }
            }
        }

        for asset in release.assets {
            let Some(platform) = ReleasePlatform::ALL
                .into_iter()
                .find(|p| p.matches_github_asset(&asset.name))
            else {
                continue;
            };
            let Some(sha256) = asset
                .digest
                .as_deref()
                .and_then(valid_hex_sha256)
                .or_else(|| sum_by_name.get(&asset.name).cloned())
            else {
                continue;
            };
            if asset.size == 0 {
                continue;
            }
            out.push(GithubAssetMeta {
                platform,
                is_dmg: asset.name.to_ascii_lowercase().ends_with(".dmg"),
                prerelease: release.prerelease,
                version: version.clone(),
                filename: asset.name,
                size_bytes: asset.size,
                sha256,
                download_url: asset.browser_download_url,
            });
        }
    }

    if let Ok(mut guard) = cache.lock() {
        guard.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(300));
        if guard.len() >= 16 {
            guard.clear();
        }
        guard.insert(api_url.to_owned(), (Instant::now(), out.clone()));
    }
    Ok(out)
}

pub async fn resolve_github_asset(
    db: &Db,
    api_url: &str,
    platform: ReleasePlatform,
    prefer_dmg: Option<bool>,
) -> Result<Option<GithubAssetMeta>, AppError> {
    if api_url.trim().is_empty() {
        return Ok(None);
    }
    let active = dal::get_active(db, platform).await?;
    let configured = api_url.trim();
    let effective_url = if let Some(root) = configured.strip_suffix("/latest") {
        match &active {
            Some(release) => format!("{root}/tags/v{}", release.version),
            None => format!("{root}?per_page=100"),
        }
    } else {
        configured.to_owned()
    };

    let assets = github_assets(&effective_url).await?;
    let matches_variant = |asset: &GithubAssetMeta| -> bool {
        if asset.platform != platform {
            return false;
        }
        match prefer_dmg {
            Some(dmg) => asset.is_dmg == dmg,
            None => true,
        }
    };

    if let Some(release) = active
        && prefer_dmg != Some(true)
        && let Some(exact) = assets.iter().find(|a| {
            matches_variant(a)
                && a.version == release.version
                && a.sha256 == release.sha256
                && a.size_bytes == release.size_bytes
        })
    {
        return Ok(Some(exact.clone()));
    }

    if let Some(stable) = assets
        .iter()
        .find(|a| matches_variant(a) && !a.prerelease)
    {
        return Ok(Some(stable.clone()));
    }
    Ok(assets.into_iter().find(|a| matches_variant(a)))
}
