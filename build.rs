//! Embeds the build commit SHA (when available from CI or git) so nightly
//! self-updates can avoid re-installing the commit already running.

use std::{path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=BURNRATE_GIT_SHA");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");

    if let Some(git_dir) = resolve_git_dir(Path::new(".git")) {
        let head_path = git_dir.join("HEAD");
        if head_path.exists() {
            println!("cargo:rerun-if-changed={}", head_path.display());
            if let Ok(head) = std::fs::read_to_string(&head_path)
                && let Some(ref_rel) = head.trim().strip_prefix("ref:")
            {
                let ref_path = git_dir.join(ref_rel.trim());
                if ref_path.exists() {
                    println!("cargo:rerun-if-changed={}", ref_path.display());
                }
            }
        }
        let packed_refs = git_dir.join("packed-refs");
        if packed_refs.exists() {
            println!("cargo:rerun-if-changed={}", packed_refs.display());
        }
    }

    // Prefer explicit BURNRATE_GIT_SHA, then the checked-out commit via git
    // (accurate even on workflow_dispatch tag builds), then GITHUB_SHA.
    let sha = std::env::var("BURNRATE_GIT_SHA")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            Command::new("git")
                .args(["rev-parse", "HEAD"])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| String::from_utf8(out.stdout).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            std::env::var("GITHUB_SHA")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_default();

    println!("cargo:rustc-env=BURNRATE_GIT_SHA={sha}");
}

fn resolve_git_dir(dot_git: &Path) -> Option<std::path::PathBuf> {
    if dot_git.is_dir() {
        return Some(dot_git.to_path_buf());
    }
    if dot_git.is_file() {
        let content = std::fs::read_to_string(dot_git).ok()?;
        let rel = content.trim().strip_prefix("gitdir:")?.trim();
        let path = Path::new(rel);
        return Some(if path.is_absolute() {
            path.to_path_buf()
        } else {
            dot_git.parent().unwrap_or(Path::new(".")).join(path)
        });
    }
    None
}
