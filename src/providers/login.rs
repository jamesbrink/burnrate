//! Interactive sign-in for Claude Code, Codex (browser + device auth), and Antigravity.
//!
//! Burnrate shells out to the official provider CLIs (`claude`, `codex`, `agy`),
//! streams an allowlist-redacted view of their output to the UI via an `mpsc`
//! channel (surfacing auth URLs and one-time device codes), opens the browser
//! when appropriate, then verifies the result and reads the account email.

use std::{process::Stdio, sync::Mutex, time::Duration};

use anyhow::{Result, anyhow};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
    task::AbortHandle,
    time::timeout,
};

use crate::models::{LoginMethod, LoginProgress, ProviderKind};

use super::{antigravity, claude, codex};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(180);
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default)]
pub(crate) struct LoginOutcome {
    pub email: Option<String>,
}

pub(crate) async fn ensure_provider_login_supported(
    provider: ProviderKind,
    method: LoginMethod,
) -> Result<()> {
    match (provider, method) {
        (ProviderKind::ClaudeCode, LoginMethod::Browser) => claude::ensure_login_supported().await,
        (ProviderKind::Codex, LoginMethod::Browser | LoginMethod::DeviceAuth) => Ok(()),
        (ProviderKind::Antigravity, LoginMethod::Browser) => Ok(()),
        _ => Err(anyhow!(
            "That sign-in method is not supported for {}.",
            provider.display_name()
        )),
    }
}

/// Single-flight guard for interactive logins.
#[derive(Default)]
pub(crate) struct LoginManager {
    active: Mutex<Option<ActiveLogin>>,
}

struct ActiveLogin {
    account_id: String,
    is_reauth: bool,
    abort: Option<AbortHandle>,
    input: mpsc::UnboundedSender<String>,
}

impl LoginManager {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn reserve(
        &self,
        account_id: &str,
        is_reauth: bool,
        input: mpsc::UnboundedSender<String>,
    ) -> Result<()> {
        let mut guard = self.active.lock().expect("login manager lock");
        if let Some(active) = guard.as_ref() {
            return Err(anyhow!(
                "A sign-in is already in progress for {}.",
                active.account_id
            ));
        }
        *guard = Some(ActiveLogin {
            account_id: account_id.to_string(),
            is_reauth,
            abort: None,
            input,
        });
        Ok(())
    }

    pub(crate) fn attach(&self, account_id: &str, abort: AbortHandle) {
        let mut guard = self.active.lock().expect("login manager lock");
        if let Some(active) = guard.as_mut()
            && active.account_id == account_id
        {
            active.abort = Some(abort);
        }
    }

    pub(crate) fn submit_input(&self, account_id: &str, input: String) -> Result<()> {
        let guard = self.active.lock().expect("login manager lock");
        let Some(active) = guard.as_ref() else {
            return Err(anyhow!("No sign-in is in progress."));
        };
        if active.account_id != account_id {
            return Err(anyhow!("That sign-in is no longer active."));
        }
        active
            .input
            .send(input)
            .map_err(|_| anyhow!("The sign-in process is no longer accepting input."))
    }

    pub(crate) fn finish(&self, account_id: &str) {
        let mut guard = self.active.lock().expect("login manager lock");
        if guard
            .as_ref()
            .is_some_and(|active| active.account_id == account_id)
        {
            *guard = None;
        }
    }

    pub(crate) fn cancel(&self, account_id: &str) -> Option<bool> {
        let mut guard = self.active.lock().expect("login manager lock");
        let active = guard.as_ref()?;
        if active.account_id != account_id {
            return None;
        }
        let is_reauth = active.is_reauth;
        if let Some(abort) = active.abort.as_ref() {
            abort.abort();
        }
        *guard = None;
        Some(is_reauth)
    }
}

pub(crate) async fn run_login(
    provider: ProviderKind,
    method: LoginMethod,
    account_id: String,
    config_dir: Option<String>,
    email_hint: Option<String>,
    input_rx: mpsc::UnboundedReceiver<String>,
    progress_tx: mpsc::UnboundedSender<LoginProgress>,
) -> Result<LoginOutcome> {
    let (binary, args, env_key) = login_command(provider, method, email_hint.as_deref())?;
    let id = account_id.clone();
    let mut on_progress = move |line: &str, url: Option<&str>, device_code: Option<&str>| {
        let needs_code = provider == ProviderKind::ClaudeCode && url.is_some();
        let display_line = if needs_code {
            "Copy the authentication code from the browser, then paste it below."
        } else {
            line
        };
        let _ = progress_tx.send(LoginProgress {
            id: id.clone(),
            line: display_line.to_string(),
            url: url.map(str::to_string),
            device_code: device_code.map(str::to_string),
            needs_code,
        });
    };

    let auto_open_browser = provider != ProviderKind::ClaudeCode;
    run_login_inner(
        &binary,
        &args,
        env_key,
        config_dir.as_deref(),
        auto_open_browser,
        input_rx,
        &mut on_progress,
    )
    .await?;

    let email = verify(provider, config_dir.as_deref()).await?;
    Ok(LoginOutcome { email })
}

