//! Pure formatting helpers for currencies, tokens, quota percentages, and timers.

use chrono::{DateTime, Utc};

use crate::models::{ProviderKind, UsageBucketSnapshot, UsageSnapshot};

pub(crate) fn format_usd(amount: f64) -> String {
    let neg = amount < 0.0;
    let abs = amount.abs();
    let formatted = if abs >= 1_000.0 {
        format_with_commas(abs.round() as u64)
    } else {
        format!("{abs:.2}")
    };
    if neg {
        format!("-${formatted}")
    } else {
        format!("${formatted}")
    }
}

fn format_with_commas(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

pub(crate) fn format_tokens(tokens: i64) -> String {
    let abs = tokens.unsigned_abs() as f64;
    if abs >= 1_000_000_000.0 {
        format!("{:.1}B", abs / 1_000_000_000.0)
    } else if abs >= 1_000_000.0 {
        format!("{:.1}M", abs / 1_000_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.1}K", abs / 1_000.0)
    } else {
        format!("{tokens}")
    }
}

pub(crate) fn format_duration_ms(ms: f64) -> String {
    if !ms.is_finite() || ms <= 0.0 {
        return "—".to_string();
    }
    let total_secs = (ms / 1000.0).round() as u64;
    if total_secs == 0 {
        return "<1s".to_string();
    }
    if total_secs < 60 {
        format!("{total_secs}s")
    } else if total_secs < 3_600 {
        let m = total_secs / 60;
        let s = total_secs % 60;
        if s == 0 {
            format!("{m}m")
        } else {
            format!("{m}m {s}s")
        }
    } else {
        let h = total_secs / 3_600;
        let m = (total_secs % 3_600) / 60;
        format!("{h}h {m}m")
    }
}

/// Returns `true` when a `USD` bucket represents a remaining credit balance
/// rather than cumulative spend (e.g. Nous subscription credits: `used = 0`,
/// `remaining = Some(80)`, `limit = Some(100)`).
pub(crate) fn is_remaining_usd_balance(bucket: &UsageBucketSnapshot) -> bool {
    !bucket.id.eq_ignore_ascii_case("aws-projected")
        && !bucket.id.eq_ignore_ascii_case("aws-mtd")
        && bucket.unit.eq_ignore_ascii_case("USD")
        && bucket.used <= 0.0
        && bucket.remaining.is_some()
        && bucket.limit.is_some_and(|l| l > 0.0)
}

pub(crate) fn format_bucket_value(bucket: &UsageBucketSnapshot) -> String {
    let unit = bucket.unit.as_str();
    match unit {
        "%" => {
            if let Some(remaining) = bucket.remaining {
                format!("{:.0}% left", remaining.clamp(0.0, 100.0))
            } else {
                format!("{:.0}% used", bucket.used.clamp(0.0, 100.0))
            }
        }
        "USD" => match (bucket.limit, bucket.remaining) {
            (Some(limit), _) if limit > 0.0 && bucket.id.eq_ignore_ascii_case("aws-projected") => {
                format!("{} / {} proj", format_usd(bucket.used), format_usd(limit))
            }
            (Some(limit), Some(remaining)) if limit > 0.0 && is_remaining_usd_balance(bucket) => {
                format!("{} / {} left", format_usd(remaining), format_usd(limit))
            }
            (Some(limit), Some(_)) if limit > 0.0 => {
                format!("{} / {} spent", format_usd(bucket.used), format_usd(limit))
            }
            (None, Some(remaining)) if bucket.used <= 0.0 => format_usd(remaining),
            _ => format_usd(bucket.used),
        },
        "USD/hr" => format!("{}/hr", format_usd(bucket.used)),
        "requests" => match bucket.limit {
            Some(limit) if limit > 0.0 => format!("{:.0} / {:.0} req", bucket.used, limit),
            _ => format!("{:.0} req", bucket.used),
        },
        "credits" => match (bucket.limit, bucket.remaining) {
            (Some(limit), Some(rem)) if limit > 0.0 => format!("{rem:.0} / {limit:.0} cr left"),
            (_, Some(rem)) => format!("{rem:.0} cr left"),
            _ => format!("{:.0} cr", bucket.used),
        },
        _ => match (bucket.limit, bucket.remaining) {
            (Some(limit), Some(rem)) if limit > 0.0 => format!("{rem:.1} / {limit:.1} {unit}"),
            (_, Some(rem)) => format!("{rem:.2} {unit}"),
            _ => format!("{:.2} {unit}", bucket.used),
        },
    }
}

/// Unified fill fraction (`0.0..=1.0`) representing **usage consumed toward the
/// limit** across ALL bounded providers so every progress bar moves in the same
/// direction (`0% = fresh/unused` → `80% = alert` → `100% = exhausted`).
pub(crate) fn bucket_bar_fraction(bucket: &UsageBucketSnapshot) -> Option<f32> {
    let limit = bucket.limit.filter(|l| *l > 0.0)?;
    if bucket.unit == "%" {
        let used = if bucket.used > 0.0 || bucket.remaining.is_none() {
            bucket.used
        } else {
            (limit - bucket.remaining.unwrap_or(limit)).max(0.0)
        };
        Some((used / limit).clamp(0.0, 1.0) as f32)
    } else if bucket.unit == "credits" || is_remaining_usd_balance(bucket) {
        let rem = bucket.remaining.unwrap_or(0.0);
        let used = (limit - rem).max(0.0);
        Some((used / limit).clamp(0.0, 1.0) as f32)
    } else {
        Some((bucket.used / limit).clamp(0.0, 1.0) as f32)
    }
}

/// Ultra-compact countdown string for dense HUD rows (`2h 14m`, `5d`, `18m`, `soon`).
pub(crate) fn format_reset_short(reset_at: Option<DateTime<Utc>>) -> Option<String> {
    let target = reset_at?;
    let secs = target.signed_duration_since(Utc::now()).num_seconds();
    if secs <= 0 {
        return Some("soon".to_string());
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        Some(format!("{days}d {hours}h"))
    } else if hours > 0 {
        Some(format!("{hours}h {mins:02}m"))
    } else {
        Some(format!("{mins}m"))
    }
}

/// Crisp short tag identifying which window/quota a collapsed HUD metric represents
/// (e.g., `"5h"`, `"Wk"`, `"MTD"`, `"Cr"`).
pub(crate) fn short_bucket_tag(bucket: &UsageBucketSnapshot) -> Option<&'static str> {
    let id = bucket.id.to_ascii_lowercase();
    let label = bucket.label.to_ascii_lowercase();
    if id.contains("5h") || label.contains("5-hour") || label.contains("5h") {
        Some("5h")
    } else if id.contains("weekly") || label.contains("weekly") || id.contains("7d") {
        Some("Wk")
    } else if id.contains("projected") || label.contains("projected") {
        Some("Proj")
    } else if id.contains("mtd") || label.contains("month-to-date") {
        Some("MTD")
    } else if id.contains("credit") || label.contains("credit") {
        Some("Cr")
    } else if id.contains("premium") || label.contains("premium") {
        Some("Req")
    } else {
        None
    }
}

