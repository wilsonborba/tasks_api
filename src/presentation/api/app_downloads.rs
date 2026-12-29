//! HTTP handlers for public multi-platform release downloads (FSM primary +
//! GitHub Releases fallback) and admin release management.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, State, multipart::MultipartRejection},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;

use crate::{
    core::{error::AppError, response::json_envelope},
    dal::local::app_releases as dal,
    domain::{
        models::app_releases::{
            AppReleaseRecord, CreateReleaseInput, DownloadAvailability, GithubAssetMeta,
            ReleasePlatform,
        },
        services::app_releases::{
            self as svc, MAX_RELEASE_BYTES, is_loopback_host, is_trusted_github_asset_url,
            parse_byte_range, trusted_redirect_policy,
        },
    },
    presentation::api::{
        AppState,
        auth::{HEADER_USER_UUID, extract_request_context},
    },
};

const MULTIPART_OVERHEAD_BYTES: usize = 256 * 1024;
pub const MAX_UPLOAD_BODY_BYTES: usize = MAX_RELEASE_BYTES + MULTIPART_OVERHEAD_BYTES;

#[derive(Serialize)]
struct AdminReleaseView {
    release_id: String,
    platform: String,
    version: String,
    filename: String,
    size_bytes: u64,
    sha256: String,
    fsm_key: String,
    is_active: bool,
    version_code: Option<i64>,
    release_notes: Option<String>,
    channel: Option<String>,
    created_by: Option<String>,
    created_at: String,
    updated_at: String,
    download_path: &'static str,
}

impl AdminReleaseView {
    fn from_record(r: AppReleaseRecord, platform: ReleasePlatform) -> Self {
        let download_path = platform.download_path_for(Some(&r.filename));
        Self {
            release_id: r.release_id,
            platform: r.platform,
            version: r.version,
            filename: r.filename,
            size_bytes: r.size_bytes,
            sha256: r.sha256,
            fsm_key: r.fsm_key,
            is_active: r.is_active,
            version_code: r.version_code,
            release_notes: r.release_notes,
            channel: r.channel,
            created_by: r.created_by,
            created_at: r.created_at,
            updated_at: r.updated_at,
            download_path,
        }
    }
}

pub fn max_upload_layer() -> DefaultBodyLimit {
    DefaultBodyLimit::max(MAX_UPLOAD_BODY_BYTES)
}

fn parse_platform(raw: &str) -> Result<ReleasePlatform, AppError> {
    ReleasePlatform::parse(raw).ok_or_else(|| AppError::BadRequest {
        code: "invalid_platform",
        text: "Platform must be android, linux-x64, macos, or ios.".into(),
        details: None,
    })
}

async fn require_admin(state: &AppState, headers: &HeaderMap) -> Result<Option<String>, AppError> {
    let ctx =
        extract_request_context(headers, &state.service_keys, state.agent_auth.as_ref()).await?;
    if ctx.caller_app_id == crate::domain::models::auth::TASKS_APP_ID {
        let level = headers
            .get("x-access-level")
            .and_then(|v| v.to_str().ok())
            .map(str::trim);
        if level != Some("1") {
            return Err(AppError::Forbidden(
                "Administrator privileges are required.".into(),
            ));
        }
    }
    Ok(ctx.user_uuid_id.or_else(|| {
        headers
            .get(HEADER_USER_UUID)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }))
}

pub async fn android_metadata(State(state): State<Arc<AppState>>) -> Result<Response, AppError> {
    metadata(&state, ReleasePlatform::Android, None).await
}

pub async fn linux_metadata(State(state): State<Arc<AppState>>) -> Result<Response, AppError> {
    metadata(&state, ReleasePlatform::LinuxX64, None).await
}

pub async fn macos_metadata(State(state): State<Arc<AppState>>) -> Result<Response, AppError> {
    metadata(&state, ReleasePlatform::Macos, None).await
}

