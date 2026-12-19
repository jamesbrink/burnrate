//! Cross-agent `SKILL.md` installer (`agentskills.io` open standard),
//! optional `~/.local/bin/burnrate` CLI symlink helper, and MCP config snippet
//! generator.
//!
//! Writes a single canonical `SKILL.md` to `~/.agents/skills/burnrate/SKILL.md`
//! and links (or copies on platforms without symlinks) into detected agent
//! harness skill directories (`~/.claude/skills`, `~/.codex/skills`,
//! `~/.gemini/skills`, `~/.cursor/skills`, `~/.config/opencode/skills`, etc.),
//! automatically skipping harnesses whose `skills/` folder already resolves to
//! `~/.agents/skills`.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;

const SKILL_TEMPLATE: &str = include_str!("../assets/SKILL.md");
pub(crate) const SKILL_NAME: &str = "burnrate";
const MANAGED_MARKER: &str = "managed-by: burnrate";

/// Environment inputs for skill and CLI-link inspection/installation.
/// Parameterized so unit tests run completely isolated in `tempfile::tempdir()`.
#[derive(Debug, Clone)]
pub(crate) struct SkillEnv {
    pub home_dir: PathBuf,
    pub xdg_config_home: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
    pub current_exe: PathBuf,
    pub path_dirs: Vec<PathBuf>,
}