pub(crate) fn format_reset(reset_at: Option<DateTime<Utc>>) -> Option<String> {
    let target = reset_at?;
    let delta = target.signed_duration_since(Utc::now());
    let secs = delta.num_seconds();
    if secs <= 0 {
        return Some("Resets soon".to_string());
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        Some(format!("Resets in {days}d {hours}h"))
    } else if hours > 0 {
        Some(format!("Resets in {hours}h {mins:02}m"))
    } else {
        Some(format!("Resets in {mins}m"))
    }
}

pub(crate) fn format_ago(ts: DateTime<Utc>) -> String {
    let secs = Utc::now().signed_duration_since(ts).num_seconds().max(0);
    if secs < 45 {
        "just now".to_string()
    } else if secs < 60 {
        "<1m ago".to_string()
    } else if secs < 3_600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3_600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

pub(crate) fn display_buckets(snapshot: &UsageSnapshot) -> Vec<&UsageBucketSnapshot> {
    if snapshot.provider == ProviderKind::Nous {
        let primary: Vec<_> = snapshot
            .usage_buckets
            .iter()
            .filter(|b| b.id == "total-credits" || b.limit.is_some_and(|l| l > 0.0))
            .collect();
        if !primary.is_empty() {
            return primary;
        }
    }
    snapshot.usage_buckets.iter().collect()
}

/// Pick the most urgent / informative bucket to represent an account on a
/// single compact row (Exhausted > Error > Warning > lowest remaining ratio;
/// preserves the first bucket on ties so MTD / primary buckets win over auxiliary ones).
pub(crate) fn pick_primary_bucket<'a>(
    buckets: &[&'a UsageBucketSnapshot],
) -> Option<&'a UsageBucketSnapshot> {
    use crate::models::SnapshotStatus;
    fn rank(status: SnapshotStatus) -> u8 {
        match status {
            SnapshotStatus::Exhausted => 4,
            SnapshotStatus::Error => 3,
            SnapshotStatus::Warning => 2,
            SnapshotStatus::Stale => 1,
            _ => 0,
        }
    }
    fn rem_ratio(b: &UsageBucketSnapshot) -> f64 {
        crate::notifications::bucket_used_pct(b)
            .map(|used| (100.0 - used).clamp(0.0, 100.0))
            .unwrap_or(f64::INFINITY)
    }
    let candidates: Vec<&'a UsageBucketSnapshot> = buckets
        .iter()
        .copied()
        .filter(|b| {
            !(b.id.eq_ignore_ascii_case("local-projected")
                || (b.id.eq_ignore_ascii_case("aws-projected")
                    && b.status == SnapshotStatus::Healthy))
        })
        .collect();
    let pool = if candidates.is_empty() {
        buckets
    } else {
        &candidates
    };
    let mut best: Option<&'a UsageBucketSnapshot> = None;
    for &b in pool {
        match best {
            None => best = Some(b),
            Some(cur) => {
                let better = rank(b.status) > rank(cur.status)
                    || (rank(b.status) == rank(cur.status) && rem_ratio(b) < rem_ratio(cur));
                if better {
                    best = Some(b);
                }
            }
        }
    }
    best
}

