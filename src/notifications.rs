//! Usage threshold & error desktop notifications with hysteresis and reset-window deduplication.

use std::{
    collections::HashMap,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};

use crate::models::{
    AccountConfig, AppSettings, SnapshotStatus, UsageBucketSnapshot, UsageSnapshot,
};

const ERROR_RENOTIFY_COOLDOWN: Duration = Duration::from_secs(6 * 3_600);
const HYSTERESIS_DROP_PCT: f64 = 5.0;
/// Ignore sub-2-minute `reset_at` clock drift returned by provider APIs across polls.
const RESET_ROLLOVER_MIN_ADVANCE_SECS: i64 = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotificationMessage {
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub is_critical: bool,
}

#[derive(Debug, Clone)]
struct FiredBucketAlert {
    reset_at: Option<DateTime<Utc>>,
    threshold_pct: f64,
}

#[derive(Debug, Clone)]
struct FiredErrorAlert {
    fired_at: Instant,
}

/// Stateful deduplicating evaluator that decides which desktop notifications to
/// emit on each snapshot refresh without spamming repeated alerts.
#[derive(Debug, Default)]
pub(crate) struct NotificationEvaluator {
    fired_buckets: HashMap<(String, String), FiredBucketAlert>,
    fired_errors: HashMap<String, FiredErrorAlert>,
}

impl NotificationEvaluator {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Seeds deduplication state from persisted startup snapshots so launching or
    /// restarting Burnrate does not re-fire alerts for already-crossed windows or
    /// already-known errors.
    pub(crate) fn seed_from_cached(
        &mut self,
        accounts: &[AccountConfig],
        snapshots: &[UsageSnapshot],
        settings: &AppSettings,
    ) {
        // Run evaluation and discard the initial messages, populating `fired_*`.
        let _ = self.evaluate_at(accounts, snapshots, settings, Instant::now(), Utc::now());
    }

    /// Evaluates `snapshots` against `accounts` & `settings`, returning newly
    /// triggered notifications and updating internal deduplication state.
    pub(crate) fn evaluate(
        &mut self,
        accounts: &[AccountConfig],
        snapshots: &[UsageSnapshot],
        settings: &AppSettings,
    ) -> Vec<NotificationMessage> {
        self.evaluate_at(accounts, snapshots, settings, Instant::now(), Utc::now())
    }

