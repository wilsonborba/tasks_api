//! Domain models for multi-platform application release artifacts and availability metadata.

use serde::Serialize;

pub const APP_RELEASE_ALBUM: &str = "app-releases";

/// Supported target platforms for Tasks binary downloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReleasePlatform {
    Android,
    LinuxX64,
    Macos,
    Ios,
}

impl ReleasePlatform {
    pub const ALL: [Self; 4] = [Self::Android, Self::LinuxX64, Self::Macos, Self::Ios];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "android" => Some(Self::Android),
            "linux-x64" => Some(Self::LinuxX64),
            "macos" => Some(Self::Macos),
            "ios" => Some(Self::Ios),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Android => "android",
            Self::LinuxX64 => "linux-x64",
            Self::Macos => "macos",
            Self::Ios => "ios",
        }
    }

    pub fn allowed_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Android => &[".apk"],
            Self::LinuxX64 => &[".tar.gz"],
            Self::Macos => &[".dmg", ".zip"],
            Self::Ios => &[".ipa"],
        }
    }

    pub fn default_filename(self) -> &'static str {
        match self {
            Self::Android => "tasks-android.apk",
            Self::LinuxX64 => "tasks-linux-x64.tar.gz",
            Self::Macos => "tasks-macos-universal.dmg",
            Self::Ios => "tasks-ios-universal-manual.ipa",
        }
    }

    pub fn content_type_for(self, filename: &str) -> &'static str {
        match self {
            Self::Android => "application/vnd.android.package-archive",
            Self::LinuxX64 => "application/gzip",
            Self::Macos => {
                if filename.ends_with(".dmg") {
                    "application/x-apple-diskimage"
                } else {
                    "application/zip"
                }
            }
            Self::Ios => "application/octet-stream",
        }
    }

    pub fn download_path_for(self, filename: Option<&str>) -> &'static str {
        match self {
            Self::Android => "/downloads/android/apk",
            Self::LinuxX64 => "/downloads/linux-x64/tar.gz",
            Self::Macos => {
                if filename.is_some_and(|name| name.ends_with(".dmg")) {
                    "/downloads/macos/installer.dmg"
                } else {
                    "/downloads/macos/development.zip"
                }
            }
            Self::Ios => "/downloads/ios/manual.ipa",
        }
    }

    pub fn matches_github_asset(self, name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        match self {
            Self::Android => lower.starts_with("tasks-") && lower.ends_with(".apk"),
            Self::LinuxX64 => lower.starts_with("tasks-") && lower.ends_with("linux-x64.tar.gz"),
            Self::Macos => {
                lower.starts_with("tasks-")
                    && (lower.ends_with(".dmg") || lower.ends_with("-macos-universal-development.zip"))
            }
            Self::Ios => lower.starts_with("tasks-") && lower.ends_with("-manual.ipa"),
        }
    }
}

/// Public release availability metadata returned by `/downloads/{platform}`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DownloadAvailability {
    pub available: bool,
    pub version: Option<String>,
    pub filename: Option<String>,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    pub download_path: &'static str,
    pub source: Option<&'static str>,
}

/// Persisted release catalog row backed by FSM binary storage.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AppReleaseRecord {
    pub release_id: String,
    pub platform: String,
    pub version: String,
    pub fsm_key: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub filename: String,
    pub is_active: bool,
    pub version_code: Option<i64>,
    pub release_notes: Option<String>,
    pub channel: Option<String>,
    pub created_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Input parameters for persisting a new verified release record.
pub struct NewAppRelease {
    pub release_id: String,
    pub platform: ReleasePlatform,
    pub version: String,
    pub fsm_key: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub filename: String,
    pub activate: bool,
    pub version_code: Option<i64>,
    pub release_notes: Option<String>,
    pub channel: Option<String>,
    pub created_by: Option<String>,
}

/// Input payload for validating and uploading a binary release to FSM.
pub struct CreateReleaseInput {
    pub platform: ReleasePlatform,
    pub version: String,
    pub filename: String,
    pub bytes: Vec<u8>,
    pub version_code: Option<i64>,
    pub release_notes: Option<String>,
    pub channel: Option<String>,
    pub activate: bool,
    pub created_by: Option<String>,
}

/// Resolved GitHub Releases asset metadata for fallback proxying.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubAssetMeta {
    pub platform: ReleasePlatform,
    pub is_dmg: bool,
    pub prerelease: bool,
    pub version: String,
    pub filename: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub download_url: String,
}
