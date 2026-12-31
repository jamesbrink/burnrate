//! Usage threshold, reset, & error desktop notifications with hysteresis and reset-window deduplication.

use std::{
    collections::{HashMap, HashSet},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};

use crate::models::{
    AccountConfig, AppSettings, ProviderKind, SnapshotStatus, SubscriptionPlan,
    UsageBucketSnapshot, UsageSnapshot,
};

const ERROR_RENOTIFY_COOLDOWN: Duration = Duration::from_secs(6 * 3_600);
const HYSTERESIS_DROP_PCT: f64 = 5.0;
/// Ignore sub-2-minute `reset_at` clock drift returned by provider APIs across polls.
const RESET_ROLLOVER_MIN_ADVANCE_SECS: i64 = 120;
/// Margin before `prev.reset_at` that distinguishes an early reset from a scheduled rollover.
const EARLY_RESET_MARGIN_SECS: i64 = 120;
/// Minimum advance (30 min) proving a new window started even if the user quickly reused quota.
const SCHEDULED_ROLLOVER_PROVEN_ADVANCE_SECS: i64 = 1_800;
/// Ignore idle-window rollovers where prior usage was negligible.
const MIN_PRIOR_USAGE_FOR_RESET_ALERT_PCT: f64 = 5.0;
/// Minimum prior usage and drop for detecting a mid-window reset when `reset_at` did not move.
const MIN_PRIOR_USAGE_UNCHANGED_RESET_PCT: f64 = 15.0;
const MIN_DROP_UNCHANGED_RESET_PCT: f64 = 10.0;
/// Suppress stale catch-up reset alerts when the previous observation is older than 36h.
const MAX_OBSERVATION_AGE_FOR_RESET_ALERT_SECS: i64 = 36 * 3_600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotificationMessage {
    pub account_id: Option<String>,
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

#[derive(Debug, Clone)]
struct ObservedBucket {
    used_pct: f64,
    raw_used: f64,
    limit: Option<f64>,
    remaining: Option<f64>,
    reset_at: Option<DateTime<Utc>>,
    observed_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
struct ObservedAccount {
    email: Option<String>,
    plan: Option<SubscriptionPlan>,
    rate_limit_tier: Option<String>,
    banked_resets: Option<u64>,
    last_fetched_at: DateTime<Utc>,
}

type BucketObsKey = (String, String, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BucketResetKind {
    Scheduled,
    Early,
    EarlyNonBanked,
    EarlyBanked { remaining_banked: u64 },
}

#[derive(Debug, Clone)]
struct DetectedBucketReset {
    label: String,
    prev_pct: u32,
    curr_pct: u32,
    kind: BucketResetKind,
}

/// Stateful deduplicating evaluator that decides which desktop notifications to
/// emit on each snapshot refresh without spamming repeated alerts.
#[derive(Debug, Default)]
pub(crate) struct NotificationEvaluator {
    fired_buckets: HashMap<(String, String), FiredBucketAlert>,
    fired_errors: HashMap<String, FiredErrorAlert>,
    observed_buckets: HashMap<BucketObsKey, ObservedBucket>,
    observed_accounts: HashMap<String, ObservedAccount>,
}

impl NotificationEvaluator {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Seeds deduplication and baseline observation state from persisted startup
    /// snapshots so launching or restarting Burnrate does not re-fire alerts for
    /// already-crossed windows, already-known errors, or pre-existing usage.
    pub(crate) fn seed_from_cached(
        &mut self,
        accounts: &[AccountConfig],
        snapshots: &[UsageSnapshot],
        settings: &AppSettings,
    ) {
        // Run evaluation and discard initial messages, populating `fired_*` and `observed_*`.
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
        let mut out = Vec::new();

        for snapshot in snapshots {
            let Some(account) = accounts.iter().find(|a| a.id == snapshot.account_id) else {
                continue;
            };

            let account_alerts_allowed =
                settings.notifications_enabled && account.enabled && account.notifications.enabled;

            // 1. Always update reset observations on fresh live snapshots (even when
            // notifications or reset alerts are muted), and gate only emitted alerts.
            if is_fresh_live_snapshot(snapshot.status) {
                let reset_alerts_allowed = account_alerts_allowed
                    && settings.notify_on_resets
                    && account.notifications.notify_on_reset;
                let reset_msgs = self.evaluate_resets_for_snapshot(
                    account,
                    snapshot,
                    settings,
                    wall_now,
                    reset_alerts_allowed,
                );
                out.extend(reset_msgs);
            }

            if !account_alerts_allowed {
                continue;
            }

            // 2. Evaluate per-bucket usage thresholds (skip stale cached fallback snapshots)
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
                        let (subtitle, body) = if bucket.id.eq_ignore_ascii_case("aws-projected")
                            && let Some(limit) = bucket.limit.filter(|l| *l > 0.0)
                        {
                            let raw_pct = ((bucket.used / limit) * 100.0).max(0.0).round() as u32;
                            let subtitle = format!("Projected spend at {raw_pct}% of budget");
                            let body = if bucket.unit.eq_ignore_ascii_case("USD") {
                                format!(
                                    "{} is ${:.2} vs ${:.2} monthly budget ({raw_pct}% — threshold {thr_round}%).",
                                    bucket.label, bucket.used, limit
                                )
                            } else {
                                format!(
                                    "{} is {:.2} {} vs {:.2} {} monthly budget ({raw_pct}% — threshold {thr_round}%).",
                                    bucket.label, bucket.used, bucket.unit, limit, bucket.unit
                                )
                            };
                            (subtitle, body)
                        } else {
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
                            (format!("{} quota at {pct_round}%", bucket.label), body)
                        };
                        out.push(NotificationMessage {
                            account_id: Some(account.id.clone()),
                            title: format!("Burnrate — {}", account.label),
                            subtitle,
                            body,
                            is_critical: used_pct >= 95.0,
                        });
                    }
                }
            }

            // 3. Evaluate session-expired / error notifications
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
                                account_id: Some(account.id.clone()),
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

    fn evaluate_resets_for_snapshot(
        &mut self,
        account: &AccountConfig,
        snapshot: &UsageSnapshot,
        settings: &AppSettings,
        wall_now: DateTime<Utc>,
        emit_alerts: bool,
    ) -> Vec<NotificationMessage> {
        let prev_account = self.observed_accounts.get(&account.id).cloned();

        // Reject out-of-order older snapshots (e.g. a slow global refresh landing
        // after a faster single-account refresh) without mutating observations.
        if let Some(ref prev) = prev_account
            && snapshot.fetched_at < prev.last_fetched_at
        {
            return Vec::new();
        }

        let curr_email = snapshot
            .email
            .as_deref()
            .or(account.email.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let curr_plan = snapshot.subscription.as_ref().map(|s| s.plan);
        let curr_tier = snapshot
            .subscription
            .as_ref()
            .and_then(|s| s.rate_limit_tier.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        let curr_banked = snapshot.subscription.as_ref().and_then(|s| s.banked_resets);

        // Switching login or changing plan/tier on an auto-detected account must
        // rebaseline silently rather than emitting a false "usage has been reset".
        let identity_changed = prev_account.as_ref().is_some_and(|prev| {
            let email_changed = match (&prev.email, &curr_email) {
                (Some(a), Some(b)) => a != b,
                _ => false,
            };
            let plan_changed = match (prev.plan, curr_plan) {
                (Some(a), Some(b)) => a != b,
                _ => false,
            };
            let tier_changed = match (&prev.rate_limit_tier, &curr_tier) {
                (Some(a), Some(b)) => a != b,
                _ => false,
            };
            email_changed || plan_changed || tier_changed
        });

        let prev_banked = prev_account.as_ref().and_then(|p| p.banked_resets);
        let next_account = ObservedAccount {
            email: curr_email.or_else(|| prev_account.as_ref().and_then(|p| p.email.clone())),
            plan: curr_plan.or_else(|| prev_account.as_ref().and_then(|p| p.plan)),
            rate_limit_tier: curr_tier.or_else(|| {
                prev_account
                    .as_ref()
                    .and_then(|p| p.rate_limit_tier.clone())
            }),
            // Retain the last known banked reset count across polls that omit it
            // (e.g. `3 -> None -> 2`) unless identity changed.
            banked_resets: if identity_changed {
                curr_banked
            } else {
                curr_banked.or(prev_banked)
            },
            last_fetched_at: snapshot.fetched_at,
        };
        self.observed_accounts
            .insert(account.id.clone(), next_account);

        if identity_changed {
            self.observed_buckets
                .retain(|(acc_id, _, _), _| acc_id != &account.id);
        }

        // Compare against a frozen view of previous observations for this account,
        // and ignore duplicate bucket keys within a single snapshot.
        let prev_buckets: HashMap<BucketObsKey, ObservedBucket> = if identity_changed {
            HashMap::new()
        } else {
            self.observed_buckets
                .iter()
                .filter(|((acc_id, _, _), _)| acc_id == &account.id)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };

        let banked_dropped =
            !identity_changed && matches!((prev_banked, curr_banked), (Some(p), Some(c)) if c < p);
        let banked_increased =
            !identity_changed && matches!((prev_banked, curr_banked), (Some(p), Some(c)) if c > p);

        let mut seen_keys: HashSet<BucketObsKey> = HashSet::new();
        let mut detected_resets: Vec<DetectedBucketReset> = Vec::new();

        for bucket in &snapshot.usage_buckets {
            if !is_resettable_quota_bucket(bucket) {
                continue;
            }
            let Some(used_pct) = bucket_used_pct(bucket) else {
                continue;
            };
            let key: BucketObsKey = (
                account.id.clone(),
                bucket.id.to_ascii_lowercase(),
                bucket.window.as_deref().unwrap_or("").to_ascii_lowercase(),
            );
            if !seen_keys.insert(key.clone()) {
                continue;
            }

            let curr_obs = ObservedBucket {
                used_pct,
                raw_used: bucket.used,
                limit: bucket.limit,
                remaining: bucket.remaining,
                reset_at: bucket.reset_at,
                observed_at: snapshot.fetched_at,
            };

            if let Some(prev) = prev_buckets.get(&key) {
                let stale_observation = (snapshot.fetched_at - prev.observed_at).num_seconds()
                    > MAX_OBSERVATION_AGE_FOR_RESET_ALERT_SECS;
                if emit_alerts && !stale_observation {
                    let (rule_enabled, _) = account.notifications.effective_rule_for_bucket(
                        bucket,
                        settings.default_notification_threshold_pct,
                    );
                    if rule_enabled
                        && let Some(kind) = classify_bucket_reset(
                            account.provider,
                            prev,
                            bucket,
                            used_pct,
                            wall_now,
                            banked_dropped,
                            curr_banked,
                        )
                    {
                        detected_resets.push(DetectedBucketReset {
                            label: bucket.label.clone(),
                            prev_pct: prev.used_pct.round() as u32,
                            curr_pct: used_pct.round() as u32,
                            kind,
                        });
                    }
                }
            }

            self.observed_buckets.insert(key, curr_obs);
        }

        if !emit_alerts {
            return Vec::new();
        }

        let mut messages = format_reset_notifications(account, &detected_resets);

        let account_stale = prev_account.as_ref().is_some_and(|p| {
            (snapshot.fetched_at - p.last_fetched_at).num_seconds()
                > MAX_OBSERVATION_AGE_FOR_RESET_ALERT_SECS
        });
        if !account_stale {
            let had_early_banked = detected_resets
                .iter()
                .any(|r| matches!(r.kind, BucketResetKind::EarlyBanked { .. }));
            if banked_dropped
                && !had_early_banked
                && let (Some(prev_b), Some(curr_b)) = (prev_banked, curr_banked)
            {
                messages.push(NotificationMessage {
                    account_id: Some(account.id.clone()),
                    title: format!("Burnrate — {}", account.label),
                    subtitle: format!("Banked resets: {curr_b} remaining"),
                    body: format!(
                        "Banked reset inventory changed from {prev_b} to {curr_b} remaining."
                    ),
                    is_critical: false,
                });
            }
            if banked_increased && let (Some(prev_b), Some(curr_b)) = (prev_banked, curr_banked) {
                let delta = curr_b.saturating_sub(prev_b);
                messages.push(NotificationMessage {
                    account_id: Some(account.id.clone()),
                    title: format!("Burnrate — {}", account.label),
                    subtitle: if delta == 1 {
                        "Banked reset added".to_string()
                    } else {
                        format!("+{delta} banked resets added")
                    },
                    body: format!(
                        "You now have {curr_b} banked reset{} available.",
                        if curr_b == 1 { "" } else { "s" }
                    ),
                    is_critical: false,
                });
            }
        }

        messages
    }
}

fn is_fresh_live_snapshot(status: SnapshotStatus) -> bool {
    matches!(
        status,
        SnapshotStatus::Healthy | SnapshotStatus::Warning | SnapshotStatus::Exhausted
    )
}

fn is_resettable_quota_bucket(bucket: &UsageBucketSnapshot) -> bool {
    if bucket.id.eq_ignore_ascii_case("local-projected")
        || bucket.id.eq_ignore_ascii_case("aws-projected")
        || bucket.id.eq_ignore_ascii_case("aws-mtd")
        || bucket.id.eq_ignore_ascii_case("local-mtd")
        || bucket.id.eq_ignore_ascii_case("local-today")
        || bucket.id.eq_ignore_ascii_case("extra-usage")
        || bucket.id.eq_ignore_ascii_case("codex-credits")
    {
        return false;
    }
    if bucket_used_pct(bucket).is_none() {
        return false;
    }
    bucket.unit == "%" || bucket.reset_at.is_some()
}

fn classify_bucket_reset(
    provider: ProviderKind,
    prev: &ObservedBucket,
    curr: &UsageBucketSnapshot,
    curr_used_pct: f64,
    wall_now: DateTime<Utc>,
    banked_dropped: bool,
    curr_banked: Option<u64>,
) -> Option<BucketResetKind> {
    let window_rolled = match (prev.reset_at, curr.reset_at) {
        (Some(prev_r), Some(curr_r)) => {
            (curr_r - prev_r).num_seconds() > RESET_ROLLOVER_MIN_ADVANCE_SECS
        }
        (Some(prev_r), None) => {
            prev_r <= wall_now + chrono::Duration::seconds(EARLY_RESET_MARGIN_SECS)
        }
        _ => false,
    };

    // For non-% bounded buckets (e.g. Copilot custom limit, Nous subscription),
    // ignore limit/budget edits that lower used_pct without resetting usage.
    if curr.unit != "%" && !window_rolled {
        if curr.limit != prev.limit {
            return None;
        }
        let raw_improved = curr.used < prev.raw_used
            || match (prev.remaining, curr.remaining) {
                (Some(pr), Some(cr)) => cr > pr,
                _ => false,
            };
        if !raw_improved {
            return None;
        }
    }

    let drop_pct = prev.used_pct - curr_used_pct;
    let prev_window_still_active = prev
        .reset_at
        .is_some_and(|r| r > wall_now + chrono::Duration::seconds(EARLY_RESET_MARGIN_SECS));

    // 1. Scheduled reset: prior window reached/passed `reset_at` and rolled over.
    if window_rolled
        && !prev_window_still_active
        && prev.used_pct >= MIN_PRIOR_USAGE_FOR_RESET_ALERT_PCT
    {
        let proven_new_window = match (prev.reset_at, curr.reset_at) {
            (Some(prev_r), Some(curr_r)) => {
                prev_r <= wall_now + chrono::Duration::seconds(EARLY_RESET_MARGIN_SECS)
                    && (curr_r - prev_r).num_seconds() >= SCHEDULED_ROLLOVER_PROVEN_ADVANCE_SECS
            }
            _ => false,
        };
        if drop_pct >= HYSTERESIS_DROP_PCT || curr_used_pct <= 1.0 || proven_new_window {
            return Some(BucketResetKind::Scheduled);
        }
    }

    // 2. Early reset (happened BEFORE scheduled `reset_at`, or mid-window drop).
    let reset_cleared_or_pulled_early = match (prev.reset_at, curr.reset_at) {
        (Some(prev_r), None) => {
            prev_r > wall_now + chrono::Duration::seconds(EARLY_RESET_MARGIN_SECS)
        }
        (Some(prev_r), Some(curr_r)) => {
            (prev_r - curr_r).num_seconds() > RESET_ROLLOVER_MIN_ADVANCE_SECS
        }
        _ => false,
    };

    let early_triggered = if prev_window_still_active {
        ((window_rolled || banked_dropped)
            && prev.used_pct >= MIN_PRIOR_USAGE_FOR_RESET_ALERT_PCT
            && drop_pct >= HYSTERESIS_DROP_PCT)
            || (reset_cleared_or_pulled_early
                && prev.used_pct >= MIN_PRIOR_USAGE_FOR_RESET_ALERT_PCT
                && (drop_pct >= HYSTERESIS_DROP_PCT || curr_used_pct <= 1.0))
            || (prev.used_pct >= MIN_PRIOR_USAGE_UNCHANGED_RESET_PCT
                && drop_pct >= MIN_DROP_UNCHANGED_RESET_PCT)
    } else if !window_rolled && prev.reset_at.is_none() {
        (banked_dropped
            && prev.used_pct >= MIN_PRIOR_USAGE_FOR_RESET_ALERT_PCT
            && drop_pct >= HYSTERESIS_DROP_PCT)
            || (prev.used_pct >= MIN_PRIOR_USAGE_UNCHANGED_RESET_PCT
                && drop_pct >= MIN_DROP_UNCHANGED_RESET_PCT)
    } else {
        false
    };

    if !early_triggered {
        return None;
    }

    if banked_dropped && let Some(remaining_banked) = curr_banked {
        Some(BucketResetKind::EarlyBanked { remaining_banked })
    } else if provider == ProviderKind::Codex && curr_banked.is_some() {
        Some(BucketResetKind::EarlyNonBanked)
    } else {
        Some(BucketResetKind::Early)
    }
}

fn format_reset_notifications(
    account: &AccountConfig,
    resets: &[DetectedBucketReset],
) -> Vec<NotificationMessage> {
    if resets.is_empty() {
        return Vec::new();
    }
    let mut groups: Vec<(BucketResetKind, Vec<&DetectedBucketReset>)> = Vec::new();
    for reset in resets {
        if let Some((_, list)) = groups.iter_mut().find(|(k, _)| *k == reset.kind) {
            list.push(reset);
        } else {
            groups.push((reset.kind, vec![reset]));
        }
    }

    groups
        .into_iter()
        .map(|(kind, items)| {
            let (subtitle, body) = if items.len() == 1 {
                let r = items[0];
                let subtitle = match kind {
                    BucketResetKind::Scheduled => format!("{} usage reset", r.label),
                    BucketResetKind::Early => format!("{} reset early", r.label),
                    BucketResetKind::EarlyNonBanked => {
                        format!("{} reset early (non-banked)", r.label)
                    }
                    BucketResetKind::EarlyBanked { .. } => {
                        format!("{} reset early (banked)", r.label)
                    }
                };
                let body = match kind {
                    BucketResetKind::Scheduled => format!(
                        "Hey, your {} usage has been reset (was {}%, now {}%).",
                        r.label, r.prev_pct, r.curr_pct
                    ),
                    BucketResetKind::Early => format!(
                        "Hey, your {} usage has been reset early (was {}%, now {}%).",
                        r.label, r.prev_pct, r.curr_pct
                    ),
                    BucketResetKind::EarlyNonBanked => format!(
                        "Hey, your {} usage has been reset early (non-banked — was {}%, now {}%).",
                        r.label, r.prev_pct, r.curr_pct
                    ),
                    BucketResetKind::EarlyBanked { remaining_banked } => format!(
                        "Hey, your {} usage has been reset early (banked — was {}%, now {}%; {remaining_banked} banked reset{} remaining).",
                        r.label,
                        r.prev_pct,
                        r.curr_pct,
                        if remaining_banked == 1 { "" } else { "s" }
                    ),
                };
                (subtitle, body)
            } else {
                let joined = items
                    .iter()
                    .map(|r| format!("{} ({}% → {}%)", r.label, r.prev_pct, r.curr_pct))
                    .collect::<Vec<_>>()
                    .join(" and ");
                let subtitle = match kind {
                    BucketResetKind::Scheduled => "Usage reset".to_string(),
                    BucketResetKind::Early => "Usage reset early".to_string(),
                    BucketResetKind::EarlyNonBanked => "Usage reset early (non-banked)".to_string(),
                    BucketResetKind::EarlyBanked { .. } => "Usage reset early (banked)".to_string(),
                };
                let body = match kind {
                    BucketResetKind::Scheduled => {
                        format!("Hey, your {joined} usage has been reset.")
                    }
                    BucketResetKind::Early => {
                        format!("Hey, your {joined} usage has been reset early.")
                    }
                    BucketResetKind::EarlyNonBanked => {
                        format!("Hey, your {joined} usage has been reset early (non-banked).")
                    }
                    BucketResetKind::EarlyBanked { remaining_banked } => format!(
                        "Hey, your {joined} usage has been reset early (banked — {remaining_banked} banked reset{} remaining).",
                        if remaining_banked == 1 { "" } else { "s" }
                    ),
                };
                (subtitle, body)
            };
            NotificationMessage {
                account_id: Some(account.id.clone()),
                title: format!("Burnrate — {}", account.label),
                subtitle,
                body,
                is_critical: false,
            }
        })
        .collect()
}

/// Computes `0..=100` percentage used for any bounded quota/budget bucket
/// (including remaining-balance USD/credit buckets such as Nous Portal).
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
    let is_remaining_balance = bucket.unit == "credits"
        || (!bucket.id.eq_ignore_ascii_case("aws-projected")
            && !bucket.id.eq_ignore_ascii_case("aws-mtd")
            && bucket.used <= 0.0
            && bucket.remaining.is_some());
    let used = if is_remaining_balance {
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
        account_id: None,
        title: "Burnrate".to_string(),
        subtitle: "Notifications enabled".to_string(),
        body: "You'll be alerted when an account reaches its configured usage threshold."
            .to_string(),
        is_critical: false,
    })
}

/// Encodes an optional target `account_id` into a unique `UNNotificationRequest`
/// identifier so clicking a notification opens the exact account detail page.
#[cfg(any(target_os = "macos", test))]
fn build_notification_identifier(account_id: Option<&str>) -> String {
    let nonce = uuid::Uuid::new_v4();
    match account_id {
        Some(id) if !id.is_empty() => format!("burnrate:account:{id}:{nonce}"),
        _ => format!("burnrate:general:{nonce}"),
    }
}

/// Parses the target `account_id` back out of a `UNNotificationRequest` identifier.
#[cfg(any(target_os = "macos", test))]
fn parse_notification_identifier(identifier: &str) -> Option<String> {
    let rest = identifier.strip_prefix("burnrate:account:")?;
    let (account_id, _nonce) = rest.rsplit_once(':')?;
    if account_id.is_empty() {
        None
    } else {
        Some(account_id.to_string())
    }
}

/// Registers a callback invoked whenever the user clicks a Burnrate desktop
/// notification (on macOS via `UNUserNotificationCenterDelegate`). Safe to call
/// unconditionally at GUI startup; no-op when unbundled or on non-macOS platforms.
pub(crate) fn install_notification_click_handler(
    on_click: impl Fn(Option<String>) + Send + Sync + 'static,
) {
    #[cfg(target_os = "macos")]
    {
        if is_macos_app_bundle() {
            macos_un::install_click_handler(on_click);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = on_click;
    }
}

#[cfg(target_os = "macos")]
#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

#[cfg(target_os = "macos")]
fn is_macos_app_bundle() -> bool {
    let exe_in_bundle = std::env::current_exe()
        .ok()
        .is_some_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
    if !exe_in_bundle {
        return false;
    }
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    unsafe {
        let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
        if bundle.is_null() {
            return false;
        }
        let bid: *mut AnyObject = msg_send![bundle, bundleIdentifier];
        !bid.is_null()
    }
}

#[cfg(target_os = "macos")]
mod macos_un {
    use std::sync::{Arc, OnceLock, mpsc};
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyObject, Bool, NSObject};
    use objc2::{ClassType, class, define_class, msg_send};
    use objc2_foundation::NSString;

    use super::{
        NotificationMessage, build_notification_identifier, parse_notification_identifier,
    };

    type ClickCallback = Arc<dyn Fn(Option<String>) + Send + Sync>;
    static CLICK_HANDLER: OnceLock<ClickCallback> = OnceLock::new();

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "BurnrateNotificationDelegate"]
        struct BurnrateNotificationDelegate;

        impl BurnrateNotificationDelegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: *mut AnyObject,
                _notification: *mut AnyObject,
                completion_handler: &block2::Block<dyn Fn(usize)>,
            ) {
                // UNNotificationPresentationOptionBanner (1<<4) | List (1<<3) | Sound (1<<1)
                const PRESENT_BANNER_LIST_SOUND: usize = (1 << 4) | (1 << 3) | (1 << 1);
                completion_handler.call((PRESENT_BANNER_LIST_SOUND,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive_response(
                &self,
                _center: *mut AnyObject,
                response: *mut AnyObject,
                completion_handler: &block2::Block<dyn Fn()>,
            ) {
                let dismissed = unsafe { is_dismiss_action(response) };
                if !dismissed && let Some(cb) = CLICK_HANDLER.get() {
                    let account_id = unsafe { extract_account_id(response) };
                    cb(account_id);
                }
                completion_handler.call(());
            }
        }
    );

    unsafe fn is_dismiss_action(response: *mut AnyObject) -> bool {
        if response.is_null() {
            return false;
        }
        let action_id: *mut NSString = unsafe { msg_send![response, actionIdentifier] };
        if action_id.is_null() {
            return false;
        }
        unsafe { (&*action_id).to_string() == "com.apple.UNNotificationDismissActionIdentifier" }
    }

    unsafe fn extract_account_id(response: *mut AnyObject) -> Option<String> {
        if response.is_null() {
            return None;
        }
        let notification: *mut AnyObject = unsafe { msg_send![response, notification] };
        if notification.is_null() {
            return None;
        }
        let request: *mut AnyObject = unsafe { msg_send![notification, request] };
        if request.is_null() {
            return None;
        }
        let ident: *mut NSString = unsafe { msg_send![request, identifier] };
        if ident.is_null() {
            return None;
        }
        parse_notification_identifier(&unsafe { (&*ident).to_string() })
    }

    pub(super) fn install_click_handler(on_click: impl Fn(Option<String>) + Send + Sync + 'static) {
        let _ = CLICK_HANDLER.set(Arc::new(on_click));
        autoreleasepool(|_| {
            let center: *mut AnyObject =
                unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] };
            if !center.is_null() {
                install_delegate(center);
            }
        });
    }

    fn install_delegate(center: *mut AnyObject) {
        static DELEGATE_PTR: OnceLock<usize> = OnceLock::new();
        let ptr = *DELEGATE_PTR.get_or_init(|| unsafe {
            // `new` returns a +1 retained object; leak intentionally because
            // UNUserNotificationCenter holds a weak reference to its delegate.
            let obj: *mut BurnrateNotificationDelegate =
                msg_send![BurnrateNotificationDelegate::class(), new];
            obj as usize
        });
        unsafe {
            let delegate = ptr as *mut AnyObject;
            let _: () = msg_send![center, setDelegate: delegate];
        }
    }

    unsafe fn nserror_description(err: *mut AnyObject) -> String {
        if err.is_null() {
            return "Unknown macOS notification error.".to_string();
        }
        let desc: *mut NSString = unsafe { msg_send![err, localizedDescription] };
        if desc.is_null() {
            "macOS notification delivery failed.".to_string()
        } else {
            unsafe { (&*desc).to_string() }
        }
    }

    pub(super) fn send(msg: &NotificationMessage) -> Result<(), String> {
        autoreleasepool(|_| {
            let center: *mut AnyObject =
                unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] };
            if center.is_null() {
                return Err("UNUserNotificationCenter unavailable.".to_string());
            }
            install_delegate(center);

            // 1. Ensure authorization (Alert | Sound). Returns immediately once granted.
            let (auth_tx, auth_rx) = mpsc::channel::<Result<bool, String>>();
            let auth_block = RcBlock::new(move |granted: Bool, err: *mut AnyObject| {
                let res = if !err.is_null() {
                    Err(unsafe { nserror_description(err) })
                } else {
                    Ok(granted.as_bool())
                };
                let _ = auth_tx.send(res);
            });
            // UNAuthorizationOptionAlert (1<<2) | UNAuthorizationOptionSound (1<<1)
            const AUTH_OPTIONS: usize = (1 << 2) | (1 << 1);
            unsafe {
                let _: () = msg_send![
                    center,
                    requestAuthorizationWithOptions: AUTH_OPTIONS,
                    completionHandler: &*auth_block
                ];
            }
            match auth_rx.recv_timeout(Duration::from_secs(30)) {
                Ok(Ok(true)) => {}
                Ok(Ok(false)) => {
                    return Err(
                        "Notifications are disabled for Burnrate. Enable them in System Settings → Notifications → Burnrate."
                            .to_string(),
                    );
                }
                Ok(Err(e)) => return Err(format!("Notification permission failed: {e}")),
                Err(_) => {
                    return Err("Timed out waiting for macOS notification permission.".to_string());
                }
            }

            // 2. Build UNMutableNotificationContent with Burnrate's bundle icon (automatic via .app).
            let content_ptr: *mut AnyObject =
                unsafe { msg_send![class!(UNMutableNotificationContent), new] };
            let Some(content) = (unsafe { Retained::from_raw(content_ptr) }) else {
                return Err("Failed to allocate macOS notification content.".to_string());
            };
            let ns_title = NSString::from_str(&msg.title);
            let ns_subtitle = NSString::from_str(&msg.subtitle);
            let ns_body = NSString::from_str(&msg.body);
            unsafe {
                let _: () = msg_send![&*content, setTitle: &*ns_title];
                if !msg.subtitle.is_empty() {
                    let _: () = msg_send![&*content, setSubtitle: &*ns_subtitle];
                }
                let _: () = msg_send![&*content, setBody: &*ns_body];
                let sound: *mut AnyObject = msg_send![class!(UNNotificationSound), defaultSound];
                if !sound.is_null() {
                    let _: () = msg_send![&*content, setSound: sound];
                }
            }

            // 3. Build immediate UNNotificationRequest (encoding target account_id) and deliver.
            let ns_id =
                NSString::from_str(&build_notification_identifier(msg.account_id.as_deref()));
            let nil_trigger: *mut AnyObject = std::ptr::null_mut();
            let request: *mut AnyObject = unsafe {
                msg_send![
                    class!(UNNotificationRequest),
                    requestWithIdentifier: &*ns_id,
                    content: &*content,
                    trigger: nil_trigger
                ]
            };
            if request.is_null() {
                return Err("Failed to construct macOS notification request.".to_string());
            }

            let (post_tx, post_rx) = mpsc::channel::<Result<(), String>>();
            let post_block = RcBlock::new(move |err: *mut AnyObject| {
                let res = if !err.is_null() {
                    Err(unsafe { nserror_description(err) })
                } else {
                    Ok(())
                };
                let _ = post_tx.send(res);
            });
            unsafe {
                let _: () = msg_send![
                    center,
                    addNotificationRequest: request,
                    withCompletionHandler: &*post_block
                ];
            }
            match post_rx.recv_timeout(Duration::from_secs(5)) {
                Ok(res) => res,
                Err(_) => Ok(()),
            }
        })
    }
}

