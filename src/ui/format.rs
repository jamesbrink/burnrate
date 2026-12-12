//! Pure formatting helpers for currencies, tokens, quota percentages, and timers.

use chrono::{DateTime, Utc};

use crate::models::{ProviderKind, UsageBucketSnapshot, UsageSnapshot};

pub(crate) fn format_usd(amount: f64) -> String {
    let neg = amount < 0.0;
    let abs = amount.abs();
    let formatted = if abs >= 1_000.0 {
        format_with_commas(abs.round() as u64)
    } else if abs >= 100.0 {
        format!("{abs:.1}")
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
            (Some(limit), Some(_)) if limit > 0.0 => {
                format!("{} / {}", format_usd(bucket.used), format_usd(limit))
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
            (Some(limit), Some(rem)) if limit > 0.0 => format!("{rem:.0} / {limit:.0} cr"),
            (_, Some(rem)) => format!("{rem:.0} cr"),
            _ => format!("{:.0} cr", bucket.used),
        },
        _ => match (bucket.limit, bucket.remaining) {
            (Some(limit), Some(rem)) if limit > 0.0 => format!("{rem:.1} / {limit:.1} {unit}"),
            (_, Some(rem)) => format!("{rem:.2} {unit}"),
            _ => format!("{:.2} {unit}", bucket.used),
        },
    }
}

/// Fill fraction (`0.0..=1.0`) for a quota bar. For percentage-remaining buckets
/// this shows remaining headroom; for spend-vs-budget buckets it shows spend used.
pub(crate) fn bucket_bar_fraction(bucket: &UsageBucketSnapshot) -> Option<f32> {
    let limit = bucket.limit.filter(|l| *l > 0.0)?;
    if bucket.unit == "%" {
        let rem = bucket
            .remaining
            .unwrap_or_else(|| (limit - bucket.used).max(0.0));
        Some((rem / limit).clamp(0.0, 1.0) as f32)
    } else if bucket.unit == "credits" {
        let rem = bucket.remaining.unwrap_or(0.0);
        Some((rem / limit).clamp(0.0, 1.0) as f32)
    } else {
        Some((bucket.used / limit).clamp(0.0, 1.0) as f32)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SnapshotStatus;

    #[test]
    fn formats_tokens_and_usd_cleanly() {
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(12.345), "$12.35");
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
        assert!((bucket_bar_fraction(&pct).unwrap() - 0.75).abs() < 0.001);
    }
}