/// Distill noisy HTTP/JSON/CLI error strings into a clean, concise one-line
/// summary for cards and the collapsed HUD. The full raw error remains
/// accessible when expanding a HUD card or opening Account details.
pub(crate) fn concise_error_message(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();

    if lower.contains("invalid_grant")
        || lower.contains("refresh token expired")
        || lower.contains("token is expired")
        || lower.contains("token expired")
        || lower.contains("401 unauthorized")
        || lower.contains("rejected the access token")
        || lower.contains("not signed in")
    {
        return "Session expired — sign in again to resume.".to_string();
    }
    if lower.contains("monthly aws cost explorer request cap reached") {
        return "Monthly AWS request cap reached (Settings → Cost Safety).".to_string();
    }
    if lower.contains("accessdenied")
        || lower.contains("403 forbidden")
        || lower.contains("lack required read-only permissions")
        || lower.contains("denied access")
    {
        return "Access denied — check credentials or account permissions.".to_string();
    }
    if lower.contains("429 ")
        || lower.contains("(429")
        || lower.contains("http 429")
        || lower.contains("status 429")
        || lower.contains("too many requests")
        || lower.contains("rate limit")
    {
        return "Rate limited — retry shortly.".to_string();
    }
    if crate::insights::is_newer_scriber_schema(trimmed) {
        return crate::insights::friendly_index_error(trimmed)
            .unwrap_or_else(|| trimmed.to_string());
    }
    if lower.contains("local insights worker timed out") {
        return "Local index sync timed out — try again shortly.".to_string();
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return "Request timed out — check network or provider CLI.".to_string();
    }
    if lower.contains("missing ") && lower.contains("api key")
        || lower.contains("no credential found")
        || lower.contains("credentials not found")
    {
        return "Credentials missing — configure in Accounts.".to_string();
    }
    if lower.contains("failed to launch") || lower.contains("no such file or directory") {
        return "Provider CLI not found on PATH.".to_string();
    }
    if lower.contains("keyring access was denied") {
        return "Keychain access denied — restart Burnrate to retry.".to_string();
    }
    if lower.contains("error sending request")
        || lower.contains("dns error")
        || lower.contains("connection refused")
    {
        return "Network error — unable to reach provider.".to_string();
    }

    // Fallback: strip embedded JSON blobs and truncate cleanly.
    let without_json = match trimmed.find('{') {
        Some(idx) if idx > 8 => trimmed[..idx].trim().trim_end_matches(':').trim(),
        _ => trimmed,
    };
    let single_line = without_json.lines().next().unwrap_or(without_json).trim();
    if single_line.chars().count() > 110 {
        let mut s: String = single_line.chars().take(107).collect();
        s.push('…');
        s
    } else {
        single_line.to_string()
    }
}