impl SkillEnv {
    pub(crate) fn current() -> Result<Self> {
        let home_dir =
            dirs::home_dir().ok_or_else(|| anyhow!("could not determine home directory"))?;
        let xdg_config_home = env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let claude_config_dir = env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let codex_home = env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let current_exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("burnrate"));
        let path_dirs = env::var_os("PATH")
            .map(|p| env::split_paths(&p).collect())
            .unwrap_or_default();
        Ok(Self {
            home_dir,
            xdg_config_home,
            claude_config_dir,
            codex_home,
            current_exe,
            path_dirs,
        })
    }

    pub(crate) fn canonical_skills_root(&self) -> PathBuf {
        self.home_dir.join(".agents").join("skills")
    }

    pub(crate) fn canonical_skill_dir(&self) -> PathBuf {
        self.canonical_skills_root().join(SKILL_NAME)
    }

    pub(crate) fn canonical_skill_file(&self) -> PathBuf {
        self.canonical_skill_dir().join("SKILL.md")
    }

    pub(crate) fn cli_link_path(&self) -> PathBuf {
        self.home_dir.join(".local").join("bin").join("burnrate")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum TargetInstallState {
    NotInstalled,
    Installed,
    UpdateAvailable,
    SharedWithUniversal,
    ConflictUnmanaged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillTargetStatus {
    pub id: String,
    pub display_name: String,
    pub skills_dir: PathBuf,
    pub skill_path: PathBuf,
    pub detected: bool,
    pub state: TargetInstallState,
    pub installed_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CliLinkStatus {
    pub link_path: PathBuf,
    pub current_exe: PathBuf,
    pub linked_to_current: bool,
    pub symlink_target: Option<PathBuf>,
    pub regular_file_exists: bool,
    pub on_path: bool,
    pub local_bin_in_path: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentIntegrationStatus {
    pub current_version: String,
    pub canonical_path: PathBuf,
    pub canonical_installed: bool,
    pub canonical_version: Option<String>,
    pub canonical_needs_update: bool,
    pub targets: Vec<SkillTargetStatus>,
    pub cli_link: CliLinkStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillInstallReport {
    pub version: String,
    pub canonical_path: PathBuf,
    pub installed_targets: Vec<String>,
    pub skipped_shared_targets: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillUninstallReport {
    pub removed_paths: Vec<PathBuf>,
}

struct TargetDef {
    id: &'static str,
    display_name: &'static str,
    skills_dir: PathBuf,
    detected: bool,
}

/// Render the embedded `agentskills.io`-compliant `SKILL.md` stamped with the
/// running Burnrate crate version.
pub(crate) fn render_skill_markdown() -> String {
    SKILL_TEMPLATE.replace("{{VERSION}}", env!("CARGO_PKG_VERSION"))
}

fn target_definitions(env: &SkillEnv) -> Vec<TargetDef> {
    let claude_root = env
        .claude_config_dir
        .clone()
        .unwrap_or_else(|| env.home_dir.join(".claude"));
    let codex_root = env
        .codex_home
        .clone()
        .unwrap_or_else(|| env.home_dir.join(".codex"));
    let gemini_root = env.home_dir.join(".gemini");
    let cursor_root = env.home_dir.join(".cursor");
    let xdg_config = env
        .xdg_config_home
        .clone()
        .unwrap_or_else(|| env.home_dir.join(".config"));
    let opencode_root = xdg_config.join("opencode");
    let opencode_data = env.home_dir.join(".local/share/opencode");
    let pi_root = env.home_dir.join(".pi");
    let omp_root = env.home_dir.join(".omp");
    let copilot_root = env.home_dir.join(".copilot");

    vec![
        TargetDef {
            id: "universal",
            display_name: "Universal (~/.agents/skills)",
            skills_dir: env.canonical_skills_root(),
            detected: true,
        },
        TargetDef {
            id: "claude",
            display_name: "Claude Code",
            skills_dir: claude_root.join("skills"),
            detected: claude_root.exists(),
        },
        TargetDef {
            id: "codex",
            display_name: "OpenAI Codex",
            skills_dir: codex_root.join("skills"),
            detected: codex_root.exists(),
        },
        TargetDef {
            id: "gemini",
            display_name: "Gemini CLI & Antigravity",
            skills_dir: gemini_root.join("skills"),
            detected: gemini_root.exists(),
        },
        TargetDef {
            id: "cursor",
            display_name: "Cursor",
            skills_dir: cursor_root.join("skills"),
            detected: cursor_root.exists(),
        },
        TargetDef {
            id: "opencode",
            display_name: "OpenCode",
            skills_dir: opencode_root.join("skills"),
            detected: opencode_root.exists() || opencode_data.exists(),
        },
        TargetDef {
            id: "pi",
            display_name: "Pi",
            skills_dir: pi_root.join("agent").join("skills"),
            detected: pi_root.exists(),
        },
        TargetDef {
            id: "omp",
            display_name: "OMP",
            skills_dir: omp_root.join("agent").join("skills"),
            detected: omp_root.exists(),
        },
        TargetDef {
            id: "copilot",
            display_name: "GitHub Copilot",
            skills_dir: copilot_root.join("skills"),
            detected: copilot_root.exists(),
        },
    ]
}

pub(crate) fn inspect_status(env: &SkillEnv) -> AgentIntegrationStatus {
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let canonical_root = env.canonical_skills_root();
    let canonical_root_canon = fs::canonicalize(&canonical_root).ok();
    let canonical_file = env.canonical_skill_file();
    let canonical_meta = inspect_skill_file(&canonical_file);
    let canonical_installed = canonical_meta.as_ref().is_some_and(|m| m.managed);
    let canonical_version = canonical_meta.as_ref().and_then(|m| m.version.clone());
    let canonical_needs_update =
        canonical_installed && canonical_version.as_deref() != Some(current_version.as_str());

    let targets = target_definitions(env)
        .into_iter()
        .map(|def| {
            let skill_dir = def.skills_dir.join(SKILL_NAME);
            let skill_file = skill_dir.join("SKILL.md");

            let shares_universal = def.id != "universal"
                && canonical_root_canon.is_some()
                && fs::canonicalize(&def.skills_dir).ok() == canonical_root_canon;

            let (state, installed_version) = if shares_universal {
                if canonical_installed {
                    (
                        TargetInstallState::SharedWithUniversal,
                        canonical_version.clone(),
                    )
                } else {
                    (TargetInstallState::NotInstalled, None)
                }
            } else {
                match inspect_skill_file(&skill_file) {
                    None => {
                        if fs::symlink_metadata(&skill_dir).is_ok() {
                            (TargetInstallState::ConflictUnmanaged, None)
                        } else {
                            (TargetInstallState::NotInstalled, None)
                        }
                    }
                    Some(meta) if !meta.managed => {
                        (TargetInstallState::ConflictUnmanaged, meta.version)
                    }
                    Some(meta) => {
                        let st = if meta.version.as_deref() == Some(current_version.as_str()) {
                            TargetInstallState::Installed
                        } else {
                            TargetInstallState::UpdateAvailable
                        };
                        (st, meta.version)
                    }
                }
            };

            SkillTargetStatus {
                id: def.id.to_string(),
                display_name: def.display_name.to_string(),
                skills_dir: def.skills_dir,
                skill_path: skill_file,
                detected: def.detected,
                state,
                installed_version,
            }
        })
        .collect();

    AgentIntegrationStatus {
        current_version,
        canonical_path: canonical_file,
        canonical_installed,
        canonical_version,
        canonical_needs_update,
        targets,
        cli_link: cli_link_status(env),
    }
}

/// Install or update the Burnrate `SKILL.md` into `~/.agents/skills/burnrate/` and
/// link it into the requested targets (`None` installs into `universal` + every
/// auto-detected agent target).
pub(crate) fn install_skill(
    env: &SkillEnv,
    selected_target_ids: Option<&[String]>,
    force: bool,
) -> Result<SkillInstallReport> {
    let defs = target_definitions(env);
    let selected: Vec<&TargetDef> = match selected_target_ids {
        Some(ids) => {
            let mut saw_all = false;
            let mut out = Vec::new();
            for id in ids {
                let norm = id.trim().to_ascii_lowercase();
                if norm == "all" {
                    saw_all = true;
                    continue;
                }
                let def = defs.iter().find(|d| d.id == norm).ok_or_else(|| {
                    let valid: Vec<&str> = defs.iter().map(|d| d.id).collect();
                    anyhow!(
                        "unknown agent target `{id}`; valid targets: all, {}",
                        valid.join(", ")
                    )
                })?;
                if !out
                    .iter()
                    .any(|existing: &&TargetDef| existing.id == def.id)
                {
                    out.push(def);
                }
            }
            if saw_all {
                defs.iter().filter(|d| d.detected).collect()
            } else {
                out
            }
        }
        None => defs.iter().filter(|d| d.detected).collect(),
    };

    if selected.is_empty() {
        bail!("no agent targets selected");
    }

    // Always write the canonical `SKILL.md` first as the single source of truth.
    let canonical_dir = env.canonical_skill_dir();
    let canonical_file = env.canonical_skill_file();
    ensure_safe_to_write_canonical(&canonical_dir, &canonical_file, force)?;
    if fs::symlink_metadata(&canonical_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        // Only reached when `force == true`; unlink symlink instead of following it.
        fs::remove_file(&canonical_dir)
            .with_context(|| format!("failed to remove symlink {}", canonical_dir.display()))?;
    }
    fs::create_dir_all(&canonical_dir)
        .with_context(|| format!("failed to create {}", canonical_dir.display()))?;
    let rendered = render_skill_markdown();
    write_atomic(&canonical_file, rendered.as_bytes())?;

    let canonical_root_canon = fs::canonicalize(env.canonical_skills_root()).ok();
    let mut installed_targets = vec!["universal".to_string()];
    let mut skipped_shared_targets = Vec::new();

    for def in selected {
        if def.id == "universal" {
            continue;
        }
        if canonical_root_canon.is_some()
            && fs::canonicalize(&def.skills_dir).ok() == canonical_root_canon
        {
            skipped_shared_targets.push(def.id.to_string());
            continue;
        }

        fs::create_dir_all(&def.skills_dir)
            .with_context(|| format!("failed to create {}", def.skills_dir.display()))?;
        let link_dir = def.skills_dir.join(SKILL_NAME);
        let link_file = link_dir.join("SKILL.md");

        // If already a symlink pointing to our canonical directory, nothing to change!
        if is_symlink_to(&link_dir, &canonical_dir) {
            installed_targets.push(def.id.to_string());
            continue;
        }

        ensure_safe_to_write_target(&link_dir, &link_file, &canonical_dir, force)?;
        remove_existing_path(&link_dir)?;

        if create_dir_symlink(&canonical_dir, &link_dir).is_err() {
            // Fallback for environments where symlinks are unavailable.
            fs::create_dir_all(&link_dir)
                .with_context(|| format!("failed to create {}", link_dir.display()))?;
            write_atomic(&link_file, rendered.as_bytes())?;
        }
        installed_targets.push(def.id.to_string());
    }

    Ok(SkillInstallReport {
        version: env!("CARGO_PKG_VERSION").to_string(),
        canonical_path: canonical_file,
        installed_targets,
        skipped_shared_targets,
    })
}

/// Remove Burnrate-managed skill entries from the requested targets (`None` removes
/// from all targets + canonical directory). Never removes unmanaged user files.
pub(crate) fn uninstall_skill(
    env: &SkillEnv,
    selected_target_ids: Option<&[String]>,
) -> Result<SkillUninstallReport> {
    let defs = target_definitions(env);
    let mut remove_all = selected_target_ids.is_none();
    let mut explicit_targets: Vec<&TargetDef> = Vec::new();
    if let Some(ids) = selected_target_ids {
        for id in ids {
            let norm = id.trim().to_ascii_lowercase();
            if norm == "all" {
                remove_all = true;
                continue;
            }
            if norm == "universal" {
                remove_all = true;
            }
            let def = defs
                .iter()
                .find(|d| d.id == norm)
                .ok_or_else(|| anyhow!("unknown agent target `{id}`"))?;
            if !explicit_targets
                .iter()
                .any(|existing| existing.id == def.id)
            {
                explicit_targets.push(def);
            }
        }
    }
    let targets_to_clean: Vec<&TargetDef> = if remove_all {
        defs.iter().collect()
    } else {
        explicit_targets
    };

    let canonical_dir = env.canonical_skill_dir();
    let canonical_root_canon = fs::canonicalize(env.canonical_skills_root()).ok();
    let mut removed_paths = Vec::new();

    // Remove per-agent links/copies first before removing canonical dir so symlink checks work.
    for def in &targets_to_clean {
        if def.id == "universal" {
            continue;
        }
        if canonical_root_canon.is_some()
            && fs::canonicalize(&def.skills_dir).ok() == canonical_root_canon
        {
            continue;
        }
        let link_dir = def.skills_dir.join(SKILL_NAME);
        if is_managed_skill_entry(&link_dir, &canonical_dir) {
            remove_existing_path(&link_dir)?;
            removed_paths.push(link_dir);
        }
    }

    if remove_all && is_managed_skill_entry(&canonical_dir, &canonical_dir) {
        remove_existing_path(&canonical_dir)?;
        removed_paths.push(canonical_dir);
    }

    Ok(SkillUninstallReport { removed_paths })
}

pub(crate) fn cli_link_status(env: &SkillEnv) -> CliLinkStatus {
    let link_path = env.cli_link_path();
    let local_bin = link_path.parent().map(Path::to_path_buf);
    let current_exe = env.current_exe.clone();
    let current_canon = fs::canonicalize(&current_exe).unwrap_or_else(|_| current_exe.clone());

    let meta = fs::symlink_metadata(&link_path).ok();
    let (symlink_target, regular_file_exists, linked_to_current) = match meta {
        Some(m) if m.file_type().is_symlink() => {
            let target = fs::read_link(&link_path).ok();
            let target_canon = fs::canonicalize(&link_path).ok();
            let matches = target_canon.as_ref().is_some_and(|c| c == &current_canon)
                || target.as_ref().is_some_and(|t| t == &current_exe);
            (target, false, matches)
        }
        Some(_) => (None, true, false),
        None => (None, false, false),
    };

    let local_bin_in_path = local_bin.as_ref().is_some_and(|bin_dir| {
        let bin_canon = fs::canonicalize(bin_dir).ok();
        env.path_dirs.iter().any(|p| {
            p == bin_dir
                || (bin_canon.is_some() && fs::canonicalize(p).ok().as_ref() == bin_canon.as_ref())
        })
    });

    let on_path = env.path_dirs.iter().any(|dir| {
        let candidate = dir.join("burnrate");
        fs::metadata(&candidate)
            .map(|m| m.is_file())
            .unwrap_or(false)
    });

    CliLinkStatus {
        link_path,
        current_exe,
        linked_to_current,
        symlink_target,
        regular_file_exists,
        on_path,
        local_bin_in_path,
    }
}

pub(crate) fn install_cli_link(env: &SkillEnv, force: bool) -> Result<CliLinkStatus> {
    let link_path = env.cli_link_path();
    if let Some(parent) = link_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }

    if let Ok(meta) = fs::symlink_metadata(&link_path) {
        if meta.file_type().is_symlink() {
            if !force && !is_burnrate_cli_symlink(&link_path, &env.current_exe) {
                bail!(
                    "{} is a symlink pointing to an unmanaged target; pass --force to replace it",
                    link_path.display()
                );
            }
            fs::remove_file(&link_path)
                .with_context(|| format!("failed to replace symlink {}", link_path.display()))?;
        } else if force {
            fs::remove_file(&link_path)
                .with_context(|| format!("failed to replace {}", link_path.display()))?;
        } else {
            bail!(
                "{} already exists as a regular file; pass --force to replace it",
                link_path.display()
            );
        }
    }

    create_file_symlink(&env.current_exe, &link_path)?;
    Ok(cli_link_status(env))
}

pub(crate) fn uninstall_cli_link(env: &SkillEnv) -> Result<bool> {
    let link_path = env.cli_link_path();
    let Ok(meta) = fs::symlink_metadata(&link_path) else {
        return Ok(false);
    };
    if !meta.file_type().is_symlink() || !is_burnrate_cli_symlink(&link_path, &env.current_exe) {
        bail!(
            "{} is not a Burnrate-managed symlink; refusing to delete it",
            link_path.display()
        );
    }
    fs::remove_file(&link_path)
        .with_context(|| format!("failed to remove {}", link_path.display()))?;
    Ok(true)
}

fn is_burnrate_cli_symlink(link_path: &Path, current_exe: &Path) -> bool {
    let Ok(target) = fs::read_link(link_path) else {
        return false;
    };
    if target == current_exe {
        return true;
    }
    if let (Ok(a), Ok(b)) = (fs::canonicalize(link_path), fs::canonicalize(current_exe))
        && a == b
    {
        return true;
    }
    target
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name == "burnrate" || name == "burnrate.exe")
}

/// Generate a copy-pasteable MCP server JSON snippet pointing at the resolved
/// Burnrate binary (`burnrate` if on PATH, otherwise the current executable path).
pub(crate) fn mcp_config_snippet(env: &SkillEnv) -> String {
    let status = cli_link_status(env);
    let command = if status.on_path {
        "burnrate".to_string()
    } else if status.linked_to_current {
        status.link_path.display().to_string()
    } else {
        env.current_exe.display().to_string()
    };
    serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "burnrate": {
                "command": command,
                "args": ["mcp"]
            }
        }
    }))
    .expect("serialize MCP config snippet")
}