    fn evaluate_at(
        &mut self,
        accounts: &[AccountConfig],
        snapshots: &[UsageSnapshot],
        settings: &AppSettings,
        now: Instant,
        wall_now: DateTime<Utc>,
    ) -> Vec<NotificationMessage> {
        if !settings.notifications_enabled {
            return Vec::new();
        }

        let mut out = Vec::new();

        for snapshot in snapshots {
            let Some(account) = accounts.iter().find(|a| a.id == snapshot.account_id) else {
                continue;
            };
            if !account.enabled || !account.notifications.enabled {
                continue;
            }

            // 1. Evaluate per-bucket usage thresholds (skip stale cached fallback snapshots)
            if snapshot.status != SnapshotStatus::Stale {
                for bucket in &snapshot.usage_buckets {
                    // Never alert on Day-1 linear extrapolations (`local-projected`).
                    if bucket.id.eq_ignore_ascii_case("local-projected") {
                        continue;
                    }
                    let Some(used_pct) = bucket_used_pct(bucket) else {
                        continue;
                    };
                    let (rule_enabled, threshold_pct) =
                        account.notifications.effective_rule_for_bucket(
                            bucket,
                            settings.default_notification_threshold_pct,
                        );
                    let key = (account.id.clone(), bucket.id.to_ascii_lowercase());

                    if !rule_enabled {
                        self.fired_buckets.remove(&key);
                        continue;
                    }

                    if let Some(prev) = self.fired_buckets.get(&key).cloned() {
                        let window_rolled = match (prev.reset_at, bucket.reset_at) {
                            (Some(prev_r), Some(curr_r)) => {
                                (curr_r - prev_r).num_seconds() > RESET_ROLLOVER_MIN_ADVANCE_SECS
                                    || prev_r <= wall_now
                            }
                            (Some(prev_r), None) => prev_r <= wall_now,
                            _ => false,
                        };
                        let dropped_below_hysteresis =
                            used_pct + HYSTERESIS_DROP_PCT < prev.threshold_pct;
                        // If user raised threshold above current usage (e.g. 75% -> 90% at 82%),
                        // re-arm so we notify when usage later crosses the new 90% bar.
                        let raised_threshold_rearmed =
                            threshold_pct > prev.threshold_pct && used_pct < threshold_pct;
                        if window_rolled || dropped_below_hysteresis || raised_threshold_rearmed {
                            self.fired_buckets.remove(&key);
                        } else {
                            // Keep suppressing for this window; track lowered threshold cleanly
                            // without spuriously re-firing an already-alerted bucket.
                            if let Some(entry) = self.fired_buckets.get_mut(&key) {
                                entry.threshold_pct = entry.threshold_pct.min(threshold_pct);
                            }
                            continue;
                        }
                    }

                    if used_pct >= threshold_pct {
                        self.fired_buckets.insert(
                            key,
                            FiredBucketAlert {
                                reset_at: bucket.reset_at,
                                threshold_pct,
                            },
                        );
                        let pct_round = used_pct.round() as u32;
                        let thr_round = threshold_pct.round() as u32;
                        let remaining_pct = (100.0 - used_pct).max(0.0).round() as u32;
                        let body = if bucket.unit == "%" {
                            format!(
                                "{} reached {pct_round}% used ({remaining_pct}% left — threshold {thr_round}%).",
                                bucket.label
                            )
                        } else if let Some(limit) = bucket.limit {
                            format!(
                                "{} reached {pct_round}% of {:.0} {} limit (threshold {thr_round}%).",
                                bucket.label, limit, bucket.unit
                            )
                        } else {
                            format!(
                                "{} reached {pct_round}% used (threshold {thr_round}%).",
                                bucket.label
                            )
                        };
                        out.push(NotificationMessage {
                            title: format!("Burnrate — {}", account.label),
                            subtitle: format!("{} quota at {pct_round}%", bucket.label),
                            body,
                            is_critical: used_pct >= 95.0,
                        });
                    }
                }
            }

            // 2. Evaluate session-expired / error notifications
            match snapshot.status {
                SnapshotStatus::Error => {
                    if settings.notify_on_errors && account.notifications.notify_on_error {
                        let should_fire = self.fired_errors.get(&account.id).is_none_or(|prev| {
                            now.duration_since(prev.fired_at) >= ERROR_RENOTIFY_COOLDOWN
                        });
                        if should_fire {
                            self.fired_errors
                                .insert(account.id.clone(), FiredErrorAlert { fired_at: now });
                            let raw = snapshot
                                .message
                                .as_deref()
                                .unwrap_or("Account refresh failed.");
                            let summary = concise_notification_error(raw);
                            out.push(NotificationMessage {
                                title: format!("Burnrate — {}", account.label),
                                subtitle: "Attention needed".to_string(),
                                body: summary,
                                is_critical: true,
                            });
                        }
                    }
                }
                SnapshotStatus::Healthy | SnapshotStatus::Warning | SnapshotStatus::Exhausted => {
                    // Only re-arm error notifications on genuine recovery (not Stale fallback).
                    self.fired_errors.remove(&account.id);
                }
                SnapshotStatus::Stale
                | SnapshotStatus::ManualPending
                | SnapshotStatus::NotConfigured => {}
            }
        }

        out
    }
}

/// Computes `0..=100` percentage used for any bounded quota/budget bucket.
pub(crate) fn bucket_used_pct(bucket: &UsageBucketSnapshot) -> Option<f64> {
    if bucket.unit == "%" {
        let used = if bucket.used > 0.0 || bucket.remaining.is_none() {
            bucket.used
        } else {
            100.0 - bucket.remaining.unwrap_or(100.0)
        };
        return Some(used.clamp(0.0, 100.0));
    }
    let limit = bucket.limit.filter(|l| *l > 0.0)?;
    let used = if bucket.unit == "credits" {
        if let Some(rem) = bucket.remaining {
            (limit - rem).max(0.0)
        } else {
            bucket.used
        }
    } else {
        bucket.used
    };
    Some(((used / limit) * 100.0).clamp(0.0, 100.0))
}

