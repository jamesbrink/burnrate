//! Cross-platform "Open at Login" helper (macOS LaunchAgent plist & Linux XDG autostart).

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};

#[cfg(target_os = "macos")]
const LAUNCH_AGENT_LABEL: &str = "com.jamesbrink.burnrate";

pub(crate) fn is_enabled() -> bool {
    let Ok(path) = entry_path() else {
        return false;
    };
    let Ok(contents) = fs::read_to_string(&path) else {
        return false;
    };
    extract_executable(&contents).is_some_and(|exe| Path::new(&exe).exists())
}

#[cfg(target_os = "macos")]
fn extract_executable(plist: &str) -> Option<String> {
    let after_key = plist.split("<key>ProgramArguments</key>").nth(1)?;
    let after_open = after_key.split("<string>").nth(1)?;
    let raw = after_open.split("</string>").next()?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(
        raw.replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'"),
    )
}

#[cfg(target_os = "linux")]
fn extract_executable(desktop: &str) -> Option<String> {
    for line in desktop.lines() {
        if let Some(rest) = line.trim().strip_prefix("Exec=") {
            let trimmed = rest.trim().trim_matches('"');
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn extract_executable(_contents: &str) -> Option<String> {
    None
}

pub(crate) fn set_enabled(enabled: bool) -> Result<()> {
    let path = entry_path()?;
    if !enabled {
        if path.exists() {
            fs::remove_file(&path)
                .with_context(|| format!("failed to remove {}", path.display()))?;
        }
        return Ok(());
    }

    let exe = std::env::current_exe().context("failed to resolve current executable path")?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let contents = render_entry(&exe);
    fs::write(&path, contents).with_context(|| format!("failed to write {}", path.display()))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn entry_path() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("could not determine home directory"))?;
    Ok(home
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{LAUNCH_AGENT_LABEL}.plist")))
}

#[cfg(target_os = "linux")]
fn entry_path() -> Result<PathBuf> {
    let cfg = dirs::config_dir().ok_or_else(|| anyhow!("could not determine config directory"))?;
    Ok(cfg.join("autostart").join("burnrate.desktop"))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn entry_path() -> Result<PathBuf> {
    Err(anyhow!("Open at Login is not supported on this platform"))
}

#[cfg(target_os = "macos")]
fn render_entry(exe: &Path) -> String {
    let escaped = xml_escape(&exe.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{escaped}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    )
}

#[cfg(target_os = "linux")]
fn render_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Burnrate\nExec=\"{}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exe.display()
    )
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn render_entry(_exe: &Path) -> String {
    String::new()
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_valid_autostart_entry_and_escapes_xml() {
        assert_eq!(xml_escape("a&b<c>\"d\""), "a&amp;b&lt;c&gt;&quot;d&quot;");
        let content = render_entry(Path::new(
            "/Applications/Burnrate.app/Contents/MacOS/burnrate",
        ));
        assert!(content.contains("burnrate"));
    }
}
