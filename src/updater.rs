//! Pure-Rust GitHub Releases update checker & self-updater (Stable & Nightly channels).
//!
//! Queries GitHub Releases for `jamesbrink/burnrate`, compares semantic versions
//! (and commit SHAs / timestamps / release IDs for rolling Nightly builds),
//! streams the matching platform archive with strict HTTPS + redirect host
//! validation and SHA-256 verification, verifies macOS code signatures &
//! Developer ID team requirements or Linux ELF headers, performs an atomic swap
//! with rollback on failure, and spawns a detached relauncher so Burnrate
//! reloads seamlessly into the new version.

use std::{
    fs,
    io::{BufWriter, Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use reqwest::{Client, redirect};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

use crate::{
    config,
    models::{UpdateChannel, UpdateInfo},
};

const RELEASES_API: &str = "https://api.github.com/repos/jamesbrink/burnrate/releases?per_page=15";
const USER_AGENT: &str = concat!("burnrate/", env!("CARGO_PKG_VERSION"));
const CHECK_TIMEOUT: Duration = Duration::from_secs(12);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_UPDATE_BYTES: u64 = 250 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 64 * 1024;
const MAX_REDIRECT_HOPS: usize = 10;
const PROGRESS_EMIT_BYTES: u64 = 256 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(100);
const LAST_INSTALLED_MARKER_FILE: &str = "last-installed-update.json";
#[cfg(any(target_os = "macos", test))]
const BUNDLE_IDENTIFIER: &str = "com.jamesbrink.burnrate";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InstallTarget {
    /// macOS `.app` bundle (e.g. `/Applications/Burnrate.app`).
    #[cfg(any(target_os = "macos", test))]
    MacOsAppBundle { app_bundle: PathBuf },
    /// Standalone executable binary (Linux or unbundled macOS binary).
    StandaloneBinary { executable: PathBuf },
}

impl InstallTarget {
    pub(crate) fn display_path(&self) -> PathBuf {
        match self {
            #[cfg(any(target_os = "macos", test))]
            Self::MacOsAppBundle { app_bundle } => app_bundle.clone(),
            Self::StandaloneBinary { executable } => executable.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SelfUpdateCapability {
    Supported(InstallTarget),
    Unsupported { reason: String },
}

impl SelfUpdateCapability {
    pub(crate) fn target(&self) -> Option<&InstallTarget> {
        match self {
            Self::Supported(target) => Some(target),
            Self::Unsupported { .. } => None,
        }
    }

    pub(crate) fn unsupported_reason(&self) -> Option<&str> {
        match self {
            Self::Supported(_) => None,
            Self::Unsupported { reason } => Some(reason.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UpdatePhase {
    CheckingChecksum,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Verifying,
    Installing,
    Restarting,
}

impl UpdatePhase {
    pub(crate) fn label(&self, version_display: &str) -> String {
        match self {
            Self::CheckingChecksum => format!("Preparing update {version_display}…"),
            Self::Downloading {
                downloaded_bytes,
                total_bytes,
            } => {
                let dl_mb = *downloaded_bytes as f64 / (1024.0 * 1024.0);
                if let Some(total) = total_bytes.filter(|&t| t > 0) {
                    let total_mb = total as f64 / (1024.0 * 1024.0);
                    let pct = ((*downloaded_bytes as f64 / total as f64) * 100.0).clamp(0.0, 100.0);
                    format!(
                        "Downloading {version_display}… {pct:.0}% ({dl_mb:.1} / {total_mb:.1} MB)"
                    )
                } else {
                    format!("Downloading {version_display}… {dl_mb:.1} MB")
                }
            }
            Self::Verifying => format!("Verifying {version_display} signature & checksum…"),
            Self::Installing => format!("Installing {version_display}…"),
            Self::Restarting => format!("Restarting into {version_display}…"),
        }
    }

    pub(crate) fn progress_fraction(&self) -> Option<f32> {
        match self {
            Self::CheckingChecksum => Some(0.04),
            Self::Downloading {
                downloaded_bytes,
                total_bytes,
            } => total_bytes
                .filter(|&t| t > 0)
                .map(|t| 0.05 + ((*downloaded_bytes as f32 / t as f32).clamp(0.0, 1.0) * 0.75)),
            Self::Verifying => Some(0.86),
            Self::Installing => Some(0.94),
            Self::Restarting => Some(1.0),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PreparedRelaunch {
    pub target: InstallTarget,
    pub backup_path: PathBuf,
    pub version_display: String,
    #[allow(dead_code)]
    pub release_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstalledUpdateMarker {
    release_id: String,
    version: String,
    installed_at: String,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    target_commitish: Option<String>,
    draft: bool,
    prerelease: bool,
    html_url: String,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    digest: Option<String>,
}

pub(crate) fn build_git_sha() -> &'static str {
    option_env!("BURNRATE_GIT_SHA").unwrap_or("")
}

/// Development/QA override hook — compiled OUT of production release binaries
/// unless explicitly built with `--features test-updater-override` or debug mode.
#[cfg(any(debug_assertions, feature = "test-updater-override"))]
fn dev_self_update_allowed() -> bool {
    std::env::var_os("BURNRATE_ALLOW_DEV_SELF_UPDATE")
        .is_some_and(|v| !v.is_empty() && v != "0" && v != "false")
}

#[cfg(not(any(debug_assertions, feature = "test-updater-override")))]
fn dev_self_update_allowed() -> bool {
    false
}

fn resolved_releases_api_url() -> (String, bool) {
    #[cfg(any(debug_assertions, feature = "test-updater-override"))]
    if dev_self_update_allowed()
        && let Ok(override_url) = std::env::var("BURNRATE_UPDATE_API_URL")
        && let Ok(parsed) = Url::parse(override_url.trim())
        && is_loopback_host(parsed.host_str())
    {
        return (parsed.to_string(), true);
    }
    (RELEASES_API.to_string(), false)
}

pub(crate) fn self_update_capability() -> SelfUpdateCapability {
    let Ok(exe) = std::env::current_exe() else {
        return SelfUpdateCapability::Unsupported {
            reason: "Could not resolve the running Burnrate executable path.".to_string(),
        };
    };
    detect_capability_for(
        &exe,
        cfg!(debug_assertions),
        dev_self_update_allowed(),
        std::env::consts::OS,
    )
}

fn detect_capability_for(
    exe_path: &Path,
    is_debug_build: bool,
    allow_dev: bool,
    os: &str,
) -> SelfUpdateCapability {
    let canonical = fs::canonicalize(exe_path).unwrap_or_else(|_| exe_path.to_path_buf());
    let exe_str = exe_path.to_string_lossy();
    let canon_str = canonical.to_string_lossy();

    if exe_str.starts_with("/nix/store/") || canon_str.starts_with("/nix/store/") {
        return SelfUpdateCapability::Unsupported {
            reason: "Installed via Nix — update through your Nix flake or profile.".to_string(),
        };
    }
    if canon_str.contains("/Cellar/") {
        return SelfUpdateCapability::Unsupported {
            reason: "Installed via Homebrew — update with `brew upgrade burnrate`.".to_string(),
        };
    }

    if is_debug_build && !allow_dev {
        return SelfUpdateCapability::Unsupported {
            reason: "Development build — automatic self-update is disabled.".to_string(),
        };
    }

    let in_cargo_target_root = (canon_str.contains("/target/debug/")
        || canon_str.contains("/target/release/"))
        && !canon_str.contains(".app/Contents/MacOS/");
    if in_cargo_target_root && !allow_dev {
        return SelfUpdateCapability::Unsupported {
            reason:
                "Running from a local Cargo build directory — automatic self-update is disabled."
                    .to_string(),
        };
    }

    if os == "macos" {
        if exe_str.contains("/AppTranslocation/") || canon_str.contains("/AppTranslocation/") {
            return SelfUpdateCapability::Unsupported {
                reason: "Running from macOS App Translocation — move Burnrate.app to /Applications to enable automatic updates.".to_string(),
            };
        }
        if exe_str.starts_with("/Volumes/") || canon_str.starts_with("/Volumes/") {
            return SelfUpdateCapability::Unsupported {
                reason: "Running directly from a mounted disk image — move Burnrate.app to /Applications to enable automatic updates.".to_string(),
            };
        }

        if let Some(app_bundle) = macos_app_bundle_for_exe(&canonical) {
            let Some(parent) = app_bundle.parent() else {
                return SelfUpdateCapability::Unsupported {
                    reason: "Burnrate.app has no writable parent folder.".to_string(),
                };
            };
            // Renaming Burnrate.app in place requires write permission on the parent
            // directory (e.g. /Applications) — never write inside the signed .app bundle!
            if !is_dir_writable(parent) {
                return SelfUpdateCapability::Unsupported {
                    reason: format!(
                        "Cannot write to {} — move Burnrate.app to a writable Applications folder or update manually.",
                        parent.display()
                    ),
                };
            }
            #[cfg(any(target_os = "macos", test))]
            return SelfUpdateCapability::Supported(InstallTarget::MacOsAppBundle { app_bundle });
        }
    }

    if os != "macos" && os != "linux" {
        return SelfUpdateCapability::Unsupported {
            reason: format!("In-app self-update is not supported on {os} yet."),
        };
    }

    let Some(parent) = canonical.parent() else {
        return SelfUpdateCapability::Unsupported {
            reason: "Cannot determine Burnrate installation directory.".to_string(),
        };
    };
    if !is_dir_writable(parent) {
        return SelfUpdateCapability::Unsupported {
            reason: format!(
                "Cannot write to {} — update with your package manager or move Burnrate to a user-writable folder.",
                parent.display()
            ),
        };
    }

    SelfUpdateCapability::Supported(InstallTarget::StandaloneBinary {
        executable: canonical,
    })
}

fn macos_app_bundle_for_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    let name = app_dir.file_name()?.to_str()?;
    if name.ends_with(".app") {
        Some(app_dir.to_path_buf())
    } else {
        None
    }
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(
        ".burnrate-write-probe-{}-{}",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Best-effort cleanup of stale `.Burnrate.app.bak-*` / `.burnrate.bak-*`
/// backup artifacts left behind if a previous reloader was interrupted.
pub(crate) fn cleanup_stale_backups(target: &InstallTarget) {
    let target_path = target.display_path();
    let Some(parent) = target_path.parent() else {
        return;
    };
    let prefix = match target {
        #[cfg(any(target_os = "macos", test))]
        InstallTarget::MacOsAppBundle { .. } => ".Burnrate.app.bak-",
        InstallTarget::StandaloneBinary { .. } => ".burnrate.bak-",
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(name_str) = name.to_str()
            && name_str.starts_with(prefix)
        {
            remove_backup_path(&entry.path());
        }
    }
}

pub(crate) fn remove_backup_path(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
            let _ = fs::remove_dir_all(path);
        } else {
            let _ = fs::remove_file(path);
        }
    }
}

fn build_http_client(timeout: Duration, allow_loopback: bool) -> Result<Client> {
    let policy = redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("too many HTTP redirects during update");
        }
        match validate_download_url(attempt.url().as_str(), allow_loopback) {
            Ok(_) => attempt.follow(),
            Err(err) => attempt.error(format!("blocked unsafe redirect: {err}")),
        }
    });
    Client::builder()
        .timeout(timeout)
        .https_only(!allow_loopback)
        .redirect(policy)
        .build()
        .context("failed to build updater HTTP client")
}

pub(crate) async fn check_for_updates(channel: UpdateChannel) -> Result<Option<UpdateInfo>> {
    let (api_url, allow_loopback) = resolved_releases_api_url();
    let last_installed = load_last_installed_marker().map(|m| m.release_id);
    check_for_updates_from(
        &api_url,
        channel,
        env!("CARGO_PKG_VERSION"),
        build_git_sha(),
        last_installed.as_deref(),
        allow_loopback,
    )
    .await
}

async fn check_for_updates_from(
    api_url: &str,
    channel: UpdateChannel,
    current_version: &str,
    current_git_sha: &str,
    last_installed_release_id: Option<&str>,
    allow_loopback: bool,
) -> Result<Option<UpdateInfo>> {
    validate_download_url(api_url, allow_loopback)?;
    let client = build_http_client(CHECK_TIMEOUT, allow_loopback)?;
    let resp = client
        .get(api_url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("failed to reach GitHub Releases")?;

    if !resp.status().is_success() {
        bail!("GitHub Releases returned {}", resp.status());
    }

    let releases: Vec<GhRelease> = resp
        .json()
        .await
        .context("failed to decode GitHub Releases payload")?;

    Ok(select_update_with_context(
        &releases,
        channel,
        current_version,
        current_git_sha,
        last_installed_release_id,
        std::env::consts::OS,
        std::env::consts::ARCH,
    ))
}

fn select_update_with_context(
    releases: &[GhRelease],
    channel: UpdateChannel,
    current_version: &str,
    current_git_sha: &str,
    last_installed_release_id: Option<&str>,
    os: &str,
    arch: &str,
) -> Option<UpdateInfo> {
    let current = Version::parse(current_version.trim_start_matches('v')).ok()?;

    // Track the newest published_at timestamp among non-draft semver releases at or
    // above the running version so an older rolling `nightly` release can NEVER
    // downgrade a user who is already on a newer stable release (which could also
    // break forward-only SQLite schema versions!).
    let newest_current_or_higher_semver_published: Option<&str> = releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter(|r| parse_release_version(&r.tag_name).is_some_and(|v| v >= current))
        .filter_map(|r| r.published_at.as_deref())
        .max();

    let mut candidates: Vec<&GhRelease> = releases
        .iter()
        .filter(|r| !r.draft && r.tag_name != "nightly-staging")
        .filter(|r| match channel {
            UpdateChannel::Stable => !r.prerelease,
            UpdateChannel::Nightly => {
                !r.prerelease || r.tag_name == "nightly" || r.tag_name.starts_with("nightly-")
            }
        })
        .collect();

    candidates.sort_by(|a, b| b.published_at.cmp(&a.published_at));

    let mut fallback_without_asset: Option<UpdateInfo> = None;

    for release in candidates {
        let candidate_ver = parse_release_version(&release.tag_name);
        let nightly_sha = if release.tag_name == "nightly" {
            extract_nightly_sha(release)
        } else {
            None
        };
        let release_id = compute_release_id(release, nightly_sha.as_deref());

        if last_installed_release_id.is_some_and(|id| id == release_id) {
            continue;
        }

        let is_newer = match (channel, candidate_ver) {
            (_, Some(v)) => v > current,
            (UpdateChannel::Nightly, None) if release.tag_name == "nightly" => {
                let matches_running_sha = nightly_sha
                    .as_deref()
                    .is_some_and(|sha| shas_match(sha, current_git_sha));
                let older_than_current_stable = match (
                    release.published_at.as_deref(),
                    newest_current_or_higher_semver_published,
                ) {
                    (Some(nightly_pub), Some(stable_pub)) => nightly_pub <= stable_pub,
                    _ => false,
                };
                !matches_running_sha && !older_than_current_stable
            }
            _ => false,
        };
        if !is_newer {
            continue;
        }

        let version_display = if release.tag_name == "nightly" {
            match nightly_sha.as_deref() {
                Some(sha) => format!("nightly ({})", &sha[..sha.len().min(7)]),
                None => "nightly".to_string(),
            }
        } else {
            release
                .tag_name
                .strip_prefix('v')
                .unwrap_or(&release.tag_name)
                .to_string()
        };

        let picked = pick_platform_asset_for(&release.assets, os, arch);
        let info = UpdateInfo {
            version: version_display,
            release_id,
            current_version: current_version.to_string(),
            body: release.body.clone().filter(|b| !b.trim().is_empty()),
            date: release.published_at.clone(),
            release_url: release.html_url.clone(),
            download_url: picked.as_ref().map(|p| p.download_url.clone()),
            asset_name: picked.as_ref().map(|p| p.asset_name.clone()),
            asset_size: picked.as_ref().and_then(|p| p.asset_size),
            sha256: picked.as_ref().and_then(|p| p.sha256.clone()),
            sha256_url: picked.as_ref().and_then(|p| p.sha256_url.clone()),
        };

        // Prefer a candidate that actually ships a compatible asset for this OS/arch
        // (e.g. so a Linux user on Nightly isn't shadowed by a macOS-only nightly tag).
        if info.download_url.is_some() {
            return Some(info);
        }
        if fallback_without_asset.is_none() {
            fallback_without_asset = Some(info);
        }
    }

    fallback_without_asset
}

fn compute_release_id(release: &GhRelease, nightly_sha: Option<&str>) -> String {
    if release.tag_name == "nightly" {
        let mut parts = vec!["nightly".to_string()];
        if let Some(sha) = nightly_sha {
            parts.push(sha[..sha.len().min(12)].to_ascii_lowercase());
        }
        if let Some(pub_at) = release.published_at.as_deref() {
            parts.push(pub_at.to_string());
        }
        parts.join("@")
    } else {
        release.tag_name.clone()
    }
}

fn shas_match(candidate: &str, running: &str) -> bool {
    let a = candidate.trim().to_ascii_lowercase();
    let b = running.trim().to_ascii_lowercase();
    if a.len() < 7 || b.len() < 7 {
        return false;
    }
    a.starts_with(&b) || b.starts_with(&a)
}

fn extract_nightly_sha(release: &GhRelease) -> Option<String> {
    if let Some(commitish) = release.target_commitish.as_deref()
        && is_git_hex_sha(commitish)
    {
        return Some(commitish.to_ascii_lowercase());
    }
    for source in [release.name.as_deref(), release.body.as_deref()]
        .into_iter()
        .flatten()
    {
        for chunk in source.split('(').skip(1) {
            if let Some(inside) = chunk.split(')').next() {
                let candidate = inside.trim().trim_matches('`');
                if is_git_hex_sha(candidate) {
                    return Some(candidate.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

fn is_git_hex_sha(s: &str) -> bool {
    let trimmed = s.trim();
    (7..=40).contains(&trimmed.len()) && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_release_version(tag: &str) -> Option<Version> {
    let trimmed = tag.trim().trim_start_matches('v');
    Version::parse(trimmed).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PickedAsset {
    asset_name: String,
    download_url: String,
    asset_size: Option<u64>,
    sha256: Option<String>,
    sha256_url: Option<String>,
}

fn is_checksum_or_sig(lower_name: &str) -> bool {
    lower_name.ends_with(".sha256")
        || lower_name.ends_with(".sha512")
        || lower_name.ends_with(".sig")
        || lower_name.ends_with(".asc")
        || lower_name.ends_with(".txt")
}

fn pick_platform_asset_for(assets: &[GhAsset], os: &str, arch: &str) -> Option<PickedAsset> {
    let candidates: Vec<&GhAsset> = assets
        .iter()
        .filter(|a| !is_checksum_or_sig(&a.name.to_ascii_lowercase()))
        .collect();

    // Prefer `.app.tar.gz` on macOS for instant mount-free updates, with `.dmg`
    // as a full-featured fallback for releases that only ship a disk image.
    let (ext_priority, arch_tokens, forbidden_os_tokens): (&[&str], &[&str], &[&str]) = match os {
        "macos" => (
            &[".app.tar.gz", ".dmg"],
            if arch == "aarch64" {
                &["arm64", "aarch64", "universal"]
            } else {
                &["x86_64", "x64", "amd64", "universal"]
            },
            &["linux", "windows", "win32", "win64"],
        ),
        "linux" => (
            &[".tar.gz", ".appimage"],
            if arch == "aarch64" {
                &["aarch64", "arm64"]
            } else {
                &["x86_64", "amd64"]
            },
            &[
                "darwin", "macos", "osx", "apple", "windows", "win32", "win64",
            ],
        ),
        "windows" => (
            &[".msi", ".exe", ".zip"],
            if arch == "aarch64" {
                &["aarch64", "arm64"]
            } else {
                &["x86_64", "x64", "amd64"]
            },
            &["darwin", "macos", "linux"],
        ),
        _ => (&[], &[], &[]),
    };

    for ext in ext_priority {
        if let Some(asset) = candidates.iter().find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.ends_with(ext)
                && !forbidden_os_tokens.iter().any(|bad| lower.contains(bad))
                && arch_tokens.iter().any(|t| lower.contains(t))
        }) {
            let expected_sha_name = format!("{}.sha256", asset.name.to_ascii_lowercase());
            let sha256_url = assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase() == expected_sha_name)
                .map(|a| a.browser_download_url.clone());
            let sha256 = asset
                .digest
                .as_deref()
                .and_then(parse_github_digest)
                .map(str::to_string);
            return Some(PickedAsset {
                asset_name: asset.name.clone(),
                download_url: asset.browser_download_url.clone(),
                asset_size: asset.size,
                sha256,
                sha256_url,
            });
        }
    }
    None
}

fn parse_github_digest(digest: &str) -> Option<&str> {
    let hex = digest.trim().strip_prefix("sha256:")?;
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex)
    } else {
        None
    }
}

fn parse_sha256_text(text: &str) -> Result<String> {
    let token = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .and_then(|line| line.split_whitespace().next())
        .ok_or_else(|| anyhow!("checksum file was empty"))?;
    let lowered = token.to_ascii_lowercase();
    if lowered.len() != 64 || !lowered.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid SHA-256 checksum format in release asset");
    }
    Ok(lowered)
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("127.0.0.1" | "localhost" | "::1" | "[::1]"))
}

fn validate_download_url(raw: &str, allow_loopback: bool) -> Result<Url> {
    let parsed = Url::parse(raw).context("invalid update download URL")?;
    let host = parsed.host_str().unwrap_or("");
    if allow_loopback && is_loopback_host(Some(host)) {
        if parsed.scheme() == "http" || parsed.scheme() == "https" {
            return Ok(parsed);
        }
        bail!(
            "unsupported URL scheme for loopback update: {}",
            parsed.scheme()
        );
    }
    if parsed.scheme() != "https" {
        bail!("refusing non-HTTPS update URL");
    }
    let trusted_host = host.eq_ignore_ascii_case("github.com")
        || host.eq_ignore_ascii_case("api.github.com")
        || host
            .to_ascii_lowercase()
            .ends_with(".githubusercontent.com");
    if !trusted_host {
        bail!("refusing update download from untrusted host: {host}");
    }
    Ok(parsed)
}

/// Downloads, verifies, extracts, validates, and atomically swaps the installed
/// Burnrate bundle/binary with rollback protection. Does NOT exit the process;
/// call `spawn_relauncher` and close the UI cleanly once this returns `Ok`.
pub(crate) async fn download_and_install_update(
    update: &UpdateInfo,
    target: &InstallTarget,
    on_progress: impl Fn(UpdatePhase) + Send + Sync,
) -> Result<PreparedRelaunch> {
    let (_, allow_loopback) = resolved_releases_api_url();
    let marker_path = last_installed_marker_path().ok();
    download_and_install_update_inner(
        update,
        target,
        allow_loopback,
        marker_path.as_deref(),
        on_progress,
    )
    .await
}

async fn download_and_install_update_inner(
    update: &UpdateInfo,
    target: &InstallTarget,
    allow_loopback: bool,
    marker_path: Option<&Path>,
    on_progress: impl Fn(UpdatePhase) + Send + Sync,
) -> Result<PreparedRelaunch> {
    let download_url = update
        .download_url
        .as_deref()
        .ok_or_else(|| anyhow!("No compatible download asset found for this platform."))?;
    let validated_dl = validate_download_url(download_url, allow_loopback)?;

    let client = build_http_client(DOWNLOAD_TIMEOUT, allow_loopback)?;

    // 1. Resolve expected SHA-256 checksum before downloading payload.
    on_progress(UpdatePhase::CheckingChecksum);
    let expected_sha256 = resolve_expected_sha256(&client, update, allow_loopback).await?;

    // 2. Prepare private staging workspace (cleaned up automatically on drop).
    let staging = StagingDir::create()?;
    let payload_name = update
        .asset_name
        .as_deref()
        .and_then(|n| Path::new(n).file_name().and_then(|f| f.to_str()))
        .unwrap_or("update-payload");
    let payload_path = staging.path().join(payload_name);

    // 3. Stream download with incremental SHA-256 verification and progress updates.
    stream_and_verify_download(
        &client,
        validated_dl,
        &payload_path,
        &expected_sha256,
        update.asset_size,
        &on_progress,
    )
    .await?;

    // 4. Extract, verify code signature / binary format, and atomically swap.
    on_progress(UpdatePhase::Verifying);
    let extracted_root = staging.path().join("extracted");
    fs::create_dir_all(&extracted_root).context("failed to create extraction staging directory")?;

    let prepared = match target {
        #[cfg(any(target_os = "macos", test))]
        InstallTarget::MacOsAppBundle { app_bundle } => {
            let extracted_app = extract_macos_app(&payload_path, &extracted_root)?;
            #[cfg(target_os = "macos")]
            verify_macos_app_bundle(&extracted_app, Some(app_bundle))?;
            on_progress(UpdatePhase::Installing);
            let backup_path = swap_macos_app_bundle(&extracted_app, app_bundle)?;
            PreparedRelaunch {
                target: target.clone(),
                backup_path,
                version_display: update.display_version(),
                release_id: update.release_id.clone(),
            }
        }
        InstallTarget::StandaloneBinary { executable } => {
            let extracted_bin = extract_standalone_binary(
                &payload_path,
                &extracted_root,
                std::env::consts::OS,
                executable,
            )?;
            verify_standalone_binary(&extracted_bin, std::env::consts::OS, std::env::consts::ARCH)?;
            on_progress(UpdatePhase::Installing);
            let backup_path = swap_standalone_binary(&extracted_bin, executable)?;
            PreparedRelaunch {
                target: target.clone(),
                backup_path,
                version_display: update.display_version(),
                release_id: update.release_id.clone(),
            }
        }
    };

    // Best-effort marker persistence so rolling Nightly (or mis-tagged) builds never loop.
    if let Some(path) = marker_path {
        let _ = save_last_installed_marker_at(
            path,
            &InstalledUpdateMarker {
                release_id: update.release_id.clone(),
                version: update.version.clone(),
                installed_at: Utc::now().to_rfc3339(),
            },
        );
    }

    Ok(prepared)
}

async fn resolve_expected_sha256(
    client: &Client,
    update: &UpdateInfo,
    allow_loopback: bool,
) -> Result<String> {
    let digest_from_api = update
        .sha256
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()));

    let digest_from_file = if let Some(sha_url) = update.sha256_url.as_deref() {
        let validated = validate_download_url(sha_url, allow_loopback)?;
        let mut resp = client
            .get(validated)
            .header("User-Agent", USER_AGENT)
            .send()
            .await
            .context("failed to download release SHA-256 checksum")?;
        if !resp.status().is_success() {
            bail!("checksum download returned HTTP {}", resp.status());
        }
        let mut buf = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .context("failed reading release SHA-256 checksum")?
        {
            if buf.len().saturating_add(chunk.len()) > MAX_CHECKSUM_BYTES {
                bail!("checksum file exceeded maximum allowed size");
            }
            buf.extend_from_slice(&chunk);
        }
        let body = String::from_utf8(buf).context("checksum file was not valid UTF-8")?;
        Some(parse_sha256_text(&body)?)
    } else {
        None
    };

    match (digest_from_api, digest_from_file) {
        (Some(api_sha), Some(file_sha)) => {
            if api_sha != file_sha {
                bail!("release SHA-256 metadata disagreed with .sha256 checksum file");
            }
            Ok(api_sha)
        }
        (Some(sha), None) | (None, Some(sha)) => Ok(sha),
        (None, None) => {
            bail!("Release does not provide a SHA-256 checksum; refusing unverified auto-update.")
        }
    }
}

async fn stream_and_verify_download(
    client: &Client,
    url: Url,
    dest_path: &Path,
    expected_sha256: &str,
    hint_size: Option<u64>,
    on_progress: &impl Fn(UpdatePhase),
) -> Result<()> {
    let mut resp = client
        .get(url)
        .header("User-Agent", USER_AGENT)
        .send()
        .await
        .context("failed to download update archive")?;

    if !resp.status().is_success() {
        bail!("update download returned HTTP {}", resp.status());
    }

    let total_bytes = resp.content_length().or(hint_size);
    if let Some(total) = total_bytes
        && total > MAX_UPDATE_BYTES
    {
        bail!(
            "update archive ({total} bytes) exceeds maximum allowed size ({MAX_UPDATE_BYTES} bytes)"
        );
    }

    on_progress(UpdatePhase::Downloading {
        downloaded_bytes: 0,
        total_bytes,
    });

    let file = fs::File::create(dest_path)
        .with_context(|| format!("failed to create staging file {}", dest_path.display()))?;
    let mut writer = BufWriter::new(file);
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emit_bytes: u64 = 0;
    let mut last_emit_time = Instant::now();

    while let Some(chunk) = resp
        .chunk()
        .await
        .context("network error while downloading update")?
    {
        downloaded = downloaded
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| anyhow!("download size overflow"))?;
        if downloaded > MAX_UPDATE_BYTES {
            bail!("update download exceeded maximum allowed size ({MAX_UPDATE_BYTES} bytes)");
        }
        writer
            .write_all(&chunk)
            .context("failed writing update chunk to disk")?;
        hasher.update(&chunk);

        if downloaded.saturating_sub(last_emit_bytes) >= PROGRESS_EMIT_BYTES
            || last_emit_time.elapsed() >= PROGRESS_EMIT_INTERVAL
        {
            last_emit_bytes = downloaded;
            last_emit_time = Instant::now();
            on_progress(UpdatePhase::Downloading {
                downloaded_bytes: downloaded,
                total_bytes,
            });
        }
    }

    writer.flush().context("failed flushing update archive")?;
    let actual_sha256 = hex_lower(&hasher.finalize());
    if actual_sha256 != expected_sha256 {
        bail!(
            "downloaded update failed SHA-256 verification (expected {}, got {})",
            &expected_sha256[..12],
            &actual_sha256[..12]
        );
    }

    on_progress(UpdatePhase::Downloading {
        downloaded_bytes: downloaded,
        total_bytes: total_bytes.or(Some(downloaded)),
    });
    Ok(())
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn tar_binary() -> &'static str {
    if cfg!(target_os = "macos") {
        "/usr/bin/tar"
    } else {
        "tar"
    }
}

fn validate_tar_archive(archive_path: &Path) -> Result<()> {
    // 1. Validate raw entry paths (zero traversal / absolute paths).
    let names_out = Command::new(tar_binary())
        .args(["-tzf"])
        .arg(archive_path)
        .output()
        .context("failed to inspect update tar archive")?;
    if !names_out.status.success() {
        bail!(
            "failed to list update tar archive: {}",
            String::from_utf8_lossy(&names_out.stderr).trim()
        );
    }
    let listing = String::from_utf8_lossy(&names_out.stdout);
    let mut saw_entry = false;
    for raw_line in listing.lines() {
        let entry = raw_line.trim();
        if entry.is_empty() {
            continue;
        }
        saw_entry = true;
        validate_relative_archive_path(entry)?;
    }
    if !saw_entry {
        bail!("update archive is empty");
    }

    // 2. Inspect entry types & link targets BEFORE extraction so symlinks,
    // hardlinks, or special devices can NEVER write outside `dest_dir` during tar -x.
    let verbose_out = Command::new(tar_binary())
        .args(["-tvzf"])
        .arg(archive_path)
        .output()
        .context("failed to inspect update tar entry types")?;
    if !verbose_out.status.success() {
        bail!(
            "failed to inspect tar entry metadata: {}",
            String::from_utf8_lossy(&verbose_out.stderr).trim()
        );
    }
    for line in String::from_utf8_lossy(&verbose_out.stdout).lines() {
        let trimmed = line.trim_start();
        let Some(kind) = trimmed.chars().next() else {
            continue;
        };
        match kind {
            '-' | 'd' => {}
            'l' => {
                // Only allow relative intra-archive symlinks with no `..` traversal.
                let Some((_, target)) = trimmed.rsplit_once(" -> ") else {
                    bail!("update archive contains unparseable symlink entry: {trimmed}");
                };
                validate_relative_archive_path(target.trim())?;
            }
            'h' | 'c' | 'b' | 'p' => {
                bail!("update archive contains disallowed entry type ({kind}): {trimmed}");
            }
            other => {
                bail!("update archive contains unknown entry type ({other}): {trimmed}");
            }
        }
    }
    Ok(())
}

fn validate_relative_archive_path(entry: &str) -> Result<()> {
    if entry.is_empty() || entry.starts_with('/') {
        bail!("update archive contains unsafe absolute path: {entry}");
    }
    for comp in Path::new(entry).components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            bail!("update archive contains unsafe path traversal entry: {entry}");
        }
    }
    Ok(())
}

fn extract_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    validate_tar_archive(archive_path)?;
    let status = Command::new(tar_binary())
        .args(["-xzf"])
        .arg(archive_path)
        .arg("-C")
        .arg(dest_dir)
        .status()
        .context("failed to extract update archive")?;
    if !status.success() {
        bail!("tar extraction failed with exit status {status}");
    }
    verify_no_escaping_symlinks(dest_dir, dest_dir)?;
    Ok(())
}

fn verify_no_escaping_symlinks(root: &Path, dir: &Path) -> Result<()> {
    let canon_root = fs::canonicalize(root).context("failed to canonicalize staging root")?;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current)
            .with_context(|| format!("failed to scan extracted dir {}", current.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() {
                let resolved = fs::canonicalize(&path).with_context(|| {
                    format!("update archive contains broken symlink {}", path.display())
                })?;
                if !resolved.starts_with(&canon_root) {
                    bail!(
                        "update archive contains symlink escaping staging directory: {}",
                        path.display()
                    );
                }
            } else if meta.is_dir() {
                stack.push(path);
            }
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn extract_macos_app(payload_path: &Path, extracted_root: &Path) -> Result<PathBuf> {
    let lower = payload_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        extract_tar_gz(payload_path, extracted_root)?;
        find_app_bundle(extracted_root)
            .ok_or_else(|| anyhow!("Burnrate.app not found inside update tarball"))
    } else if lower.ends_with(".dmg") {
        #[cfg(target_os = "macos")]
        {
            extract_app_from_dmg(payload_path, extracted_root)
        }
        #[cfg(not(target_os = "macos"))]
        {
            bail!("DMG extraction is only supported on macOS");
        }
    } else {
        bail!("unsupported macOS update archive format: {lower}");
    }
}

#[cfg(any(target_os = "macos", test))]
fn find_app_bundle(root: &Path) -> Option<PathBuf> {
    let is_real_dir = |p: &Path| {
        fs::symlink_metadata(p)
            .map(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
            .unwrap_or(false)
    };
    let direct = root.join("Burnrate.app");
    if is_real_dir(&direct) {
        return Some(direct);
    }
    for entry in fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if is_real_dir(&p)
            && p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".app"))
        {
            return Some(p);
        }
    }
    None
}

#[cfg(target_os = "macos")]
struct DmgMountGuard {
    mount_point: PathBuf,
    detached: bool,
}

#[cfg(target_os = "macos")]
impl DmgMountGuard {
    fn detach_now(&mut self) {
        if !self.detached {
            let _ = Command::new("/usr/bin/hdiutil")
                .args(["detach", "-force"])
                .arg(&self.mount_point)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            self.detached = true;
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for DmgMountGuard {
    fn drop(&mut self) {
        self.detach_now();
    }
}

#[cfg(target_os = "macos")]
fn extract_app_from_dmg(dmg_path: &Path, extracted_root: &Path) -> Result<PathBuf> {
    let output = Command::new("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-plist"])
        .arg(dmg_path)
        .output()
        .context("failed to invoke hdiutil attach")?;
    if !output.status.success() {
        bail!(
            "failed to mount update disk image: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let plist_xml = String::from_utf8_lossy(&output.stdout);
    let mount_point = parse_hdiutil_mount_point(&plist_xml)
        .ok_or_else(|| anyhow!("could not determine mount point from hdiutil plist"))?;
    let mut guard = DmgMountGuard {
        mount_point: PathBuf::from(&mount_point),
        detached: false,
    };

    let src_app = find_app_bundle(&guard.mount_point)
        .ok_or_else(|| anyhow!("Burnrate.app not found inside disk image"))?;
    let dst_app = extracted_root.join("Burnrate.app");
    let status = Command::new("/usr/bin/ditto")
        .arg(&src_app)
        .arg(&dst_app)
        .status()
        .context("failed to copy Burnrate.app from mounted disk image")?;
    guard.detach_now();
    if !status.success() {
        bail!("ditto copy from disk image failed with status {status}");
    }
    verify_no_escaping_symlinks(&dst_app, &dst_app)?;
    Ok(dst_app)
}

#[cfg(any(target_os = "macos", test))]
fn parse_hdiutil_mount_point(plist_xml: &str) -> Option<String> {
    for section in plist_xml.split("<key>mount-point</key>").skip(1) {
        let after_open = section.split("<string>").nth(1)?;
        let raw = after_open.split("</string>").next()?.trim();
        if !raw.is_empty() {
            // Decode &amp; LAST so &amp;lt; doesn't double-unescape.
            return Some(
                raw.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&"),
            );
        }
    }
    None
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Default, PartialEq, Eq)]
struct CodesignInfo {
    identifier: Option<String>,
    team_id: Option<String>,
    is_developer_id: bool,
}

#[cfg(any(target_os = "macos", test))]
fn parse_codesign_info(codesign_output: &str) -> CodesignInfo {
    let mut info = CodesignInfo::default();
    for line in codesign_output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Identifier=") {
            let val = rest.trim();
            if !val.is_empty() {
                info.identifier = Some(val.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("TeamIdentifier=") {
            let team = rest.trim();
            if !team.is_empty() && !team.eq_ignore_ascii_case("not set") {
                info.team_id = Some(team.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("Authority=")
            && rest.trim().starts_with("Developer ID Application:")
        {
            info.is_developer_id = true;
        }
    }
    info
}

#[cfg(target_os = "macos")]
fn read_codesign_info(path: &Path) -> Option<CodesignInfo> {
    let output = Command::new("/usr/bin/codesign")
        .args(["-dvv"])
        .arg(path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Some(parse_codesign_info(&stderr))
}

#[cfg(any(target_os = "macos", test))]
fn developer_id_codesign_requirement(team_id: &str) -> String {
    // Leading `=` instructs `codesign -R` to parse an inline requirement string
    // rather than interpreting the argument as a filesystem path.
    format!(
        "=anchor apple generic and identifier \"{BUNDLE_IDENTIFIER}\" and certificate leaf[subject.OU] = \"{team_id}\""
    )
}

#[cfg(target_os = "macos")]
fn verify_macos_app_bundle(staged_app: &Path, current_signed_path: Option<&Path>) -> Result<()> {
    let exe = staged_app.join("Contents/MacOS/burnrate");
    let exe_meta = fs::symlink_metadata(&exe)
        .with_context(|| format!("staged app is missing {}", exe.display()))?;
    if !exe_meta.file_type().is_file() {
        bail!("staged app executable is not a regular file");
    }

    let info_plist_path = staged_app.join("Contents/Info.plist");
    if !fs::symlink_metadata(&info_plist_path)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
    {
        bail!("staged app is missing {}", info_plist_path.display());
    }

    // Verify code signature BEFORE clearing any quarantine attributes.
    // When the currently installed app/binary is signed with an Apple Developer ID,
    // enforce Apple's trust anchor + exact TeamIdentifier (subject.OU) requirement!
    let current_info = current_signed_path.and_then(read_codesign_info);
    let mut verify_cmd = Command::new("/usr/bin/codesign");
    verify_cmd.args(["--verify", "--deep", "--strict"]);
    if let Some(ref cur) = current_info
        && cur.is_developer_id
        && let Some(ref team) = cur.team_id
    {
        let req = developer_id_codesign_requirement(team);
        verify_cmd.args(["-R", &req]);
    }
    verify_cmd.arg(staged_app);

    let verify = verify_cmd
        .output()
        .context("failed to run codesign --verify")?;
    if !verify.status.success() {
        bail!(
            "downloaded app failed macOS code signature verification: {}",
            String::from_utf8_lossy(&verify.stderr).trim()
        );
    }

    // Verify the cryptographically sealed bundle identifier matches Burnrate.
    let staged_info = read_codesign_info(staged_app)
        .ok_or_else(|| anyhow!("failed to inspect downloaded app code signature metadata"))?;
    if staged_info.identifier.as_deref() != Some(BUNDLE_IDENTIFIER) {
        bail!(
            "downloaded app sealed identifier ({}) does not match {BUNDLE_IDENTIFIER}",
            staged_info.identifier.as_deref().unwrap_or("missing")
        );
    }

    if let Some(ref cur) = current_info
        && let Some(ref current_team) = cur.team_id
        && staged_info.team_id.as_deref() != Some(current_team.as_str())
    {
        bail!(
            "downloaded app signing team ({}) does not match installed app signing team ({current_team})",
            staged_info.team_id.as_deref().unwrap_or("unsigned/ad-hoc")
        );
    }

    // Clear quarantine only AFTER full signature verification has passed.
    let _ = Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(staged_app)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    Ok(())
}

fn extract_standalone_binary(
    payload_path: &Path,
    extracted_root: &Path,
    os: &str,
    #[allow(unused_variables)] current_exe: &Path,
) -> Result<PathBuf> {
    let lower = payload_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    #[cfg(target_os = "macos")]
    if os == "macos" && (lower.ends_with(".app.tar.gz") || lower.ends_with(".dmg")) {
        let app = extract_macos_app(payload_path, extracted_root)?;
        verify_macos_app_bundle(&app, Some(current_exe))?;
        return Ok(app.join("Contents/MacOS/burnrate"));
    }

    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        extract_tar_gz(payload_path, extracted_root)?;
        find_burnrate_binary(extracted_root)
            .ok_or_else(|| anyhow!("burnrate executable not found inside update tarball"))
    } else if os == "linux" && lower.ends_with(".appimage") {
        Ok(payload_path.to_path_buf())
    } else {
        bail!("unsupported standalone update archive format: {lower}");
    }
}

fn find_burnrate_binary(root: &Path) -> Option<PathBuf> {
    let is_real_file = |p: &Path| {
        fs::symlink_metadata(p)
            .map(|m| m.file_type().is_file() && !m.file_type().is_symlink())
            .unwrap_or(false)
    };
    let direct = root.join("burnrate");
    if is_real_file(&direct) {
        return Some(direct);
    }
    let nested_app = root.join("Burnrate.app/Contents/MacOS/burnrate");
    if is_real_file(&nested_app) {
        return Some(nested_app);
    }
    for entry in fs::read_dir(root).ok()?.flatten() {
        let p = entry.path();
        if fs::symlink_metadata(&p)
            .map(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
            .unwrap_or(false)
        {
            let candidate = p.join("burnrate");
            if is_real_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn verify_standalone_binary(bin_path: &Path, os: &str, arch: &str) -> Result<()> {
    let meta = fs::symlink_metadata(bin_path)
        .with_context(|| format!("staged binary missing: {}", bin_path.display()))?;
    if !meta.file_type().is_file() || meta.len() < 32 {
        bail!("staged binary is invalid or truncated");
    }

    let mut header = [0u8; 24];
    let mut file = fs::File::open(bin_path)?;
    file.read_exact(&mut header)?;

    match os {
        "linux" => {
            if &header[0..4] != b"\x7fELF" {
                bail!("staged Linux binary is not a valid ELF executable");
            }
            let e_machine = u16::from_le_bytes([header[18], header[19]]);
            let expected_machine = match arch {
                "x86_64" => 0x003E,
                "aarch64" => 0x00B7,
                _ => e_machine,
            };
            if e_machine != expected_machine {
                bail!(
                    "staged Linux binary architecture mismatch (expected 0x{expected_machine:04x}, got 0x{e_machine:04x})"
                );
            }
        }
        "macos" => {
            let magic = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
            let valid_macho = matches!(
                magic,
                0xFEED_FACF | 0xCFFA_EDFE | 0xCAFE_BABE | 0xBEBA_FECA | 0xCAFE_BABF | 0xBFBA_FECA
            );
            if !valid_macho {
                bail!("staged macOS binary is not a valid Mach-O executable");
            }
        }
        _ => {}
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(bin_path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn swap_macos_app_bundle(extracted_app: &Path, target_app: &Path) -> Result<PathBuf> {
    let parent = target_app
        .parent()
        .ok_or_else(|| anyhow!("target app bundle has no parent directory"))?;
    let nonce = format!("{}-{}", std::process::id(), Uuid::new_v4().simple());
    let staged_sibling = parent.join(format!(".Burnrate.app.new-{nonce}"));
    let backup_sibling = parent.join(format!(".Burnrate.app.bak-{nonce}"));

    if fs::rename(extracted_app, &staged_sibling).is_err() {
        #[cfg(target_os = "macos")]
        {
            let status = Command::new("/usr/bin/ditto")
                .arg(extracted_app)
                .arg(&staged_sibling)
                .status()
                .context("failed to stage Burnrate.app next to installed bundle")?;
            if !status.success() {
                let _ = fs::remove_dir_all(&staged_sibling);
                bail!("ditto staging copy failed with status {status}");
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            copy_dir_recursive(extracted_app, &staged_sibling)?;
        }
    }

    if let Err(err) = fs::rename(target_app, &backup_sibling) {
        let _ = fs::remove_dir_all(&staged_sibling);
        return Err(err).with_context(|| {
            format!(
                "failed to back up {} before replacing",
                target_app.display()
            )
        });
    }

    if let Err(err) = fs::rename(&staged_sibling, target_app) {
        let _ = fs::rename(&backup_sibling, target_app);
        let _ = fs::remove_dir_all(&staged_sibling);
        return Err(err).with_context(|| {
            format!(
                "failed to move updated bundle into {} (rolled back previous version)",
                target_app.display()
            )
        });
    }

    Ok(backup_sibling)
}

#[cfg(all(test, not(target_os = "macos")))]
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn swap_standalone_binary(extracted_bin: &Path, target_exe: &Path) -> Result<PathBuf> {
    let parent = target_exe
        .parent()
        .ok_or_else(|| anyhow!("target executable has no parent directory"))?;
    let nonce = format!("{}-{}", std::process::id(), Uuid::new_v4().simple());
    let staged_sibling = parent.join(format!(".burnrate.new-{nonce}"));
    let backup_sibling = parent.join(format!(".burnrate.bak-{nonce}"));

    if let Err(err) = fs::copy(extracted_bin, &staged_sibling) {
        let _ = fs::remove_file(&staged_sibling);
        return Err(err)
            .with_context(|| format!("failed to stage updated binary in {}", parent.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged_sibling, fs::Permissions::from_mode(0o755))?;
    }
    if let Ok(file) = fs::File::open(&staged_sibling) {
        let _ = file.sync_all();
    }

    if let Err(err) = fs::rename(target_exe, &backup_sibling) {
        let _ = fs::remove_file(&staged_sibling);
        return Err(err).with_context(|| {
            format!(
                "failed to move current binary {} aside before replacing",
                target_exe.display()
            )
        });
    }

    if let Err(err) = fs::rename(&staged_sibling, target_exe) {
        let _ = fs::rename(&backup_sibling, target_exe);
        let _ = fs::remove_file(&staged_sibling);
        return Err(err).with_context(|| {
            format!(
                "failed to install updated binary at {} (rolled back previous version)",
                target_exe.display()
            )
        });
    }

    Ok(backup_sibling)
}

/// Spawns a detached helper process that waits for the current Burnrate PID to
/// exit cleanly, removes the backup bundle/binary, and launches the newly
/// installed Burnrate version.
pub(crate) fn spawn_relauncher(prepared: &PreparedRelaunch, show_window: bool) -> Result<()> {
    let arg = if show_window { "--show" } else { "" };
    spawn_relauncher_for_pid(
        std::process::id(),
        &prepared.target,
        &prepared.backup_path,
        arg,
    )
}

#[cfg(unix)]
fn spawn_relauncher_for_pid(
    pid: u32,
    target: &InstallTarget,
    backup_path: &Path,
    extra_arg: &str,
) -> Result<()> {
    use std::os::unix::process::CommandExt;

    let mut cmd = Command::new("/bin/sh");
    match target {
        #[cfg(any(target_os = "macos", test))]
        InstallTarget::MacOsAppBundle { app_bundle } => {
            cmd.arg("-c")
                .arg(
                    r#"
pid="$1"
app="$2"
backup="$3"
arg="$4"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do
  sleep 0.1
  i=$((i + 1))
done
rm -rf "$backup" 2>/dev/null || true
/usr/bin/touch "$app" 2>/dev/null || true
if [ -n "$arg" ]; then
  /usr/bin/open -n "$app" --args "$arg"
else
  /usr/bin/open -n "$app"
fi
"#,
                )
                .arg("_")
                .arg(pid.to_string())
                .arg(app_bundle)
                .arg(backup_path)
                .arg(extra_arg);
        }
        InstallTarget::StandaloneBinary { executable } => {
            cmd.arg("-c")
                .arg(
                    r#"
pid="$1"
exe="$2"
backup="$3"
arg="$4"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do
  sleep 0.1
  i=$((i + 1))
done
rm -f "$backup" 2>/dev/null || true
if [ -n "$arg" ]; then
  exec "$exe" "$arg" </dev/null >/dev/null 2>&1
else
  exec "$exe" </dev/null >/dev/null 2>&1
fi
"#,
                )
                .arg("_")
                .arg(pid.to_string())
                .arg(executable)
                .arg(backup_path)
                .arg(extra_arg);
        }
    }

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);

    cmd.spawn()
        .context("failed to launch update reloader helper")?;
    Ok(())
}

#[cfg(not(unix))]
fn spawn_relauncher_for_pid(
    _pid: u32,
    _target: &InstallTarget,
    _backup_path: &Path,
    _extra_arg: &str,
) -> Result<()> {
    bail!("automatic relaunch is only supported on macOS and Linux");
}

fn last_installed_marker_path() -> Result<PathBuf> {
    Ok(config::config_dir()?.join(LAST_INSTALLED_MARKER_FILE))
}

fn load_last_installed_marker() -> Option<InstalledUpdateMarker> {
    let path = last_installed_marker_path().ok()?;
    let contents = fs::read_to_string(path).ok()?;
    serde_json::from_str(&contents).ok()
}

fn save_last_installed_marker_at(path: &Path, marker: &InstalledUpdateMarker) -> Result<()> {
    if let Some(parent) = path.parent() {
        config::create_private_dir(parent)?;
    }
    let body = serde_json::to_string_pretty(marker)?;
    fs::write(path, body)?;
    config::set_private_file_permissions(path)?;
    Ok(())
}

struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    fn create() -> Result<Self> {
        let path = std::env::temp_dir().join(format!(
            "burnrate-update-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .with_context(|| format!("failed to create staging dir {}", path.display()))?;
        }
        #[cfg(not(unix))]
        {
            fs::create_dir(&path)
                .with_context(|| format!("failed to create staging dir {}", path.display()))?;
        }
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tempfile::tempdir;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    use super::*;

    fn gh_release(tag: &str, prerelease: bool, published: &str) -> GhRelease {
        GhRelease {
            tag_name: tag.to_string(),
            name: None,
            target_commitish: None,
            draft: false,
            prerelease,
            html_url: format!("https://github.com/jamesbrink/burnrate/releases/tag/{tag}"),
            body: Some("Notes".to_string()),
            published_at: Some(published.to_string()),
            assets: Vec::new(),
        }
    }

    #[test]
    fn stable_channel_ignores_prereleases_and_older_tags() {
        let releases = vec![
            gh_release("nightly", true, "2026-12-10T00:00:00Z"),
            gh_release("v0.2.0", false, "2026-12-01T00:00:00Z"),
            gh_release("v0.3.0", false, "2026-12-09T00:00:00Z"),
        ];
        let found = select_update_with_context(
            &releases,
            UpdateChannel::Stable,
            "0.2.0",
            "",
            None,
            "macos",
            "aarch64",
        )
        .unwrap();
        assert_eq!(found.version, "0.3.0");
        assert_eq!(found.display_version(), "v0.3.0");

        // Already running v0.3.0 -> None
        assert!(
            select_update_with_context(
                &releases,
                UpdateChannel::Stable,
                "0.3.0",
                "",
                None,
                "macos",
                "aarch64",
            )
            .is_none()
        );

        // Mis-tagged release already recorded in marker -> never loops!
        assert!(
            select_update_with_context(
                &releases,
                UpdateChannel::Stable,
                "0.2.0",
                "",
                Some("v0.3.0"),
                "macos",
                "aarch64",
            )
            .is_none()
        );
    }

    #[test]
    fn nightly_deduplicates_and_never_downgrades_newer_stable_release() {
        let mut old_nightly = gh_release("nightly", true, "2026-12-12T10:00:00Z");
        old_nightly.name = Some("Burnrate Nightly (aaaaaaa)".to_string());
        let newer_stable = gh_release("v0.3.0", false, "2026-12-12T12:00:00Z");

        // Running v0.3.0 (published at 12:00) MUST NOT downgrade to nightly published at 10:00!
        let no_downgrade = select_update_with_context(
            &[old_nightly, newer_stable],
            UpdateChannel::Nightly,
            "0.3.0",
            "bbbbbbb1111111111111",
            None,
            "macos",
            "aarch64",
        );
        assert!(
            no_downgrade.is_none(),
            "older nightly must never downgrade a newer stable build: {no_downgrade:?}"
        );

        // Newer nightly published AFTER v0.3.0 IS offered (and deduplicated by SHA or marker)
        let mut newer_nightly = gh_release("nightly", true, "2026-12-12T14:00:00Z");
        newer_nightly.name = Some("Burnrate Nightly (316b608)".to_string());
        newer_nightly.body =
            Some("Automated nightly build from `main` (316b608d4aa32eace077).".into());
        let stable_v030 = gh_release("v0.3.0", false, "2026-12-12T12:00:00Z");

        let found = select_update_with_context(
            &[newer_nightly, stable_v030],
            UpdateChannel::Nightly,
            "0.3.0",
            "bbbbbbb1111111111111",
            None,
            "macos",
            "aarch64",
        )
        .unwrap();
        assert_eq!(found.version, "nightly (316b608)");
        assert_eq!(found.display_version(), "nightly (316b608)");

        let mut newer_nightly_2 = gh_release("nightly", true, "2026-12-12T14:00:00Z");
        newer_nightly_2.name = Some("Burnrate Nightly (316b608)".to_string());
        // Same commit SHA already running -> no loop
        assert!(
            select_update_with_context(
                std::slice::from_ref(&newer_nightly_2),
                UpdateChannel::Nightly,
                "0.3.0",
                "316b608d4aa32eace0770da4d10df71c594eedd7",
                None,
                "macos",
                "aarch64",
            )
            .is_none()
        );
        // Same marker -> no loop even without build SHA
        assert!(
            select_update_with_context(
                std::slice::from_ref(&newer_nightly_2),
                UpdateChannel::Nightly,
                "0.3.0",
                "",
                Some(&found.release_id),
                "macos",
                "aarch64",
            )
            .is_none()
        );
    }

    #[test]
    fn linux_on_nightly_prefers_installable_stable_over_macos_only_nightly() {
        let mut macos_nightly = gh_release("nightly", true, "2026-12-12T18:00:00Z");
        macos_nightly.name = Some("Burnrate Nightly (abcdef1)".to_string());
        macos_nightly.assets = vec![GhAsset {
            name: "Burnrate_0.3.0_universal.app.tar.gz".to_string(),
            browser_download_url: "https://github.com/jamesbrink/burnrate/releases/download/nightly/Burnrate_0.3.0_universal.app.tar.gz".to_string(),
            size: Some(30_000_000),
            digest: None,
        }];

        let mut stable = gh_release("v0.3.0", false, "2026-12-12T12:00:00Z");
        stable.assets = vec![GhAsset {
            name: "burnrate-v0.3.0-x86_64-linux.tar.gz".to_string(),
            browser_download_url: "https://github.com/jamesbrink/burnrate/releases/download/v0.3.0/burnrate-v0.3.0-x86_64-linux.tar.gz".to_string(),
            size: Some(18_000_000),
            digest: None,
        }];

        let picked = select_update_with_context(
            &[macos_nightly, stable],
            UpdateChannel::Nightly,
            "0.2.2",
            "",
            None,
            "linux",
            "x86_64",
        )
        .unwrap();
        assert_eq!(picked.version, "0.3.0");
        assert!(
            picked
                .download_url
                .as_deref()
                .unwrap()
                .ends_with("x86_64-linux.tar.gz")
        );
    }

    #[test]
    fn pick_platform_asset_prefers_app_tarball_over_dmg_and_matches_sha256() {
        let assets = vec![
            GhAsset {
                name: "Burnrate_0.3.0_universal.dmg".to_string(),
                browser_download_url: "https://github.com/jamesbrink/burnrate/releases/download/v0.3.0/Burnrate_0.3.0_universal.dmg".to_string(),
                size: Some(33_000_000),
                digest: None,
            },
            GhAsset {
                name: "Burnrate_0.3.0_universal.app.tar.gz".to_string(),
                browser_download_url: "https://github.com/jamesbrink/burnrate/releases/download/v0.3.0/Burnrate_0.3.0_universal.app.tar.gz".to_string(),
                size: Some(29_000_000),
                digest: Some("sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string()),
            },
            GhAsset {
                name: "Burnrate_0.3.0_universal.app.tar.gz.sha256".to_string(),
                browser_download_url: "https://github.com/jamesbrink/burnrate/releases/download/v0.3.0/Burnrate_0.3.0_universal.app.tar.gz.sha256".to_string(),
                size: Some(95),
                digest: None,
            },
        ];
        let picked = pick_platform_asset_for(&assets, "macos", "aarch64").unwrap();
        assert_eq!(picked.asset_name, "Burnrate_0.3.0_universal.app.tar.gz");
        assert!(picked.sha256.is_some());
        assert!(
            picked
                .sha256_url
                .as_deref()
                .unwrap()
                .ends_with(".app.tar.gz.sha256")
        );
    }

    #[test]
    fn pick_platform_asset_never_picks_wrong_os_or_arch() {
        let assets = vec![
            GhAsset {
                name: "Burnrate_0.3.0_arm64.dmg".to_string(),
                browser_download_url: "https://example.com/arm64.dmg".to_string(),
                size: None,
                digest: None,
            },
            GhAsset {
                name: "burnrate-v0.3.0-x86_64-linux.tar.gz".to_string(),
                browser_download_url: "https://example.com/x86_64-linux.tar.gz".to_string(),
                size: None,
                digest: None,
            },
        ];
        assert_eq!(pick_platform_asset_for(&assets, "macos", "x86_64"), None);
        assert_eq!(pick_platform_asset_for(&assets, "linux", "aarch64"), None);
        assert_eq!(
            pick_platform_asset_for(&assets, "macos", "aarch64")
                .map(|p| p.download_url)
                .as_deref(),
            Some("https://example.com/arm64.dmg")
        );
        assert_eq!(
            pick_platform_asset_for(&assets, "linux", "x86_64")
                .map(|p| p.download_url)
                .as_deref(),
            Some("https://example.com/x86_64-linux.tar.gz")
        );
    }

    #[test]
    fn capability_detection_identifies_bundles_nix_dmg_and_dev_builds() {
        let tmp = tempdir().unwrap();
        let app_exe = tmp.path().join("Burnrate.app/Contents/MacOS/burnrate");
        fs::create_dir_all(app_exe.parent().unwrap()).unwrap();
        fs::write(&app_exe, b"bin").unwrap();

        let cap = detect_capability_for(&app_exe, false, false, "macos");
        assert!(matches!(
            cap,
            SelfUpdateCapability::Supported(InstallTarget::MacOsAppBundle { .. })
        ));

        let debug_cap = detect_capability_for(&app_exe, true, false, "macos");
        assert!(matches!(
            debug_cap,
            SelfUpdateCapability::Unsupported { .. }
        ));
        let debug_allowed = detect_capability_for(&app_exe, true, true, "macos");
        assert!(matches!(
            debug_allowed,
            SelfUpdateCapability::Supported(InstallTarget::MacOsAppBundle { .. })
        ));

        assert!(matches!(
            detect_capability_for(Path::new("/nix/store/abc-burnrate/bin/burnrate"), false, false, "linux"),
            SelfUpdateCapability::Unsupported { reason } if reason.contains("Nix")
        ));
        assert!(matches!(
            detect_capability_for(
                Path::new("/Volumes/Burnrate/Burnrate.app/Contents/MacOS/burnrate"),
                false,
                false,
                "macos"
            ),
            SelfUpdateCapability::Unsupported { reason } if reason.contains("disk image")
        ));
        assert!(matches!(
            detect_capability_for(
                Path::new("/private/var/folders/x/AppTranslocation/abc/d/Burnrate.app/Contents/MacOS/burnrate"),
                false,
                false,
                "macos"
            ),
            SelfUpdateCapability::Unsupported { reason } if reason.contains("Translocation")
        ));
    }

    #[test]
    fn parses_hdiutil_plist_and_codesign_info() {
        let plist = r#"
        <plist version="1.0"><dict><key>system-entities</key><array>
          <dict><key>dev-entry</key><string>/dev/disk9</string></dict>
          <dict><key>mount-point</key><string>/Volumes/Burnrate &amp; Co &amp;lt;1&amp;gt;</string></dict>
        </array></dict></plist>"#;
        assert_eq!(
            parse_hdiutil_mount_point(plist).as_deref(),
            Some("/Volumes/Burnrate & Co &lt;1&gt;")
        );

        let cs = "Identifier=com.jamesbrink.burnrate\nAuthority=Developer ID Application: James Brink (ABC123XYZ9)\nTeamIdentifier=ABC123XYZ9\n";
        let parsed = parse_codesign_info(cs);
        assert_eq!(
            parsed.identifier.as_deref(),
            Some("com.jamesbrink.burnrate")
        );
        assert_eq!(parsed.team_id.as_deref(), Some("ABC123XYZ9"));
        assert!(parsed.is_developer_id);

        let adhoc = "Identifier=com.jamesbrink.burnrate\nSignature=adhoc\nTeamIdentifier=not set\n";
        let adhoc_parsed = parse_codesign_info(adhoc);
        assert_eq!(
            adhoc_parsed.identifier.as_deref(),
            Some("com.jamesbrink.burnrate")
        );
        assert_eq!(adhoc_parsed.team_id, None);
        assert!(!adhoc_parsed.is_developer_id);
    }

    #[test]
    fn validates_download_urls_strictly() {
        assert!(
            validate_download_url(
                "https://github.com/jamesbrink/burnrate/releases/download/v0.3.0/Burnrate.dmg",
                false
            )
            .is_ok()
        );
        assert!(
            validate_download_url(
                "http://github.com/jamesbrink/burnrate/releases/download/v0.3.0/Burnrate.dmg",
                false
            )
            .is_err()
        );
        assert!(validate_download_url("https://evil.example.com/payload.tar.gz", false).is_err());
        assert!(validate_download_url("http://127.0.0.1:9999/payload.tar.gz", false).is_err());
        assert!(validate_download_url("http://127.0.0.1:9999/payload.tar.gz", true).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn tar_validation_rejects_escaping_symlinks_before_extraction() {
        let tmp = tempdir().unwrap();
        let src = tmp.path().join("evil");
        fs::create_dir_all(&src).unwrap();
        std::os::unix::fs::symlink("/tmp", src.join("escape")).unwrap();
        let archive = tmp.path().join("evil.tar.gz");
        let status = Command::new(tar_binary())
            .args(["-czf"])
            .arg(&archive)
            .arg("-C")
            .arg(&src)
            .arg("escape")
            .status()
            .unwrap();
        assert!(status.success());

        let err = validate_tar_archive(&archive).unwrap_err();
        assert!(
            err.to_string().contains("unsafe absolute path"),
            "expected symlink target rejection, got: {err:#}"
        );
    }

    #[tokio::test]
    async fn custom_redirect_policy_blocks_untrusted_redirect_target() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/redirect"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", "https://evil.example.com/payload.tar.gz"),
            )
            .mount(&server)
            .await;

        let client = build_http_client(Duration::from_secs(5), true).unwrap();
        let err = anyhow::Error::from(
            client
                .get(format!("{}/redirect", server.uri()))
                .send()
                .await
                .unwrap_err(),
        );
        assert!(
            format!("{err:#}").contains("untrusted host"),
            "expected untrusted redirect rejection, got: {err:#}"
        );
    }

    #[test]
    fn cleanup_stale_backups_removes_only_backup_siblings() {
        let tmp = tempdir().unwrap();
        let exe = tmp.path().join("burnrate");
        let stale = tmp.path().join(".burnrate.bak-12345");
        let unrelated = tmp.path().join("other-file");
        fs::write(&exe, b"live").unwrap();
        fs::write(&stale, b"old").unwrap();
        fs::write(&unrelated, b"keep").unwrap();

        cleanup_stale_backups(&InstallTarget::StandaloneBinary {
            executable: exe.clone(),
        });

        assert!(exe.exists());
        assert!(unrelated.exists());
        assert!(!stale.exists());
    }

    #[tokio::test]
    async fn end_to_end_self_update_downloads_verifies_swaps_and_rejects_bad_sha() {
        let server = MockServer::start().await;
        let tmp = tempdir().unwrap();
        let marker_path = tmp.path().join("marker.json");

        let mut fake_new_bin = vec![0u8; 64];
        #[cfg(target_os = "macos")]
        {
            fake_new_bin[0..4].copy_from_slice(&0xFEED_FACFu32.to_be_bytes());
        }
        #[cfg(target_os = "linux")]
        {
            fake_new_bin[0..4].copy_from_slice(b"\x7fELF");
            let machine: u16 = match std::env::consts::ARCH {
                "x86_64" => 0x003E,
                "aarch64" => 0x00B7,
                _ => 0x003E,
            };
            fake_new_bin[18..20].copy_from_slice(&machine.to_le_bytes());
        }
        fake_new_bin[32..40].copy_from_slice(b"NEW-V999");

        let pkg_dir = tmp.path().join("pkg");
        fs::create_dir_all(&pkg_dir).unwrap();
        let pkg_bin = pkg_dir.join("burnrate");
        fs::write(&pkg_bin, &fake_new_bin).unwrap();
        let archive_path = tmp.path().join("burnrate-v9.9.9-test.tar.gz");
        let tar_status = Command::new(tar_binary())
            .args(["-czf"])
            .arg(&archive_path)
            .arg("-C")
            .arg(&pkg_dir)
            .arg("burnrate")
            .status()
            .unwrap();
        assert!(tar_status.success());

        let archive_bytes = fs::read(&archive_path).unwrap();
        let good_sha = hex_lower(&Sha256::digest(&archive_bytes));
        let bad_sha = "0".repeat(64);

        Mock::given(method("GET"))
            .and(path("/download/burnrate.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(archive_bytes.clone()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/download/burnrate.tar.gz.sha256"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(format!("{good_sha}  burnrate.tar.gz\n")),
            )
            .mount(&server)
            .await;

        let install_dir = tmp.path().join("install");
        fs::create_dir_all(&install_dir).unwrap();
        let installed_bin = install_dir.join("burnrate");
        fs::write(&installed_bin, b"OLD-V022-BINARY").unwrap();
        let target = InstallTarget::StandaloneBinary {
            executable: installed_bin.clone(),
        };

        // 1. Tampered/mismatched SHA-256 MUST fail and leave the existing binary untouched!
        let bad_update = UpdateInfo {
            version: "9.9.9".to_string(),
            release_id: "v9.9.9".to_string(),
            current_version: "0.2.2".to_string(),
            body: None,
            date: None,
            release_url: server.uri(),
            download_url: Some(format!("{}/download/burnrate.tar.gz", server.uri())),
            asset_name: Some("burnrate.tar.gz".to_string()),
            asset_size: Some(archive_bytes.len() as u64),
            sha256: Some(bad_sha),
            sha256_url: None,
        };
        let err = download_and_install_update_inner(
            &bad_update,
            &target,
            true,
            Some(&marker_path),
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("SHA-256"),
            "expected SHA-256 failure, got: {err:#}"
        );
        assert_eq!(fs::read(&installed_bin).unwrap(), b"OLD-V022-BINARY");
        assert!(!marker_path.exists());

        // 2. Valid update downloads, verifies SHA-256, extracts, validates magic, and swaps atomically!
        let good_update = UpdateInfo {
            sha256: Some(good_sha),
            sha256_url: Some(format!("{}/download/burnrate.tar.gz.sha256", server.uri())),
            ..bad_update
        };
        let phases: Arc<Mutex<Vec<UpdatePhase>>> = Arc::new(Mutex::new(Vec::new()));
        let phases_cb = Arc::clone(&phases);
        let prepared = download_and_install_update_inner(
            &good_update,
            &target,
            true,
            Some(&marker_path),
            move |p| {
                phases_cb.lock().unwrap().push(p);
            },
        )
        .await
        .unwrap();

        assert_eq!(fs::read(&installed_bin).unwrap(), fake_new_bin);
        assert_eq!(fs::read(&prepared.backup_path).unwrap(), b"OLD-V022-BINARY");
        assert!(marker_path.exists());
        let recorded = phases.lock().unwrap();
        assert!(
            recorded
                .iter()
                .any(|p| matches!(p, UpdatePhase::CheckingChecksum))
        );
        assert!(
            recorded
                .iter()
                .any(|p| matches!(p, UpdatePhase::Downloading { .. }))
        );
        assert!(recorded.iter().any(|p| matches!(p, UpdatePhase::Verifying)));
        assert!(
            recorded
                .iter()
                .any(|p| matches!(p, UpdatePhase::Installing))
        );
    }

    #[cfg(unix)]
    #[test]
    fn detached_relauncher_waits_for_pid_cleans_backup_and_starts_new_binary() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempdir().unwrap();
        let marker_out = tmp.path().join("relaunch-proof.txt");
        let new_exe = tmp.path().join("burnrate");
        let backup = tmp.path().join(".burnrate.bak-test");

        fs::write(&backup, b"old-backup").unwrap();
        fs::write(
            &new_exe,
            format!(
                "#!/bin/sh\necho \"reloaded:$1\" > \"{}\"\n",
                marker_out.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&new_exe, fs::Permissions::from_mode(0o755)).unwrap();

        let mut dummy_old = Command::new("/bin/sh")
            .args(["-c", "sleep 0.25"])
            .spawn()
            .unwrap();
        let old_pid = dummy_old.id();

        let target = InstallTarget::StandaloneBinary {
            executable: new_exe,
        };
        spawn_relauncher_for_pid(old_pid, &target, &backup, "--show").unwrap();

        let status = dummy_old.wait().unwrap();
        assert!(status.success());

        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            if marker_out.exists() && !backup.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        assert!(
            !backup.exists(),
            "relauncher should have deleted backup binary after old PID exited"
        );
        let proof = fs::read_to_string(&marker_out)
            .expect("relauncher should have executed the new binary");
        assert_eq!(proof.trim(), "reloaded:--show");
    }

    #[cfg(target_os = "macos")]
    fn build_signed_test_macos_app(root: &Path, version: &str, exe_body: &[u8]) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let app_dir = root.join("Burnrate.app");
        let macos_dir = app_dir.join("Contents/MacOS");
        fs::create_dir_all(&macos_dir).unwrap();
        let exe_path = macos_dir.join("burnrate");
        fs::write(&exe_path, exe_body).unwrap();
        fs::set_permissions(&exe_path, fs::Permissions::from_mode(0o755)).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>burnrate</string>
  <key>CFBundleIdentifier</key><string>{BUNDLE_IDENTIFIER}</string>
  <key>CFBundleName</key><string>Burnrate</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
</dict></plist>"#
        );
        fs::write(app_dir.join("Contents/Info.plist"), plist).unwrap();
        let sign = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app_dir)
            .status()
            .unwrap();
        assert!(sign.success(), "ad-hoc codesign failed");
        app_dir
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn macos_app_bundle_updates_from_tarball_and_dmg_and_rejects_tampered_signature() {
        let server = MockServer::start().await;
        let tmp = tempdir().unwrap();
        let marker_path = tmp.path().join("marker.json");

        let valid_macho = fs::read("/usr/bin/true").unwrap();

        let install_dir = tmp.path().join("Applications");
        fs::create_dir_all(&install_dir).unwrap();
        let installed_app = build_signed_test_macos_app(&install_dir, "0.2.2", &valid_macho);
        let target = InstallTarget::MacOsAppBundle {
            app_bundle: installed_app.clone(),
        };

        // 1. Signed v0.3.0 `.app.tar.gz`
        let stage_v030 = tmp.path().join("stage_v030");
        fs::create_dir_all(&stage_v030).unwrap();
        let _app_v030 = build_signed_test_macos_app(&stage_v030, "0.3.0", &valid_macho);
        let tarball_path = tmp.path().join("Burnrate_0.3.0_universal.app.tar.gz");
        let tar_status = Command::new("/usr/bin/tar")
            .env("COPYFILE_DISABLE", "1")
            .args(["-czf"])
            .arg(&tarball_path)
            .arg("-C")
            .arg(&stage_v030)
            .arg("Burnrate.app")
            .status()
            .unwrap();
        assert!(tar_status.success());
        let tar_bytes = fs::read(&tarball_path).unwrap();
        let tar_sha = hex_lower(&Sha256::digest(&tar_bytes));

        Mock::given(method("GET"))
            .and(path("/v0.3.0/Burnrate_0.3.0_universal.app.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(tar_bytes.clone()))
            .mount(&server)
            .await;

        let upd_tar = UpdateInfo {
            version: "0.3.0".to_string(),
            release_id: "v0.3.0".to_string(),
            current_version: "0.2.2".to_string(),
            body: None,
            date: None,
            release_url: server.uri(),
            download_url: Some(format!(
                "{}/v0.3.0/Burnrate_0.3.0_universal.app.tar.gz",
                server.uri()
            )),
            asset_name: Some("Burnrate_0.3.0_universal.app.tar.gz".to_string()),
            asset_size: Some(tar_bytes.len() as u64),
            sha256: Some(tar_sha),
            sha256_url: None,
        };
        let prep_tar =
            download_and_install_update_inner(&upd_tar, &target, true, Some(&marker_path), |_| {})
                .await
                .unwrap();
        let plist_after_tar =
            fs::read_to_string(installed_app.join("Contents/Info.plist")).unwrap();
        assert!(plist_after_tar.contains("<string>0.3.0</string>"));
        assert!(prep_tar.backup_path.is_dir());
        let _ = fs::remove_dir_all(&prep_tar.backup_path);

        // 2. Signed v0.4.0 `.dmg` silent fallback
        let stage_v040 = tmp.path().join("stage_v040");
        fs::create_dir_all(&stage_v040).unwrap();
        let _app_v040 = build_signed_test_macos_app(&stage_v040, "0.4.0", &valid_macho);
        let dmg_path = tmp.path().join("Burnrate_0.4.0_universal.dmg");
        let hdi_status = Command::new("/usr/bin/hdiutil")
            .args(["create", "-volname", "BurnrateTest", "-srcfolder"])
            .arg(&stage_v040)
            .args(["-size", "16m", "-ov", "-format", "UDZO"])
            .arg(&dmg_path)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(hdi_status.success(), "hdiutil create failed");
        let dmg_bytes = fs::read(&dmg_path).unwrap();
        let dmg_sha = hex_lower(&Sha256::digest(&dmg_bytes));

        Mock::given(method("GET"))
            .and(path("/v0.4.0/Burnrate_0.4.0_universal.dmg"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(dmg_bytes.clone()))
            .mount(&server)
            .await;

        let upd_dmg = UpdateInfo {
            version: "0.4.0".to_string(),
            release_id: "v0.4.0".to_string(),
            current_version: "0.3.0".to_string(),
            body: None,
            date: None,
            release_url: server.uri(),
            download_url: Some(format!(
                "{}/v0.4.0/Burnrate_0.4.0_universal.dmg",
                server.uri()
            )),
            asset_name: Some("Burnrate_0.4.0_universal.dmg".to_string()),
            asset_size: Some(dmg_bytes.len() as u64),
            sha256: Some(dmg_sha),
            sha256_url: None,
        };
        let prep_dmg =
            download_and_install_update_inner(&upd_dmg, &target, true, Some(&marker_path), |_| {})
                .await
                .unwrap();
        let plist_after_dmg =
            fs::read_to_string(installed_app.join("Contents/Info.plist")).unwrap();
        assert!(plist_after_dmg.contains("<string>0.4.0</string>"));
        let _ = fs::remove_dir_all(&prep_dmg.backup_path);

        // 3. Tamper after signing -> codesign --verify MUST reject & preserve v0.4.0!
        let stage_bad = tmp.path().join("stage_bad");
        fs::create_dir_all(&stage_bad).unwrap();
        let bad_app = build_signed_test_macos_app(&stage_bad, "0.5.0", &valid_macho);
        fs::create_dir_all(bad_app.join("Contents/Resources")).unwrap();
        fs::write(bad_app.join("Contents/Resources/tampered.txt"), b"evil").unwrap();

        let bad_tar_path = tmp.path().join("Burnrate_0.5.0_universal.app.tar.gz");
        let bad_tar_status = Command::new("/usr/bin/tar")
            .env("COPYFILE_DISABLE", "1")
            .args(["-czf"])
            .arg(&bad_tar_path)
            .arg("-C")
            .arg(&stage_bad)
            .arg("Burnrate.app")
            .status()
            .unwrap();
        assert!(bad_tar_status.success());
        let bad_bytes = fs::read(&bad_tar_path).unwrap();
        let bad_sha = hex_lower(&Sha256::digest(&bad_bytes));

        Mock::given(method("GET"))
            .and(path("/v0.5.0/Burnrate_0.5.0_universal.app.tar.gz"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bad_bytes.clone()))
            .mount(&server)
            .await;

        let upd_bad = UpdateInfo {
            version: "0.5.0".to_string(),
            release_id: "v0.5.0".to_string(),
            current_version: "0.4.0".to_string(),
            body: None,
            date: None,
            release_url: server.uri(),
            download_url: Some(format!(
                "{}/v0.5.0/Burnrate_0.5.0_universal.app.tar.gz",
                server.uri()
            )),
            asset_name: Some("Burnrate_0.5.0_universal.app.tar.gz".to_string()),
            asset_size: Some(bad_bytes.len() as u64),
            sha256: Some(bad_sha),
            sha256_url: None,
        };
        let err =
            download_and_install_update_inner(&upd_bad, &target, true, Some(&marker_path), |_| {})
                .await
                .unwrap_err();
        assert!(
            err.to_string().contains("code signature"),
            "expected codesign rejection, got: {err:#}"
        );
        let plist_still_v040 =
            fs::read_to_string(installed_app.join("Contents/Info.plist")).unwrap();
        assert!(plist_still_v040.contains("<string>0.4.0</string>"));
    }

    #[test]
    fn developer_id_codesign_requirement_uses_inline_prefix_and_parses_in_codesign() {
        let req = developer_id_codesign_requirement("28X9H69QGE");
        assert!(
            req.starts_with("=anchor apple generic "),
            "codesign -R inline requirement MUST begin with '=': {req}"
        );
        assert!(req.contains(BUNDLE_IDENTIFIER));
        assert!(req.contains("\"28X9H69QGE\""));

        #[cfg(target_os = "macos")]
        {
            let tmp = tempdir().unwrap();
            let valid_macho = fs::read("/usr/bin/true").unwrap();
            let app = build_signed_test_macos_app(tmp.path(), "0.2.6", &valid_macho);
            let output = Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict", "-R", &req])
                .arg(&app)
                .output()
                .unwrap();
            assert!(!output.status.success());
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                !stderr.contains("No such file or directory")
                    && !stderr.contains("invalid requirement specification"),
                "codesign failed to parse inline -R requirement: {stderr}"
            );
            assert!(
                stderr.contains("failed to satisfy"),
                "expected codesign to evaluate requirement against ad-hoc app, got: {stderr}"
            );
        }
    }
}