fn concise_notification_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("invalid_grant")
        || lower.contains("token expired")
        || lower.contains("refresh token expired")
        || lower.contains("401 unauthorized")
        || lower.contains("not signed in")
    {
        return "Session expired — sign in again to resume monitoring.".to_string();
    }
    if lower.contains("accessdenied") || lower.contains("403 forbidden") {
        return "Access denied — check credentials or permissions.".to_string();
    }
    let first_line = raw.lines().next().unwrap_or(raw).trim();
    if first_line.chars().count() > 110 {
        let mut s: String = first_line.chars().take(107).collect();
        s.push('…');
        s
    } else {
        first_line.to_string()
    }
}

/// Dispatches native OS notifications asynchronously (best-effort, never blocks UI).
pub(crate) fn dispatch_notifications(messages: Vec<NotificationMessage>) {
    if messages.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for msg in messages {
            let _ = send_native_notification(&msg);
        }
    });
}

/// Sends a test notification and returns `Ok(())` or an actionable error string
/// so Settings → Send Test can surface real OS delivery feedback.
pub(crate) fn send_test_notification_blocking() -> Result<(), String> {
    send_native_notification(&NotificationMessage {
        title: "Burnrate".to_string(),
        subtitle: "Notifications enabled".to_string(),
        body: "You'll be alerted when an account reaches its configured usage threshold."
            .to_string(),
        is_critical: false,
    })
}

#[cfg(target_os = "macos")]
fn send_native_notification(msg: &NotificationMessage) -> Result<(), String> {
    let sound_clause = if msg.is_critical {
        " sound name \"Basso\""
    } else {
        " sound name \"default\""
    };
    let script = format!(
        "display notification \"{}\" with title \"{}\" subtitle \"{}\"{sound_clause}",
        escape_applescript(&msg.body),
        escape_applescript(&msg.title),
        escape_applescript(&msg.subtitle),
    );
    let output = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed to invoke macOS osascript: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            Err(
                "macOS declined notification delivery. Check System Settings → Notifications."
                    .to_string(),
            )
        } else {
            Err(format!("Notification delivery failed: {stderr}"))
        }
    }
}

