//! Pure-Rust GitHub Releases update checker (Stable & Nightly channels).
//!
//! Queries GitHub Releases for `jamesbrink/burnrate`, compares semantic versions
//! cleanly, and returns release notes + direct release/download links for the UI.

use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::Client;
use semver::Version;
use serde::Deserialize;

use crate::models::{UpdateChannel, UpdateInfo};

const RELEASES_API: &str = "https://api.github.com/repos/jamesbrink/burnrate/releases?per_page=15";
const USER_AGENT: &str = concat!("burnrate/", env!("CARGO_PKG_VERSION"));
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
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
}

pub(crate) async fn check_for_updates(channel: UpdateChannel) -> Result<Option<UpdateInfo>> {
    let client = Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .context("failed to build updater HTTP client")?;
    let resp = client
        .get(RELEASES_API)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("failed to reach GitHub Releases")?;

    if !resp.status().is_success() {
        anyhow::bail!("GitHub Releases returned {}", resp.status());
    }

    let releases: Vec<GhRelease> = resp
        .json()
        .await
        .context("failed to decode GitHub Releases payload")?;

    Ok(select_update(&releases, channel, env!("CARGO_PKG_VERSION")))
}

fn select_update(
    releases: &[GhRelease],
    channel: UpdateChannel,
    current_version: &str,
) -> Option<UpdateInfo> {
    let current = Version::parse(current_version.trim_start_matches('v')).ok()?;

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

    for release in candidates {
        let candidate_ver = parse_release_version(&release.tag_name);
        let is_newer = match (channel, candidate_ver) {
            (_, Some(v)) => v > current,
            (UpdateChannel::Nightly, None) if release.tag_name == "nightly" => true,
            _ => false,
        };
        if !is_newer {
            continue;
        }
        let version_display = release
            .tag_name
            .strip_prefix('v')
            .unwrap_or(&release.tag_name)
            .to_string();
        let download_url = pick_platform_asset(&release.assets);
        return Some(UpdateInfo {
            version: version_display,
            current_version: current_version.to_string(),
            body: release.body.clone().filter(|b| !b.trim().is_empty()),
            date: release.published_at.clone(),
            release_url: release.html_url.clone(),
            download_url,
        });
    }

    None
}

fn parse_release_version(tag: &str) -> Option<Version> {
    let trimmed = tag.trim().trim_start_matches('v');
    Version::parse(trimmed).ok()
}

fn is_checksum_or_sig(lower_name: &str) -> bool {
    lower_name.ends_with(".sha256")
        || lower_name.ends_with(".sha512")
        || lower_name.ends_with(".sig")
        || lower_name.ends_with(".asc")
        || lower_name.ends_with(".txt")
}

fn pick_platform_asset(assets: &[GhAsset]) -> Option<String> {
    pick_platform_asset_for(assets, std::env::consts::OS, std::env::consts::ARCH)
}

fn pick_platform_asset_for(assets: &[GhAsset], os: &str, arch: &str) -> Option<String> {
    let candidates: Vec<&GhAsset> = assets
        .iter()
        .filter(|a| !is_checksum_or_sig(&a.name.to_ascii_lowercase()))
        .collect();

    let (ext_priority, arch_tokens, forbidden_os_tokens): (&[&str], &[&str], &[&str]) = match os {
        "macos" => (
            &[".dmg", ".app.tar.gz"],
            if arch == "aarch64" {
                &["arm64", "aarch64", "universal"]
            } else {
                &["x86_64", "x64", "amd64", "universal"]
            },
            &["linux", "windows", "win32", "win64"],
        ),
        "linux" => (
            &[".appimage", ".deb", ".tar.gz"],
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

    // Match exact OS-compatible extension + matching CPU architecture (never fall
    // back to a wrong-OS or wrong-CPU archive; let the UI link to the release page).
    for ext in ext_priority {
        if let Some(asset) = candidates.iter().find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.ends_with(ext)
                && !forbidden_os_tokens.iter().any(|bad| lower.contains(bad))
                && arch_tokens.iter().any(|t| lower.contains(t))
        }) {
            return Some(asset.browser_download_url.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gh_release(tag: &str, prerelease: bool, published: &str) -> GhRelease {
        GhRelease {
            tag_name: tag.to_string(),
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
        let found = select_update(&releases, UpdateChannel::Stable, "0.2.0").unwrap();
        assert_eq!(found.version, "0.3.0");

        let none = select_update(&releases, UpdateChannel::Stable, "0.3.0");
        assert!(none.is_none());
    }

    #[test]
    fn pick_platform_asset_ignores_checksum_files() {
        let assets = vec![
            GhAsset {
                name: "Burnrate_0.3.0_arm64.dmg.sha256".to_string(),
                browser_download_url: "https://example.com/arm64.dmg.sha256".to_string(),
            },
            GhAsset {
                name: "Burnrate_0.3.0_arm64.dmg".to_string(),
                browser_download_url: "https://example.com/arm64.dmg".to_string(),
            },
            GhAsset {
                name: "burnrate-0.3.0-linux-x86_64.tar.gz.sha256".to_string(),
                browser_download_url: "https://example.com/linux.tar.gz.sha256".to_string(),
            },
            GhAsset {
                name: "burnrate-0.3.0-linux-x86_64.tar.gz".to_string(),
                browser_download_url: "https://example.com/linux.tar.gz".to_string(),
            },
        ];
        let picked = pick_platform_asset(&assets).unwrap();
        assert!(
            !picked.ends_with(".sha256"),
            "picked checksum asset: {picked}"
        );
    }

    #[test]
    fn pick_platform_asset_never_picks_wrong_os_or_arch() {
        let assets = vec![
            GhAsset {
                name: "Burnrate_0.3.0_arm64.dmg".to_string(),
                browser_download_url: "https://example.com/arm64.dmg".to_string(),
            },
            GhAsset {
                name: "burnrate-v0.3.0-x86_64-linux.tar.gz".to_string(),
                browser_download_url: "https://example.com/x86_64-linux.tar.gz".to_string(),
            },
        ];
        // Intel macOS must NOT pick the Linux x86_64 tarball or arm64 DMG
        assert_eq!(pick_platform_asset_for(&assets, "macos", "x86_64"), None);
        // ARM Linux must NOT pick the x86_64 Linux tarball
        assert_eq!(pick_platform_asset_for(&assets, "linux", "aarch64"), None);
        // Apple Silicon macOS picks the arm64 DMG
        assert_eq!(
            pick_platform_asset_for(&assets, "macos", "aarch64").as_deref(),
            Some("https://example.com/arm64.dmg")
        );
        // x86_64 Linux picks the x86_64 Linux tarball
        assert_eq!(
            pick_platform_asset_for(&assets, "linux", "x86_64").as_deref(),
            Some("https://example.com/x86_64-linux.tar.gz")
        );
    }
}