pub async fn macos_installer_metadata(
    State(state): State<Arc<AppState>>,
) -> Result<Response, AppError> {
    metadata(&state, ReleasePlatform::Macos, Some(true)).await
}

pub async fn ios_metadata(State(state): State<Arc<AppState>>) -> Result<Response, AppError> {
    metadata(&state, ReleasePlatform::Ios, None).await
}

pub async fn android_download(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    download(&state, ReleasePlatform::Android, None, method, &headers).await
}

pub async fn linux_download(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    download(&state, ReleasePlatform::LinuxX64, None, method, &headers).await
}

pub async fn macos_installer_download(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    download(&state, ReleasePlatform::Macos, Some(true), method, &headers).await
}

pub async fn macos_development_download(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    download(&state, ReleasePlatform::Macos, Some(false), method, &headers).await
}

pub async fn ios_download(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    download(&state, ReleasePlatform::Ios, None, method, &headers).await
}

fn fsm_matches_variant(record: &AppReleaseRecord, prefer_dmg: Option<bool>) -> bool {
    match prefer_dmg {
        Some(true) => record.filename.ends_with(".dmg"),
        Some(false) => record.filename.ends_with(".zip"),
        None => true,
    }
}

async fn metadata(
    state: &AppState,
    platform: ReleasePlatform,
    prefer_dmg: Option<bool>,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let active = dal::get_active(db, platform).await?;
    if let Some(release) = active.as_ref().filter(|r| fsm_matches_variant(r, prefer_dmg))
        && let Some(media) = state.media.as_deref()
        && let Ok(Some((bytes, _))) = media.download(&release.fsm_key).await
        && bytes.len() as u64 == release.size_bytes
    {
        let availability = DownloadAvailability {
            available: true,
            version: Some(release.version.clone()),
            filename: Some(release.filename.clone()),
            size_bytes: Some(release.size_bytes),
            sha256: Some(release.sha256.clone()),
            download_path: platform.download_path_for(Some(&release.filename)),
            source: Some("fsm"),
        };
        return Ok(json_envelope(
            StatusCode::OK,
            "download_metadata_retrieved",
            "Release availability retrieved.",
            None,
            availability,
        ));
    }

    if let Some(gh) =
        svc::resolve_github_asset(db, &state.settings.github_release_api_url, platform, prefer_dmg)
            .await?
    {
        let availability = DownloadAvailability {
            available: true,
            version: Some(gh.version),
            filename: Some(gh.filename.clone()),
            size_bytes: Some(gh.size_bytes),
            sha256: Some(gh.sha256),
            download_path: platform.download_path_for(Some(&gh.filename)),
            source: Some("github"),
        };
        return Ok(json_envelope(
            StatusCode::OK,
            "download_metadata_retrieved",
            "Release availability retrieved.",
            None,
            availability,
        ));
    }

    let availability = DownloadAvailability {
        available: false,
        version: None,
        filename: None,
        size_bytes: None,
        sha256: None,
        download_path: platform.download_path_for(match prefer_dmg {
            Some(true) => Some(".dmg"),
            Some(false) => Some(".zip"),
            None => None,
        }),
        source: None,
    };
    Ok(json_envelope(
        StatusCode::OK,
        "download_metadata_retrieved",
        "No active release available for this platform.",
        None,
        availability,
    ))
}

async fn download(
    state: &AppState,
    platform: ReleasePlatform,
    prefer_dmg: Option<bool>,
    method: Method,
    headers: &HeaderMap,
) -> Result<Response, AppError> {
    let db = state.require_db()?;
    let active = dal::get_active(db, platform).await?;
    if let Some(release) = active.as_ref().filter(|r| fsm_matches_variant(r, prefer_dmg))
        && let Some(media) = state.media.as_deref()
        && let Ok(Some((bytes, _))) = media.download(&release.fsm_key).await
        && bytes.len() as u64 == release.size_bytes
    {
        return build_fsm_binary_response(
            &bytes,
            platform.content_type_for(&release.filename),
            &release.filename,
            &release.sha256,
            headers,
            method == Method::HEAD,
        );
    }

    if let Some(gh) =
        svc::resolve_github_asset(db, &state.settings.github_release_api_url, platform, prefer_dmg)
            .await?
    {
        return stream_github_asset(&gh, platform, method, headers).await;
    }

    Ok(StatusCode::NOT_FOUND.into_response())
}