#[cfg(target_os = "macos")]
pub(crate) fn delete_claude_keychain(account: &crate::models::AccountConfig) {
    claude::delete_keychain_credentials(account);
}

#[cfg(target_os = "macos")]
pub(crate) fn delete_claude_keychain_for_dir(config_dir: Option<&str>) {
    claude::delete_keychain_credentials_for_dir(config_dir);
}

pub(crate) async fn run_logout(provider: ProviderKind, config_dir: Option<&str>) -> Result<()> {
    let (binary, args, env_key) = logout_command(provider)?;
    let resolved = super::resolve_cli(&binary);
    let mut command = Command::new(&resolved);
    command
        .args(&args)
        .env("PATH", super::augmented_path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    super::strip_credential_env(&mut command);
    if let Some(env_key) = env_key
        && let Some(dir) = config_dir.map(str::trim).filter(|dir| !dir.is_empty())
    {
        command.env(env_key, dir);
    }
    let status = timeout(LOGOUT_TIMEOUT, command.status())
        .await
        .map_err(|_| anyhow!("Sign-out timed out."))?
        .map_err(|err| anyhow!("Failed to run sign-out: {err}"))?;
    if !status.success() {
        return Err(anyhow!("{} sign-out did not complete.", provider.as_str()));
    }
    Ok(())
}

type ProgressCallback<'a> = &'a mut (dyn FnMut(&str, Option<&str>, Option<&str>) + Send);

async fn run_login_inner(
    binary: &str,
    args: &[String],
    env_key: Option<&str>,
    config_dir: Option<&str>,
    open_browser: bool,
    mut input_rx: mpsc::UnboundedReceiver<String>,
    on_progress: ProgressCallback<'_>,
) -> Result<()> {
    let resolved = super::resolve_cli(binary);
    let mut command = Command::new(&resolved);
    command
        .args(args)
        .env("PATH", super::augmented_path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    super::strip_credential_env(&mut command);
    if let Some(env_key) = env_key
        && let Some(dir) = config_dir.filter(|dir| !dir.trim().is_empty())
    {
        command.env(env_key, dir);
    }
    let mut child = command.spawn().map_err(|err| {
        anyhow!(
            "Failed to launch `{binary}`: {err}. Ensure the CLI is installed or set BURNRATE_*_BIN."
        )
    })?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| anyhow!("no stdin for sign-in process"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("no stdout from sign-in process"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("no stderr from sign-in process"))?;
    let mut out = BufReader::new(stdout).lines();
    let mut err = BufReader::new(stderr).lines();
    let mut opened = false;
    let mut input_done = false;
    let mut last_status: Option<String> = None;

    let status = timeout(LOGIN_TIMEOUT, async {
        let (mut out_done, mut err_done) = (false, false);
        while !(out_done && err_done) {
            let line = tokio::select! {
                input = input_rx.recv(), if !input_done => {
                    match input {
                        Some(input) => {
                            let mut input = input.trim().to_string();
                            if !input.ends_with('\n') {
                                input.push('\n');
                            }
                            stdin.write_all(input.as_bytes()).await?;
                            stdin.flush().await?;
                        }
                        None => input_done = true,
                    }
                    None
                },
                res = out.next_line(), if !out_done => match res? {
                    Some(line) => Some(line),
                    None => { out_done = true; None }
                },
                res = err.next_line(), if !err_done => match res? {
                    Some(line) => Some(line),
                    None => { err_done = true; None }
                },
            };
            let Some(line) = line else { continue };
            let device_code = extract_device_code(&line);
            if let Some(url) = extract_url(&line) {
                if open_browser && !opened {
                    let _ = open::that(&url);
                }
                opened = true;
                on_progress(
                    "Opening your browser to finish signing in…",
                    Some(&url),
                    device_code.as_deref(),
                );
            } else if let Some(safe) = sanitize_line(&line) {
                last_status = Some(safe.clone());
                on_progress(&safe, None, device_code.as_deref());
            }
        }
        Ok::<_, anyhow::Error>(child.wait().await?)
    })
    .await
    .map_err(|_| {
        anyhow!(
            "Sign-in timed out after {} seconds.",
            LOGIN_TIMEOUT.as_secs()
        )
    })??;

    if !status.success() {
        return Err(anyhow!(
            "{}",
            format_login_exit_error(last_status.as_deref())
        ));
    }
    Ok(())
}

fn format_login_exit_error(last_status: Option<&str>) -> String {
    let detail = last_status
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("the CLI exited before authenticating");
    let detail = detail.strip_prefix("error: ").unwrap_or(detail).trim();
    format!("Sign-in did not complete: {detail}")
}

fn login_command(
    provider: ProviderKind,
    method: LoginMethod,
    email_hint: Option<&str>,
) -> Result<(String, Vec<String>, Option<&'static str>)> {
    match (provider, method) {
        (ProviderKind::ClaudeCode, LoginMethod::Browser) => Ok((
            claude::claude_binary(),
            claude::claude_login_args(email_hint),
            Some("CLAUDE_CONFIG_DIR"),
        )),
        (ProviderKind::Codex, LoginMethod::Browser) => Ok((
            codex::codex_binary(),
            codex::codex_login_args(),
            Some("CODEX_HOME"),
        )),
        (ProviderKind::Codex, LoginMethod::DeviceAuth) => Ok((
            codex::codex_binary(),
            vec!["login".to_string(), "--device-auth".to_string()],
            Some("CODEX_HOME"),
        )),
        (ProviderKind::Antigravity, LoginMethod::Browser) => Ok((
            antigravity::agy_binary_name(),
            vec!["login".to_string()],
            None,
        )),
        _ => Err(anyhow!(
            "Interactive sign-in is not available for {}.",
            provider.display_name()
        )),
    }
}

fn logout_command(provider: ProviderKind) -> Result<(String, Vec<String>, Option<&'static str>)> {
    match provider {
        ProviderKind::ClaudeCode => Ok((
            claude::claude_binary(),
            claude::claude_logout_args(),
            Some("CLAUDE_CONFIG_DIR"),
        )),
        ProviderKind::Codex => Ok((
            codex::codex_binary(),
            codex::codex_logout_args(),
            Some("CODEX_HOME"),
        )),
        ProviderKind::Antigravity => Ok((
            antigravity::agy_binary_name(),
            vec!["logout".to_string()],
            None,
        )),
        _ => Err(anyhow!(
            "Sign-out is not available for {}.",
            provider.display_name()
        )),
    }
}

async fn verify(provider: ProviderKind, config_dir: Option<&str>) -> Result<Option<String>> {
    match provider {
        ProviderKind::ClaudeCode => claude::login_verify(config_dir).await,
        ProviderKind::Codex => codex::login_verify(config_dir),
        ProviderKind::Antigravity => {
            let bin = super::resolve_cli(&antigravity::agy_binary_name());
            Ok(antigravity::read_agy_email(&bin).await)
        }
        _ => Ok(None),
    }
}

fn extract_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches(['.', ',', ')', ']', '}', '"', '\'']);
    (url.len() > "https://".len()).then(|| url.to_string())
}

/// Detect OAuth device-flow user codes such as `ABCD-1234` or `WXYZ-56789`.
fn extract_device_code(line: &str) -> Option<String> {
    for token in line.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        if let Some((left, right)) = cleaned.split_once('-')
            && (3..=6).contains(&left.len())
            && (3..=6).contains(&right.len())
            && left
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && right
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && (left.chars().any(|c| c.is_ascii_uppercase())
                || right.chars().any(|c| c.is_ascii_uppercase()))
        {
            return Some(cleaned.to_string());
        }
    }
    None
}

fn contains_secret(line: &str) -> bool {
    line.contains("sk-ant-") || line.contains("eyJ") || has_long_token_run(line)
}

fn has_long_token_run(line: &str) -> bool {
    let mut run = 0usize;
    for ch in line.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            run += 1;
            if run >= 40 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

fn sanitize_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || contains_secret(trimmed) {
        return None;
    }
    Some(trimmed.chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_device_auth_codes_without_matching_urls() {
        assert_eq!(
            extract_device_code("Enter one-time code: ABCD-1234 at https://auth.openai.com/device"),
            Some("ABCD-1234".to_string())
        );
        assert_eq!(extract_device_code("https://example.com/foo-bar"), None);
    }

    #[test]
    fn redacts_tokens_and_jwts() {
        assert!(sanitize_line("token: sk-ant-oat01-secret").is_none());
        assert!(sanitize_line("eyJhbGciOiJIUzI1NiJ9.payload").is_none());
        assert_eq!(
            sanitize_line("Waiting for browser authorization..."),
            Some("Waiting for browser authorization...".to_string())
        );
    }
}