struct ParsedSkillMeta {
    managed: bool,
    version: Option<String>,
}

fn inspect_skill_file(path: &Path) -> Option<ParsedSkillMeta> {
    let contents = fs::read_to_string(path).ok()?;
    let managed = contents.contains(MANAGED_MARKER);
    let version = extract_frontmatter_version(&contents);
    Some(ParsedSkillMeta { managed, version })
}

fn extract_frontmatter_version(contents: &str) -> Option<String> {
    let mut lines = contents.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("version:") {
            let val = rest.trim().trim_matches('"').trim_matches('\'').trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn ensure_safe_to_write_canonical(dir: &Path, skill_file: &Path, force: bool) -> Result<()> {
    if force {
        return Ok(());
    }
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        bail!(
            "{} is a symlink rather than a Burnrate-managed directory; pass --force to replace it",
            dir.display()
        );
    }
    if let Some(parsed) = inspect_skill_file(skill_file) {
        if !parsed.managed {
            bail!(
                "{} exists and is not managed by Burnrate; pass --force to overwrite",
                skill_file.display()
            );
        }
        return Ok(());
    }
    bail!(
        "{} already exists without a Burnrate-managed SKILL.md; pass --force to overwrite",
        dir.display()
    )
}

fn ensure_safe_to_write_target(
    dir: &Path,
    skill_file: &Path,
    canonical_dir: &Path,
    force: bool,
) -> Result<()> {
    if force {
        return Ok(());
    }
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        if is_symlink_to(dir, canonical_dir)
            || inspect_skill_file(skill_file).is_some_and(|p| p.managed)
        {
            return Ok(());
        }
        bail!(
            "{} is a symlink not managed by Burnrate; pass --force to overwrite",
            dir.display()
        );
    }
    if let Some(parsed) = inspect_skill_file(skill_file) {
        if !parsed.managed {
            bail!(
                "{} exists and is not managed by Burnrate; pass --force to overwrite",
                skill_file.display()
            );
        }
        return Ok(());
    }
    bail!(
        "{} already exists without a Burnrate-managed SKILL.md; pass --force to overwrite",
        dir.display()
    )
}