#[cfg(target_os = "macos")]
fn send_native_notification(msg: &NotificationMessage) -> Result<(), String> {
    if is_macos_app_bundle() {
        return macos_un::send(msg);
    }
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
fn ensure_linux_notification_icon() -> Option<std::path::PathBuf> {
    const ICON_PNG: &[u8] = include_bytes!("../icons/128x128@2x.png");
    let base = dirs::cache_dir().or_else(dirs::config_dir)?;
    let dir = base.join("burnrate");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("notification-icon.png");
    let needs_write = std::fs::metadata(&path)
        .map(|m| m.len() != ICON_PNG.len() as u64)
        .unwrap_or(true);
    if needs_write {
        std::fs::write(&path, ICON_PNG).ok()?;
    }
    Some(path)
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
    let mut cmd = Command::new("notify-send");
    cmd.args(["--app-name=Burnrate", "--urgency", urgency]);
    if let Some(icon_path) = ensure_linux_notification_icon() {
        cmd.arg("--icon").arg(icon_path);
    }
    let output = cmd
        .args(["--", &title, &msg.body])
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

    #[test]
    fn notification_identifier_round_trips_account_id() {
        let with_id = build_notification_identifier(Some("claude-code:secondary-1"));
        assert_eq!(
            parse_notification_identifier(&with_id).as_deref(),
            Some("claude-code:secondary-1")
        );
        let general = build_notification_identifier(None);
        assert_eq!(parse_notification_identifier(&general), None);
    }

    #[test]
    fn nous_remaining_usd_triggers_alert_and_expired_reset_at_does_not_spam() {
        let mut eval = NotificationEvaluator::new();
        let acc = make_account("nous-1", AccountNotificationConfig::default());
        let settings = AppSettings::default(); // default threshold = 80% used
        let past_reset = Utc::now() - ChronoDuration::minutes(5);
        let snap = make_snapshot(
            "nous-1",
            vec![UsageBucketSnapshot {
                id: "subscription-credits".to_string(),
                label: "Subscription".to_string(),
                window: None,
                used: 0.0,
                limit: Some(100.0),
                remaining: Some(10.0), // 90% consumed!
                unit: "USD".to_string(),
                reset_at: Some(past_reset),
                status: SnapshotStatus::Warning,
            }],
            SnapshotStatus::Warning,
        );

        let first = eval.evaluate(
            std::slice::from_ref(&acc),
            std::slice::from_ref(&snap),
            &settings,
        );
        assert_eq!(
            first.len(),
            1,
            "Nous 90%-consumed USD bucket must fire alert"
        );

        // Polling again with the exact same expired `reset_at` must NOT re-fire!
        let second = eval.evaluate(&[acc], &[snap], &settings);
        assert!(
            second.is_empty(),
            "Identical expired reset_at must not spam duplicate alerts"
        );
    }

    #[test]
    fn aws_projected_defaults_to_100_percent_and_alerts_when_projected_over_budget() {
        let mut eval = NotificationEvaluator::new();
        let mut acc = make_account("aws-1", AccountNotificationConfig::default());
        acc.provider = ProviderKind::Aws;
        acc.label = "Quantierra AWS".to_string();
        let settings = AppSettings::default(); // global default = 80%
        let month_end = Utc::now() + ChronoDuration::days(18);
        let next_month_end = month_end + ChronoDuration::days(31);

        let proj_bucket = |used: f64, reset_at: DateTime<Utc>| UsageBucketSnapshot {
            id: "aws-projected".to_string(),
            label: "Projected month".to_string(),
            window: Some("month-end forecast".to_string()),
            used,
            limit: Some(3000.0),
            remaining: Some((3000.0 - used).max(0.0)),
            unit: "USD".to_string(),
            reset_at: Some(reset_at),
            status: if used >= 3000.0 {
                SnapshotStatus::Warning
            } else {
                SnapshotStatus::Healthy
            },
        };

        // 87% ($2,618 / $3,000) must NOT fire even though global default is 80%.
        let under = make_snapshot(
            "aws-1",
            vec![proj_bucket(2618.0, month_end)],
            SnapshotStatus::Healthy,
        );
        assert!(
            eval.evaluate(std::slice::from_ref(&acc), &[under], &settings)
                .is_empty(),
            "aws-projected under 100% must stay silent by default"
        );

        // 104% ($3,120 / $3,000) MUST fire with unclamped percentage and dollar figures.
        let over = make_snapshot(
            "aws-1",
            vec![proj_bucket(3120.0, month_end)],
            SnapshotStatus::Warning,
        );
        let alerts = eval.evaluate(
            std::slice::from_ref(&acc),
            std::slice::from_ref(&over),
            &settings,
        );
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].subtitle, "Projected spend at 104% of budget");
        assert!(alerts[0].body.contains("$3120.00"));
        assert!(alerts[0].body.contains("$3000.00"));
        assert!(alerts[0].body.contains("104%"));

        // Duplicate poll in the same billing month is deduplicated.
        assert!(
            eval.evaluate(std::slice::from_ref(&acc), &[over], &settings)
                .is_empty()
        );

        // Rolling into the next billing month re-arms the alert.
        let next_month_over = make_snapshot(
            "aws-1",
            vec![proj_bucket(3050.0, next_month_end)],
            SnapshotStatus::Warning,
        );
        assert_eq!(
            eval.evaluate(std::slice::from_ref(&acc), &[next_month_over], &settings)
                .len(),
            1
        );

        // Explicit per-bucket override (90%) is respected.
        let mut custom_eval = NotificationEvaluator::new();
        acc.notifications.bucket_rules.push(BucketNotificationRule {
            bucket_key: "aws-projected".to_string(),
            label: "Projected month".to_string(),
            enabled: true,
            threshold_used_pct: 90.0,
        });
        let at_92 = make_snapshot(
            "aws-1",
            vec![proj_bucket(2760.0, month_end)],
            SnapshotStatus::Healthy,
        );
        assert_eq!(custom_eval.evaluate(&[acc], &[at_92], &settings).len(), 1);
    }

    fn codex_account() -> AccountConfig {
        let mut acc = make_account("codex-1", AccountNotificationConfig::default());
        acc.provider = ProviderKind::Codex;
        acc.label = "Codex".to_string();
        acc
    }

    fn codex_snapshot(
        buckets: Vec<UsageBucketSnapshot>,
        banked_resets: Option<u64>,
        email: Option<&str>,
        plan: SubscriptionPlan,
        fetched_at: DateTime<Utc>,
    ) -> UsageSnapshot {
        UsageSnapshot {
            account_id: "codex-1".to_string(),
            provider: ProviderKind::Codex,
            label: "Codex".to_string(),
            status: SnapshotStatus::Healthy,
            email: email.map(str::to_string),
            subscription: Some(crate::models::SubscriptionSnapshot {
                banked_resets,
                plan,
                plan_label: format!("{plan:?}"),
                rate_limit_tier: None,
                extra_usage_enabled: None,
                source: "codex-app-server".to_string(),
            }),
            usage_buckets: buckets,
            quota: None,
            message: None,
            fetched_at,
        }
    }

    #[test]
    fn notifies_on_scheduled_and_early_resets_including_codex_banked_and_non_banked() {
        let mut eval = NotificationEvaluator::new();
        let acc = codex_account();
        let settings = AppSettings::default();
        assert!(settings.notify_on_resets);

        let t0 = Utc::now();
        let future_reset = t0 + ChronoDuration::hours(4);

        // Initial poll records baseline without firing a reset alert.
        let s0 = codex_snapshot(
            vec![pct_bucket(
                "codex-primary",
                "5-hour",
                70.0,
                Some(future_reset),
            )],
            Some(2),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t0,
        );
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                &[s0],
                &settings,
                Instant::now(),
                t0
            )
            .is_empty()
        );

        // 1. Early non-banked reset BEFORE scheduled reset_at (banked count stays 2).
        let t1 = t0 + ChronoDuration::minutes(10);
        let s1 = codex_snapshot(
            vec![pct_bucket(
                "codex-primary",
                "5-hour",
                0.0,
                Some(future_reset + ChronoDuration::hours(5)),
            )],
            Some(2),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t1,
        );
        let a1 = eval.evaluate_at(
            std::slice::from_ref(&acc),
            &[s1],
            &settings,
            Instant::now(),
            t1,
        );
        assert_eq!(a1.len(), 1);
        assert!(a1[0].subtitle.contains("early (non-banked)"));
        assert!(
            a1[0]
                .body
                .contains("Hey, your 5-hour usage has been reset early")
        );

        // 2. Burn back up to 100% then early BANKED reset (even if user immediately burns to 25% with same reset_at!).
        let t2 = t1 + ChronoDuration::minutes(30);
        let reset2 = t2 + ChronoDuration::hours(4);
        let s2 = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 100.0, Some(reset2))],
            Some(2),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t2,
        );
        let _ = eval.evaluate_at(
            std::slice::from_ref(&acc),
            &[s2],
            &settings,
            Instant::now(),
            t2,
        );

        let t3 = t2 + ChronoDuration::minutes(5);
        let s3 = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 25.0, Some(reset2))],
            Some(1),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t3,
        );
        let a3 = eval.evaluate_at(
            std::slice::from_ref(&acc),
            &[s3],
            &settings,
            Instant::now(),
            t3,
        );
        assert_eq!(a3.len(), 1);
        assert!(a3[0].subtitle.contains("early (banked)"));
        assert!(a3[0].body.contains("1 banked reset remaining"));

        // 3. Scheduled reset after reset2 passes, even with quick reuse (25% -> reset -> 30%).
        let t4 = reset2 + ChronoDuration::minutes(10);
        let s4 = codex_snapshot(
            vec![pct_bucket(
                "codex-primary",
                "5-hour",
                30.0,
                Some(reset2 + ChronoDuration::hours(5)),
            )],
            Some(1),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t4,
        );
        let a4 = eval.evaluate_at(
            std::slice::from_ref(&acc),
            &[s4],
            &settings,
            Instant::now(),
            t4,
        );
        assert_eq!(a4.len(), 1);
        assert_eq!(a4[0].subtitle, "5-hour usage reset");
        assert!(a4[0].body.contains("Hey, your 5-hour usage has been reset"));
    }

    #[test]
    fn antigravity_omitted_reset_time_and_claude_mid_window_resets_notify() {
        let mut eval = NotificationEvaluator::new();
        let mut agy = make_account("agy-1", AccountNotificationConfig::default());
        agy.provider = ProviderKind::Antigravity;
        agy.label = "Antigravity".to_string();
        let settings = AppSettings::default();
        let t0 = Utc::now();
        let future = t0 + ChronoDuration::days(3);

        // Antigravity at 60% used with reset_at in 3 days.
        let s0 = UsageSnapshot {
            account_id: "agy-1".into(),
            provider: ProviderKind::Antigravity,
            label: "Antigravity".into(),
            status: SnapshotStatus::Healthy,
            email: Some("dev@example.com".into()),
            subscription: None,
            usage_buckets: vec![pct_bucket(
                "gemini-weekly",
                "Gemini · Weekly",
                60.0,
                Some(future),
            )],
            quota: None,
            message: None,
            fetched_at: t0,
        };
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&agy),
                &[s0],
                &settings,
                Instant::now(),
                t0
            )
            .is_empty()
        );

        // Early reset: Antigravity drops to 0% used AND omits reset_time (`None`) before `future`.
        let t1 = t0 + ChronoDuration::hours(2);
        let s1 = UsageSnapshot {
            account_id: "agy-1".into(),
            provider: ProviderKind::Antigravity,
            label: "Antigravity".into(),
            status: SnapshotStatus::Healthy,
            email: Some("dev@example.com".into()),
            subscription: None,
            usage_buckets: vec![pct_bucket("gemini-weekly", "Gemini · Weekly", 0.0, None)],
            quota: None,
            message: None,
            fetched_at: t1,
        };
        let alerts = eval.evaluate_at(
            std::slice::from_ref(&agy),
            &[s1],
            &settings,
            Instant::now(),
            t1,
        );
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].subtitle, "Gemini · Weekly reset early");
        assert!(
            alerts[0]
                .body
                .contains("Hey, your Gemini · Weekly usage has been reset early")
        );
    }

    #[test]
    fn reset_guards_suppress_login_switch_out_of_order_idle_and_muted_resets() {
        let mut eval = NotificationEvaluator::new();
        let acc = codex_account();
        let mut settings = AppSettings::default();
        let t0 = Utc::now();
        let future = t0 + ChronoDuration::hours(4);

        // Seed 85% used under user A.
        let s0 = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 85.0, Some(future))],
            Some(2),
            Some("alice@example.com"),
            SubscriptionPlan::Pro,
            t0,
        );
        eval.seed_from_cached(std::slice::from_ref(&acc), &[s0], &settings);

        // Out-of-order older snapshot must be ignored.
        let older = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 0.0, Some(future))],
            Some(2),
            Some("alice@example.com"),
            SubscriptionPlan::Pro,
            t0 - ChronoDuration::minutes(1),
        );
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                &[older],
                &settings,
                Instant::now(),
                t0
            )
            .is_empty()
        );

        // Switching login to bob@example.com at 2% must rebaseline silently (NO false reset!).
        let t1 = t0 + ChronoDuration::minutes(5);
        let switched = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 2.0, Some(future))],
            Some(0),
            Some("bob@example.com"),
            SubscriptionPlan::Max,
            t1,
        );
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                &[switched],
                &settings,
                Instant::now(),
                t1
            )
            .is_empty()
        );

        // Idle rollover (2% -> 0%) must NOT fire.
        let t2 = future + ChronoDuration::minutes(5);
        let idle_roll = codex_snapshot(
            vec![pct_bucket(
                "codex-primary",
                "5-hour",
                0.0,
                Some(future + ChronoDuration::hours(5)),
            )],
            Some(0),
            Some("bob@example.com"),
            SubscriptionPlan::Max,
            t2,
        );
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                &[idle_roll],
                &settings,
                Instant::now(),
                t2
            )
            .is_empty()
        );

        // Disabling notify_on_resets suppresses alerts while STILL advancing observations so
        // re-enabling later does not fire a stale reset.
        let t3 = t2 + ChronoDuration::minutes(10);
        let reset3 = t3 + ChronoDuration::hours(4);
        let high = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 70.0, Some(reset3))],
            Some(0),
            Some("bob@example.com"),
            SubscriptionPlan::Max,
            t3,
        );
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                &[high],
                &settings,
                Instant::now(),
                t3
            )
            .is_empty()
        );

        settings.notify_on_resets = false;
        let t4 = t3 + ChronoDuration::minutes(5);
        let dropped_while_muted = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 0.0, Some(reset3))],
            Some(0),
            Some("bob@example.com"),
            SubscriptionPlan::Max,
            t4,
        );
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                std::slice::from_ref(&dropped_while_muted),
                &settings,
                Instant::now(),
                t4,
            )
            .is_empty()
        );

        // Re-enabling notify_on_resets at 0% must NOT replay the muted reset.
        settings.notify_on_resets = true;
        let t5 = t4 + ChronoDuration::minutes(5);
        let mut after_unmute = dropped_while_muted;
        after_unmute.fetched_at = t5;
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                &[after_unmute],
                &settings,
                Instant::now(),
                t5
            )
            .is_empty()
        );
    }

    #[test]
    fn retains_banked_count_across_none_polls_and_reports_grants_and_unmatched_drops() {
        let mut eval = NotificationEvaluator::new();
        let acc = codex_account();
        let settings = AppSettings::default();
        let t0 = Utc::now();
        let future = t0 + ChronoDuration::hours(4);

        let s0 = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 2.0, Some(future))],
            Some(3),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t0,
        );
        eval.seed_from_cached(std::slice::from_ref(&acc), &[s0], &settings);

        // Poll with `banked_resets: None` retains `Some(3)`.
        let t1 = t0 + ChronoDuration::minutes(5);
        let s1 = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 2.0, Some(future))],
            None,
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t1,
        );
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                &[s1],
                &settings,
                Instant::now(),
                t1
            )
            .is_empty()
        );

        // Next poll reports `Some(2)` without a bucket reset -> emits banked count change.
        let t2 = t1 + ChronoDuration::minutes(5);
        let s2 = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 2.0, Some(future))],
            Some(2),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t2,
        );
        let a2 = eval.evaluate_at(
            std::slice::from_ref(&acc),
            &[s2],
            &settings,
            Instant::now(),
            t2,
        );
        assert_eq!(a2.len(), 1);
        assert_eq!(a2[0].subtitle, "Banked resets: 2 remaining");

        // Granting a new banked reset (`2 -> 3`) notifies cleanly.
        let t3 = t2 + ChronoDuration::minutes(5);
        let s3 = codex_snapshot(
            vec![pct_bucket("codex-primary", "5-hour", 2.0, Some(future))],
            Some(3),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            t3,
        );
        let a3 = eval.evaluate_at(
            std::slice::from_ref(&acc),
            &[s3],
            &settings,
            Instant::now(),
            t3,
        );
        assert_eq!(a3.len(), 1);
        assert_eq!(a3[0].subtitle, "Banked reset added");
    }

    #[test]
    fn stale_cached_snapshot_from_days_ago_does_not_fire_reset_on_restart() {
        let mut eval = NotificationEvaluator::new();
        let acc = codex_account();
        let settings = AppSettings::default();
        let now = Utc::now();
        let seven_days_ago = now - ChronoDuration::days(7);

        let old_cached = codex_snapshot(
            vec![pct_bucket(
                "codex-primary",
                "5-hour",
                70.0,
                Some(seven_days_ago + ChronoDuration::hours(4)),
            )],
            Some(2),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            seven_days_ago,
        );
        eval.seed_from_cached(std::slice::from_ref(&acc), &[old_cached], &settings);

        let fresh = codex_snapshot(
            vec![pct_bucket(
                "codex-primary",
                "5-hour",
                0.0,
                Some(now + ChronoDuration::hours(5)),
            )],
            Some(2),
            Some("dev@example.com"),
            SubscriptionPlan::Pro,
            now,
        );
        assert!(
            eval.evaluate_at(
                std::slice::from_ref(&acc),
                &[fresh],
                &settings,
                Instant::now(),
                now,
            )
            .is_empty(),
            "7-day-old cached seed must rebaseline silently instead of firing stale reset alert"
        );
    }
}