/// Ultra-terse error label for single-line menu-bar HUD rows.
pub(crate) fn hud_error_badge(raw: &str) -> String {
    if crate::insights::is_newer_scriber_schema(raw) {
        return "Update Burnrate".to_string();
    }
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains("invalid_grant")
        || lower.contains("refresh token expired")
        || lower.contains("token is expired")
        || lower.contains("token expired")
        || lower.contains("401 unauthorized")
        || lower.contains("rejected the access token")
        || lower.contains("not signed in")
    {
        return "Session expired".to_string();
    }
    if lower.contains("monthly aws cost explorer request cap reached") {
        return "AWS cap reached".to_string();
    }
    if lower.contains("accessdenied")
        || lower.contains("403 forbidden")
        || lower.contains("lack required read-only permissions")
        || lower.contains("denied access")
    {
        return "Access denied".to_string();
    }
    if lower.contains("429 ")
        || lower.contains("(429")
        || lower.contains("http 429")
        || lower.contains("status 429")
        || lower.contains("too many requests")
        || lower.contains("rate limit")
    {
        return "Rate limited".to_string();
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return "Timed out".to_string();
    }
    if lower.contains("missing ") && lower.contains("api key")
        || lower.contains("no credential found")
        || lower.contains("credentials not found")
    {
        return "Missing creds".to_string();
    }
    if lower.contains("failed to launch") || lower.contains("no such file or directory") {
        return "CLI missing".to_string();
    }
    if lower.contains("keyring access was denied") {
        return "Keychain denied".to_string();
    }
    if lower.contains("error sending request")
        || lower.contains("dns error")
        || lower.contains("connection refused")
    {
        return "Network error".to_string();
    }
    let concise = concise_error_message(raw);
    if concise.chars().count() > 22 {
        let mut s: String = concise.chars().take(21).collect();
        s.push('…');
        s
    } else {
        concise
    }
}

/// Compact, unambiguous single-line bucket value for HUD & Accounts rows
/// (`71% left`, `$80.00 left`, `$145.20/$145.00`, `$89.88`, `0 req`).
pub(crate) fn format_compact_bucket_value(bucket: &UsageBucketSnapshot) -> String {
    let unit = bucket.unit.trim();
    if unit == "%" {
        let pct = bucket
            .remaining
            .unwrap_or_else(|| (100.0 - bucket.used).clamp(0.0, 100.0));
        return format!("{:.0}% left", pct.clamp(0.0, 100.0));
    }
    if unit.eq_ignore_ascii_case("USD") {
        if is_remaining_usd_balance(bucket)
            && let Some(rem) = bucket.remaining
        {
            return format!("{} left", format_usd(rem));
        }
        if let Some(limit) = bucket.limit
            && limit > 0.0
        {
            return format!("{}/{}", format_usd(bucket.used), format_usd(limit));
        }
        if let Some(rem) = bucket.remaining {
            return format_usd(rem);
        }
        return format_usd(bucket.used);
    }
    if unit.eq_ignore_ascii_case("USD/hr") {
        return format!("${:.2}/hr", bucket.used);
    }
    if unit.eq_ignore_ascii_case("credits") {
        if let Some(rem) = bucket.remaining {
            return format!("{:.0} cr left", rem);
        }
        if let Some(limit) = bucket.limit {
            return format!("{:.0}/{:.0} cr", bucket.used, limit);
        }
        return format!("{:.0} cr", bucket.used);
    }
    if bucket.limit.is_none()
        && bucket.used <= 0.0
        && let Some(rem) = bucket.remaining
    {
        return format!("{:.2} {}", rem, short_unit(unit));
    }
    if let Some(limit) = bucket.limit {
        format!("{:.0}/{:.0} {}", bucket.used, limit, short_unit(unit))
    } else {
        format!("{:.0} {}", bucket.used, short_unit(unit))
    }
}