fn is_managed_skill_entry(entry: &Path, canonical_dir: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(entry) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        if is_symlink_to(entry, canonical_dir) {
            return true;
        }
        if let Ok(target) = fs::read_link(entry)
            && target == canonical_dir
        {
            return true;
        }
    }
    inspect_skill_file(&entry.join("SKILL.md")).is_some_and(|m| m.managed)
}

fn is_symlink_to(link: &Path, target: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(link) else {
        return false;
    };
    if !meta.file_type().is_symlink() {
        return false;
    }
    if let (Ok(a), Ok(b)) = (fs::canonicalize(link), fs::canonicalize(target)) {
        return a == b;
    }
    fs::read_link(link).is_ok_and(|raw| raw == target)
}

fn remove_existing_path(path: &Path) -> Result<()> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path).with_context(|| format!("failed to remove {}", path.display()))?;
    } else if meta.is_dir() {
        fs::remove_dir_all(path).with_context(|| format!("failed to remove {}", path.display()))?;
    }
    Ok(())
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let tmp = path.with_file_name(format!(".SKILL.md.tmp.{pid}.{nonce}"));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .with_context(|| format!("failed to create temp file {}", tmp.display()))?;
    file.write_all(data)
        .and_then(|()| file.sync_all())
        .with_context(|| format!("failed to write {}", tmp.display()))?;
    drop(file);
    fs::rename(&tmp, path).map_err(|err| {
        let _ = fs::remove_file(&tmp);
        anyhow!(
            "failed to move {} to {}: {err}",
            tmp.display(),
            path.display()
        )
    })?;
    Ok(())
}