fn attach_common_headers(
    response: &mut Response,
    content_type: &str,
    filename: &str,
    sha256: &str,
) {
    let status = response.status();
    let h = response.headers_mut();
    if let Ok(ct) = HeaderValue::from_str(content_type) {
        h.insert(header::CONTENT_TYPE, ct);
    }
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if status != StatusCode::RANGE_NOT_SATISFIABLE {
        if let Ok(etag) = HeaderValue::from_str(&format!("\"{sha256}\"")) {
            h.insert(header::ETAG, etag);
        }
        let clean_name = filename.replace(['"', '\r', '\n'], "_");
        if let Ok(disp) =
            HeaderValue::from_str(&format!("attachment; filename=\"{clean_name}\""))
        {
            h.insert(header::CONTENT_DISPOSITION, disp);
        }
    }
}

fn build_fsm_binary_response(
    bytes: &[u8],
    content_type: &str,
    filename: &str,
    sha256: &str,
    headers: &HeaderMap,
    head: bool,
) -> Result<Response, AppError> {
    let total = bytes.len() as u64;
    let expected_etag = format!("\"{sha256}\"");
    let if_range_matches = headers
        .get(header::IF_RANGE)
        .is_none_or(|v| v.as_bytes() == expected_etag.as_bytes());
    let range = if if_range_matches {
        match parse_byte_range(headers, total) {
            Ok(r) => r,
            Err(svc::UnsatisfiableRange) => {
                let mut resp = Response::new(Body::empty());
                *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                resp.headers_mut().insert(
                    header::CONTENT_RANGE,
                    HeaderValue::from_str(&format!("bytes */{total}")).unwrap(),
                );
                attach_common_headers(&mut resp, content_type, filename, sha256);
                return Ok(resp);
            }
        }
    } else {
        None
    };

    if let Some((start, end)) = range {
        let slice = &bytes[start as usize..=end as usize];
        let len = slice.len() as u64;
        let mut resp = if head {
            Response::new(Body::empty())
        } else {
            Response::new(Body::from(slice.to_vec()))
        };
        *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
        resp.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        resp.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")).unwrap(),
        );
        attach_common_headers(&mut resp, content_type, filename, sha256);
        return Ok(resp);
    }

    let mut resp = if head {
        Response::new(Body::empty())
    } else {
        Response::new(Body::from(bytes.to_vec()))
    };
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from(total));
    attach_common_headers(&mut resp, content_type, filename, sha256);
    Ok(resp)
}