fn short_unit(unit: &str) -> &str {
    match unit.to_ascii_lowercase().as_str() {
        "requests" | "request" => "req",
        _ => unit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SnapshotStatus;

    #[test]
    fn formats_tokens_and_usd_cleanly() {
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(12.345), "$12.35");
        assert_eq!(format_usd(145.2), "$145.20");
        assert_eq!(format_usd(1250.4), "$1,250");
        assert_eq!(format_usd(53478.0), "$53,478");
        assert_eq!(format_tokens(950), "950");
        assert_eq!(format_tokens(12_500), "12.5K");
        assert_eq!(format_tokens(4_200_000), "4.2M");
    }

    #[test]
    fn formats_percent_and_usd_buckets() {
        let pct = UsageBucketSnapshot {
            id: "5h".to_string(),
            label: "5-hour".to_string(),
            window: None,
            used: 25.0,
            limit: Some(100.0),
            remaining: Some(75.0),
            unit: "%".to_string(),
            reset_at: None,
            status: SnapshotStatus::Healthy,
        };
        assert_eq!(format_bucket_value(&pct), "75% left");
        // Unified bar direction: 25% used -> 0.25 bar fraction
        assert!((bucket_bar_fraction(&pct).unwrap() - 0.25).abs() < 0.001);

        // Nous remaining-balance USD bucket (used=0, remaining=80, limit=100) -> 20% used, "$80.00 / $100.00 left"
        let nous = UsageBucketSnapshot {
            id: "subscription-credits".to_string(),
            label: "Subscription credits".to_string(),
            window: None,
            used: 0.0,
            limit: Some(100.0),
            remaining: Some(80.0),
            unit: "USD".to_string(),
            reset_at: None,
            status: SnapshotStatus::Healthy,
        };
        assert_eq!(format_bucket_value(&nous), "$80.00 / $100.00 left");
        assert_eq!(format_compact_bucket_value(&nous), "$80.00 left");
        assert!((bucket_bar_fraction(&nous).unwrap() - 0.20).abs() < 0.001);

        let aws_proj = UsageBucketSnapshot {
            id: "aws-projected".to_string(),
            label: "Projected month".to_string(),
            window: Some("month-end forecast".to_string()),
            used: 3120.0,
            limit: Some(3000.0),
            remaining: Some(0.0),
            unit: "USD".to_string(),
            reset_at: None,
            status: SnapshotStatus::Warning,
        };
        assert_eq!(format_bucket_value(&aws_proj), "$3,120 / $3,000 proj");
        assert_eq!(short_bucket_tag(&aws_proj), Some("Proj"));

        // Healthy projected bucket stays secondary to MTD; Warning projected bucket promotes.
        let aws_mtd = UsageBucketSnapshot {
            id: "aws-mtd".to_string(),
            label: "AWS month-to-date".to_string(),
            window: Some("month-to-date".to_string()),
            used: 1100.0,
            limit: Some(3000.0),
            remaining: Some(1900.0),
            unit: "USD".to_string(),
            reset_at: None,
            status: SnapshotStatus::Healthy,
        };
        let mut aws_proj_ok = aws_proj.clone();
        aws_proj_ok.used = 2600.0;
        aws_proj_ok.remaining = Some(400.0);
        aws_proj_ok.status = SnapshotStatus::Healthy;
        assert_eq!(
            pick_primary_bucket(&[&aws_mtd, &aws_proj_ok]).unwrap().id,
            "aws-mtd"
        );
        assert_eq!(
            pick_primary_bucket(&[&aws_mtd, &aws_proj]).unwrap().id,
            "aws-projected"
        );
    }

    #[test]
    fn distills_noisy_oauth_and_http_errors_into_clean_summaries() {
        let raw_claude = r#"Claude Code OAuth token refresh failed: Claude OAuth token refresh error (400 Bad Request): {"error": "invalid_grant", "error_description": "Refresh token expired"}. Run `claude auth login` to refresh Claude Code authentication."#;
        assert_eq!(
            concise_error_message(raw_claude),
            "Session expired — sign in again to resume."
        );
        assert_eq!(
            concise_error_message("Monthly AWS Cost Explorer request cap reached (60/60)"),
            "Monthly AWS request cap reached (Settings → Cost Safety)."
        );
        assert_eq!(
            concise_error_message("API error 429 Too Many Requests"),
            "Rate limited — retry shortly."
        );
        assert_eq!(
            concise_error_message("Provider returned 500: {\"internal\":\"trace\"}"),
            "Provider returned 500"
        );
    }
}