#[cfg(target_os = "linux")]
fn send_native_notification(msg: &NotificationMessage) -> Result<(), String> {
    let urgency = if msg.is_critical {
        "critical"
    } else {
        "normal"
    };
    let title = if msg.subtitle.is_empty() {
        msg.title.clone()
    } else {
        format!("{} — {}", msg.title, msg.subtitle)
    };
    let output = Command::new("notify-send")
        .args([
            "--app-name=Burnrate",
            "--urgency",
            urgency,
            "--",
            &title,
            &msg.body,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("notify-send unavailable ({e}). Install libnotify-bin."))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "notify-send returned a non-zero exit status.".to_string()
        } else {
            format!("notify-send failed: {stderr}")
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn send_native_notification(_msg: &NotificationMessage) -> Result<(), String> {
    Err("Desktop notifications are not supported on this platform.".to_string())
}

#[cfg(any(target_os = "macos", test))]
fn escape_applescript(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use chrono::Duration as ChronoDuration;

    use super::*;
    use crate::models::{
        AccountNotificationConfig, BucketNotificationRule, ProviderKind, RefreshPolicy,
        SecretStorageMode,
    };

    fn make_account(id: &str, notifications: AccountNotificationConfig) -> AccountConfig {
        let now = Utc::now();
        AccountConfig {
            id: id.to_string(),
            provider: ProviderKind::ClaudeCode,
            label: "Claude".to_string(),
            enabled: true,
            auto_detected: true,
            credential_path: None,
            endpoint_override: None,
            secret_storage: SecretStorageMode::Keyring,
            keyring_account: None,
            plaintext_secret: None,
            email: None,
            config_dir: None,
            aws_profile: None,
            aws_region: None,
            aws_monthly_budget_usd: None,
            aws_categories: Vec::new(),
            copilot_plan: None,
            copilot_custom_limit: None,
            refresh_policy: RefreshPolicy::Inherit,
            monthly_budget_usd: None,
            notifications,
            order_index: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn make_snapshot(
        id: &str,
        buckets: Vec<UsageBucketSnapshot>,
        status: SnapshotStatus,
    ) -> UsageSnapshot {
        UsageSnapshot {
            account_id: id.to_string(),
            provider: ProviderKind::ClaudeCode,
            label: "Claude".to_string(),
            status,
            email: None,
            subscription: None,
            usage_buckets: buckets,
            quota: None,
            message: (status == SnapshotStatus::Error).then(|| "invalid_grant".to_string()),
            fetched_at: Utc::now(),
        }
    }

    fn pct_bucket(
        id: &str,
        label: &str,
        used: f64,
        reset_at: Option<DateTime<Utc>>,
    ) -> UsageBucketSnapshot {
        UsageBucketSnapshot {
            id: id.to_string(),
            label: label.to_string(),
            window: None,
            used,
            limit: Some(100.0),
            remaining: Some((100.0 - used).max(0.0)),
            unit: "%".to_string(),
            reset_at,
            status: SnapshotStatus::Healthy,
        }
    }

    #[test]
    fn global_toggle_suppresses_all_notifications() {
        let mut eval = NotificationEvaluator::new();
        let acc = make_account("c1", AccountNotificationConfig::default());
        let snap = make_snapshot(
            "c1",
            vec![pct_bucket("weekly", "Weekly", 90.0, None)],
            SnapshotStatus::Warning,
        );
        let settings = AppSettings {
            notifications_enabled: false,
            ..AppSettings::default()
        };

        let alerts = eval.evaluate(&[acc], &[snap], &settings);
        assert!(alerts.is_empty());
    }

    #[test]
    fn per_type_rules_fire_independently_dedupe_jitter_and_rearm_on_reset() {
        let mut eval = NotificationEvaluator::new();
        let notif = AccountNotificationConfig {
            bucket_rules: vec![
                BucketNotificationRule {
                    bucket_key: "session-5h".to_string(),
                    label: "5-hour".to_string(),
                    enabled: false, // 5h disabled!
                    threshold_used_pct: 70.0,
                },
                BucketNotificationRule {
                    bucket_key: "weekly".to_string(),
                    label: "Weekly".to_string(),
                    enabled: true,
                    threshold_used_pct: 80.0,
                },
            ],
            ..AccountNotificationConfig::default()
        };
        let acc = make_account("c1", notif);
        let settings = AppSettings::default();
        let reset1 = Utc::now() + ChronoDuration::days(3);
        let reset1_jitter = reset1 + ChronoDuration::seconds(2);
        let reset2 = reset1 + ChronoDuration::days(7);

        // 5-hour at 95% (disabled) + Weekly at 82% (enabled, >= 80%) -> only Weekly fires!
        let snap1 = make_snapshot(
            "c1",
            vec![
                pct_bucket("session-5h", "5-hour", 95.0, None),
                pct_bucket("weekly", "Weekly", 82.0, Some(reset1)),
            ],
            SnapshotStatus::Warning,
        );
        let alerts1 = eval.evaluate(
            std::slice::from_ref(&acc),
            std::slice::from_ref(&snap1),
            &settings,
        );
        assert_eq!(alerts1.len(), 1);
        assert!(alerts1[0].subtitle.contains("Weekly"));

        // Sub-2-minute API reset_at jitter must NOT re-spam!
        let snap_jitter = make_snapshot(
            "c1",
            vec![pct_bucket("weekly", "Weekly", 83.0, Some(reset1_jitter))],
            SnapshotStatus::Warning,
        );
        let alerts_jitter = eval.evaluate(
            std::slice::from_ref(&acc),
            std::slice::from_ref(&snap_jitter),
            &settings,
        );
        assert!(alerts_jitter.is_empty());

        // New reset window re-arms and fires cleanly when crossed again.
        let snap_next = make_snapshot(
            "c1",
            vec![pct_bucket("weekly", "Weekly", 81.0, Some(reset2))],
            SnapshotStatus::Warning,
        );
        let alerts3 = eval.evaluate(
            std::slice::from_ref(&acc),
            std::slice::from_ref(&snap_next),
            &settings,
        );
        assert_eq!(alerts3.len(), 1);
    }

    #[test]
    fn raising_threshold_rearms_and_stale_preserves_error_cooldown() {
        let mut eval = NotificationEvaluator::new();
        let mut settings = AppSettings {
            default_notification_threshold_pct: 75.0,
            ..AppSettings::default()
        };
        let acc = make_account("c1", AccountNotificationConfig::default());

        // Fires at 80% against 75% threshold
        let s1 = make_snapshot(
            "c1",
            vec![pct_bucket("weekly", "Weekly", 80.0, None)],
            SnapshotStatus::Warning,
        );
        assert_eq!(
            eval.evaluate(std::slice::from_ref(&acc), &[s1], &settings)
                .len(),
            1
        );

        // Raise threshold to 90% while at 82% -> re-arms without firing yet
        settings.default_notification_threshold_pct = 90.0;
        let s2 = make_snapshot(
            "c1",
            vec![pct_bucket("weekly", "Weekly", 82.0, None)],
            SnapshotStatus::Warning,
        );
        assert!(
            eval.evaluate(std::slice::from_ref(&acc), &[s2], &settings)
                .is_empty()
        );

        // Crossing 91% now fires the raised 90% alert!
        let s3 = make_snapshot(
            "c1",
            vec![pct_bucket("weekly", "Weekly", 91.0, None)],
            SnapshotStatus::Warning,
        );
        assert_eq!(
            eval.evaluate(std::slice::from_ref(&acc), &[s3], &settings)
                .len(),
            1
        );

        // Error -> Stale -> Error does NOT wipe the 6h error cooldown
        let err_snap = make_snapshot("c1", vec![], SnapshotStatus::Error);
        let stale_snap = make_snapshot(
            "c1",
            vec![pct_bucket("weekly", "Weekly", 95.0, None)],
            SnapshotStatus::Stale,
        );
        assert_eq!(
            eval.evaluate(
                std::slice::from_ref(&acc),
                std::slice::from_ref(&err_snap),
                &settings
            )
            .len(),
            1
        );
        assert!(
            eval.evaluate(std::slice::from_ref(&acc), &[stale_snap], &settings)
                .is_empty()
        );
        assert!(
            eval.evaluate(std::slice::from_ref(&acc), &[err_snap], &settings)
                .is_empty()
        );
    }

    #[test]
    fn startup_cache_seed_prevents_restart_spam_and_skips_local_projected() {
        let mut eval = NotificationEvaluator::new();
        let acc = make_account("c1", AccountNotificationConfig::default());
        let settings = AppSettings::default();
        let snap = make_snapshot(
            "c1",
            vec![
                pct_bucket("weekly", "Weekly", 90.0, None),
                UsageBucketSnapshot {
                    id: "local-projected".to_string(),
                    label: "Projected month".to_string(),
                    window: Some("monthly".to_string()),
                    used: 150.0,
                    limit: Some(100.0),
                    remaining: Some(0.0),
                    unit: "USD".to_string(),
                    reset_at: None,
                    status: SnapshotStatus::Exhausted,
                },
            ],
            SnapshotStatus::Warning,
        );

        eval.seed_from_cached(
            std::slice::from_ref(&acc),
            std::slice::from_ref(&snap),
            &settings,
        );
        // Subsequent poll at same state must emit zero duplicate alerts
        assert!(eval.evaluate(&[acc], &[snap], &settings).is_empty());
    }

    #[test]
    fn applescript_escape_neutralizes_quotes_and_newlines() {
        assert_eq!(
            escape_applescript("Hello \"world\"\nline\\2"),
            "Hello \\\"world\\\" line\\\\2"
        );
    }
}