async fn stream_github_asset(
    gh: &GithubAssetMeta,
    platform: ReleasePlatform,
    method: Method,
    headers: &HeaderMap,
) -> Result<Response, AppError> {
    let parsed = reqwest::Url::parse(&gh.download_url).map_err(|_| AppError::Unavailable {
        text: "Invalid upstream release download URL.".into(),
        details: None,
    })?;
    let allow_loopback =
        parsed.scheme() == "http" && parsed.host_str().is_some_and(is_loopback_host);
    if !is_trusted_github_asset_url(&parsed, allow_loopback) {
        return Err(AppError::Unavailable {
            text: "Untrusted upstream release download host.".into(),
            details: None,
        });
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(900))
        .redirect(trusted_redirect_policy(allow_loopback))
        .user_agent("tasks-api/1.0")
        .build()
        .map_err(|_| AppError::Unavailable {
            text: "Failed creating upstream release stream client.".into(),
            details: None,
        })?;

    let mut req = client.request(
        if method == Method::HEAD {
            reqwest::Method::HEAD
        } else {
            reqwest::Method::GET
        },
        parsed,
    );
    let expected_etag = format!("\"{}\"", gh.sha256);
    let if_range_matches = headers
        .get(header::IF_RANGE)
        .is_none_or(|v| v.as_bytes() == expected_etag.as_bytes());
    if if_range_matches && let Some(range) = headers.get(header::RANGE) {
        req = req.header(header::RANGE, range);
    }
    let upstream = req.send().await.map_err(|_| AppError::Unavailable {
        text: "Failed streaming release binary from GitHub Releases.".into(),
        details: None,
    })?;

    if upstream.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
        if let Some(cr) = upstream.headers().get(header::CONTENT_RANGE).cloned() {
            resp.headers_mut().insert(header::CONTENT_RANGE, cr);
        }
        attach_common_headers(
            &mut resp,
            platform.content_type_for(&gh.filename),
            &gh.filename,
            &gh.sha256,
        );
        return Ok(resp);
    }

    if !upstream.status().is_success() {
        return Err(AppError::Unavailable {
            text: format!(
                "Upstream release stream returned HTTP {}.",
                upstream.status()
            ),
            details: None,
        });
    }

    let status = upstream.status();
    let content_length = upstream
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| !(method == Method::HEAD && status == StatusCode::OK && n == 0))
        .or_else(|| (status == StatusCode::OK).then_some(gh.size_bytes));
    let content_range = upstream.headers().get(header::CONTENT_RANGE).cloned();

    let mut resp = if method == Method::HEAD {
        Response::new(Body::empty())
    } else {
        Response::new(Body::from_stream(upstream.bytes_stream()))
    };
    *resp.status_mut() = status;
    if let Some(len) = content_length {
        resp.headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    }
    if let Some(cr) = content_range {
        resp.headers_mut().insert(header::CONTENT_RANGE, cr);
    }
    attach_common_headers(
        &mut resp,
        platform.content_type_for(&gh.filename),
        &gh.filename,
        &gh.sha256,
    );
    Ok(resp)
}

pub async fn admin_list(
    State(state): State<Arc<AppState>>,
    Path(platform): Path<String>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    require_admin(&state, &headers).await?;
    let db = state.require_db()?;
    let platform = parse_platform(&platform)?;
    let rows = dal::list(db, platform).await?;
    let views: Vec<AdminReleaseView> = rows
        .into_iter()
        .map(|r| AdminReleaseView::from_record(r, platform))
        .collect();
    Ok(json_envelope(
        StatusCode::OK,
        "releases_listed",
        "Platform releases retrieved.",
        None,
        serde_json::json!({ "releases": views }),
    ))
}