#[cfg(unix)]
fn create_dir_symlink(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).with_context(|| {
        format!(
            "failed to symlink {} -> {}",
            link.display(),
            target.display()
        )
    })
}

#[cfg(not(unix))]
fn create_dir_symlink(_target: &Path, _link: &Path) -> Result<()> {
    bail!("directory symlinks require Unix")
}

#[cfg(unix)]
fn create_file_symlink(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).with_context(|| {
        format!(
            "failed to symlink {} -> {}",
            link.display(),
            target.display()
        )
    })
}

#[cfg(not(unix))]
fn create_file_symlink(_target: &Path, _link: &Path) -> Result<()> {
    bail!("CLI symlink management is only supported on macOS and Linux")
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    fn test_env(home: &Path, exe: &Path) -> SkillEnv {
        SkillEnv {
            home_dir: home.to_path_buf(),
            xdg_config_home: Some(home.join(".config")),
            claude_config_dir: None,
            codex_home: None,
            current_exe: exe.to_path_buf(),
            path_dirs: vec![home.join(".local/bin")],
        }
    }

    #[test]
    fn rendered_skill_matches_agentskills_frontmatter_standard() {
        let md = render_skill_markdown();
        assert!(md.starts_with("---\nname: burnrate\n"));
        assert!(md.contains("description:"));
        assert!(md.contains(MANAGED_MARKER));
        assert!(md.contains("--web-server"));
        assert!(md.contains("burnrate serve"));
        assert_eq!(
            extract_frontmatter_version(&md).as_deref(),
            Some(env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn install_update_and_uninstall_across_detected_agents_and_shared_symlink() {
        let dir = tempdir().unwrap();
        let home = dir.path();
        let fake_exe = home.join("Burnrate.app/Contents/MacOS/burnrate");
        fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
        fs::write(&fake_exe, b"bin").unwrap();

        // Simulate Claude Code + Gemini CLI installed; Claude already symlinks its skills/ to ~/.agents/skills.
        fs::create_dir_all(home.join(".agents/skills")).unwrap();
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::create_dir_all(home.join(".gemini")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(home.join(".agents/skills"), home.join(".claude/skills"))
            .unwrap();

        let env = test_env(home, &fake_exe);
        let report = install_skill(&env, None, false).unwrap();
        assert!(report.canonical_path.exists());
        assert!(report.installed_targets.contains(&"universal".to_string()));
        assert!(report.installed_targets.contains(&"gemini".to_string()));
        #[cfg(unix)]
        assert!(
            report
                .skipped_shared_targets
                .contains(&"claude".to_string())
        );

        let status = inspect_status(&env);
        assert!(status.canonical_installed);
        assert!(!status.canonical_needs_update);
        let gemini = status.targets.iter().find(|t| t.id == "gemini").unwrap();
        assert_eq!(gemini.state, TargetInstallState::Installed);
        #[cfg(unix)]
        {
            let claude = status.targets.iter().find(|t| t.id == "claude").unwrap();
            assert_eq!(claude.state, TargetInstallState::SharedWithUniversal);
        }

        // Uninstall cleanly removes burnrate skill without touching ~/.claude/skills symlink itself.
        let un = uninstall_skill(&env, None).unwrap();
        assert!(!un.removed_paths.is_empty());
        assert!(!home.join(".agents/skills/burnrate").exists());
        assert!(!home.join(".gemini/skills/burnrate").exists());
        assert!(home.join(".claude/skills").exists());
    }

    #[test]
    fn refuses_to_clobber_unmanaged_skill_without_force() {
        let dir = tempdir().unwrap();
        let home = dir.path();
        let fake_exe = home.join("burnrate");
        fs::write(&fake_exe, b"bin").unwrap();

        let custom_dir = home.join(".agents/skills/burnrate");
        fs::create_dir_all(&custom_dir).unwrap();
        fs::write(
            custom_dir.join("SKILL.md"),
            "---\nname: burnrate\ndescription: Custom user skill\n---\n",
        )
        .unwrap();

        let env = test_env(home, &fake_exe);
        let status = inspect_status(&env);
        assert!(!status.canonical_installed);
        assert_eq!(
            status.targets[0].state,
            TargetInstallState::ConflictUnmanaged
        );

        assert!(install_skill(&env, None, false).is_err());
        // With --force it overwrites cleanly.
        install_skill(&env, None, true).unwrap();
        assert!(inspect_status(&env).canonical_installed);
    }

    #[test]
    fn cli_link_install_status_and_uninstall() {
        let dir = tempdir().unwrap();
        let home = dir.path();
        let fake_exe = home.join("burnrate-bin");
        fs::write(&fake_exe, b"bin").unwrap();

        let env = test_env(home, &fake_exe);
        assert!(!cli_link_status(&env).linked_to_current);

        let installed = install_cli_link(&env, false).unwrap();
        assert!(installed.linked_to_current);
        assert!(installed.local_bin_in_path);

        let snippet = mcp_config_snippet(&env);
        assert!(snippet.contains("\"mcpServers\""));
        assert!(snippet.contains("\"mcp\""));

        assert!(uninstall_cli_link(&env).unwrap());
        assert!(!cli_link_status(&env).linked_to_current);
    }
}