pub async fn admin_upload(
    State(state): State<Arc<AppState>>,
    Path(platform): Path<String>,
    headers: HeaderMap,
    multipart: Result<Multipart, MultipartRejection>,
) -> Result<Response, AppError> {
    let created_by = require_admin(&state, &headers).await?;
    let db = state.require_db()?;
    let media = state.require_media()?;
    let platform = parse_platform(&platform)?;

    let mut multipart = multipart.map_err(|_| AppError::BadRequest {
        code: "invalid_multipart",
        text: "Invalid multipart release upload.".into(),
        details: None,
    })?;

    let mut version: Option<String> = None;
    let mut filename: Option<String> = None;
    let mut version_code: Option<i64> = None;
    let mut release_notes: Option<String> = None;
    let mut channel: Option<String> = None;
    let mut activate = true;
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart.next_field().await.map_err(|_| AppError::BadRequest {
        code: "invalid_multipart",
        text: "Malformed multipart field.".into(),
        details: None,
    })? {
        let name = field.name().unwrap_or("").to_owned();
        match name.as_str() {
            "file" => {
                if filename.is_none() {
                    filename = field.file_name().map(str::to_owned);
                }
                let bytes = field.bytes().await.map_err(|_| AppError::BadRequest {
                    code: "invalid_multipart",
                    text: "Failed reading release file upload.".into(),
                    details: None,
                })?;
                file_bytes = Some(bytes.to_vec());
            }
            "version" => {
                version = Some(field.text().await.map_err(|_| AppError::BadRequest {
                    code: "invalid_multipart",
                    text: "Invalid version field.".into(),
                    details: None,
                })?);
            }
            "filename" => {
                let text = field.text().await.map_err(|_| AppError::BadRequest {
                    code: "invalid_multipart",
                    text: "Invalid filename field.".into(),
                    details: None,
                })?;
                if !text.trim().is_empty() {
                    filename = Some(text);
                }
            }
            "version_code" => {
                let text = field.text().await.map_err(|_| AppError::BadRequest {
                    code: "invalid_multipart",
                    text: "Invalid version_code field.".into(),
                    details: None,
                })?;
                if !text.trim().is_empty() {
                    let parsed = text.trim().parse::<i64>().map_err(|_| AppError::BadRequest {
                        code: "invalid_version_code",
                        text: "version_code must be an integer.".into(),
                        details: None,
                    })?;
                    version_code = Some(parsed);
                }
            }
            "release_notes" => {
                let text = field.text().await.map_err(|_| AppError::BadRequest {
                    code: "invalid_multipart",
                    text: "Invalid release_notes field.".into(),
                    details: None,
                })?;
                if !text.trim().is_empty() {
                    release_notes = Some(text);
                }
            }
            "channel" => {
                let text = field.text().await.map_err(|_| AppError::BadRequest {
                    code: "invalid_multipart",
                    text: "Invalid channel field.".into(),
                    details: None,
                })?;
                if !text.trim().is_empty() {
                    channel = Some(text.trim().to_owned());
                }
            }
            "activate" => {
                let text = field.text().await.map_err(|_| AppError::BadRequest {
                    code: "invalid_multipart",
                    text: "Invalid activate field.".into(),
                    details: None,
                })?;
                activate = match text.trim() {
                    "true" | "1" | "" => true,
                    "false" | "0" => false,
                    _ => {
                        return Err(AppError::BadRequest {
                            code: "invalid_activate",
                            text: "activate must be true or false.".into(),
                            details: None,
                        });
                    }
                };
            }
            _ => {}
        }
    }

    let version = version.ok_or_else(|| AppError::BadRequest {
        code: "missing_version",
        text: "version field is required.".into(),
        details: None,
    })?;
    let bytes = file_bytes.ok_or_else(|| AppError::BadRequest {
        code: "missing_file",
        text: "file field is required.".into(),
        details: None,
    })?;
    let filename = filename.unwrap_or_else(|| platform.default_filename().to_owned());

    let record = svc::upload_and_create(
        db,
        media,
        CreateReleaseInput {
            platform,
            version,
            filename,
            bytes,
            version_code,
            release_notes,
            channel,
            activate,
            created_by,
        },
    )
    .await?;

    Ok(json_envelope(
        StatusCode::CREATED,
        "release_uploaded",
        "Release uploaded.",
        None,
        serde_json::json!({ "release": AdminReleaseView::from_record(record, platform) }),
    ))
}

pub async fn admin_activate(
    State(state): State<Arc<AppState>>,
    Path((platform, release_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    require_admin(&state, &headers).await?;
    let db = state.require_db()?;
    let platform = parse_platform(&platform)?;
    let record = dal::activate(db, platform, &release_id).await?;
    Ok(json_envelope(
        StatusCode::OK,
        "release_activated",
        "Release activated.",
        None,
        serde_json::json!({ "release": AdminReleaseView::from_record(record, platform) }),
    ))
}

pub async fn admin_delete(
    State(state): State<Arc<AppState>>,
    Path((platform, release_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<StatusCode, AppError> {
    require_admin(&state, &headers).await?;
    let db = state.require_db()?;
    let platform = parse_platform(&platform)?;
    svc::delete_release(db, state.media.as_deref(), platform, &release_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
