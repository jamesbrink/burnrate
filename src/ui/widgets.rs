//! Custom reusable egui widgets (badges, status pills, quota meters, sparklines, bar charts).

use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, RichText, Sense, Stroke, Ui,
    Vec2,
};

use crate::models::{LocalDailyUsage, ProviderKind, SnapshotStatus, UsageBucketSnapshot};

use super::{
    format,
    theme::{Palette, provider_accent},
};

pub(crate) fn card_frame(palette: Palette) -> Frame {
    Frame::NONE
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(Margin::same(12))
}

pub(crate) fn compact_card_frame(palette: Palette) -> Frame {
    Frame::NONE
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(10, 9))
}

pub(crate) fn provider_badge(ui: &mut Ui, provider: ProviderKind, compact: bool) {
    let accent = provider_accent(provider);
    let bg = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 34);
    let stroke = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 110);
    let size = if compact { 10.5 } else { 11.0 };
    let pad = if compact {
        Margin::symmetric(5, 2)
    } else {
        Margin::symmetric(6, 3)
    };
    Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(pad)
        .show(ui, |ui| {
            ui.label(
                RichText::new(provider.short_badge())
                    .size(size)
                    .strong()
                    .color(accent),
            );
        });
}

pub(crate) fn status_pill(ui: &mut Ui, palette: Palette, status: SnapshotStatus, short: bool) {
    let (fg, bg) = palette.status_colors(status);
    let text = if short {
        status.short_label()
    } else {
        status.long_label()
    };
    Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 80),
        ))
        .corner_radius(CornerRadius::same(99))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.0, fg);
                ui.label(RichText::new(text).size(11.0).strong().color(fg));
            });
        });
}

pub(crate) fn quota_bucket_row(
    ui: &mut Ui,
    palette: Palette,
    bucket: &UsageBucketSnapshot,
    compact: bool,
) {
    let (status_fg, _) = palette.status_colors(bucket.status);
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = if compact { 3.0 } else { 4.0 };
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&bucket.label)
                    .size(if compact { 12.0 } else { 12.5 })
                    .color(palette.fg_soft),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format::format_bucket_value(bucket))
                        .size(if compact { 12.0 } else { 12.5 })
                        .strong()
                        .color(palette.fg),
                );
            });
        });

        if let Some(fraction) = format::bucket_bar_fraction(bucket) {
            let height = if compact { 5.0 } else { 6.5 };
            let desired = Vec2::new(ui.available_width().max(40.0), height);
            let (rect, response) = ui.allocate_exact_size(desired, Sense::hover());
            let radius = CornerRadius::same((height * 0.5) as u8);
            ui.painter().rect_filled(rect, radius, palette.track);
            let fill_w = (rect.width() * fraction).max(if fraction > 0.0 { 4.0 } else { 0.0 });
            if fill_w > 0.0 {
                let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
                ui.painter().rect_filled(fill_rect, radius, status_fg);
            }
            if response.hovered() {
                response.on_hover_text(format!(
                    "{}: {}",
                    bucket.label,
                    format::format_bucket_value(bucket)
                ));
            }
        }

        if let Some(reset) = format::format_reset(bucket.reset_at) {
            ui.label(RichText::new(reset).size(10.5).color(palette.fg_faint));
        }
    });
}

pub(crate) fn kpi_card(
    ui: &mut Ui,
    palette: Palette,
    title: &str,
    value: &str,
    subtitle: &str,
    accent: Color32,
) {
    card_frame(palette).show(ui, |ui| {
        ui.set_min_width(140.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.label(RichText::new(title).size(11.5).color(palette.fg_soft));
            ui.label(RichText::new(value).size(20.0).strong().color(accent));
            ui.label(RichText::new(subtitle).size(11.0).color(palette.fg_faint));
        });
    });
}

/// Inline 14-day spend sparkline painted with egui primitives.
pub(crate) fn sparkline(
    ui: &mut Ui,
    palette: Palette,
    daily: &[LocalDailyUsage],
    size: Vec2,
    accent: Color32,
) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if daily.is_empty() {
        return;
    }

    let max_val = daily
        .iter()
        .map(|d| d.cost_usd)
        .fold(0.0_f64, f64::max)
        .max(0.01);

    let pad = 2.0;
    let inner = rect.shrink(pad);
    let n = daily.len();
    let step_x = if n > 1 {
        inner.width() / (n - 1) as f32
    } else {
        0.0
    };

    let mut points = Vec::with_capacity(n);
    for (i, d) in daily.iter().enumerate() {
        let x = if n == 1 {
            inner.center().x
        } else {
            inner.left() + step_x * i as f32
        };
        let norm = (d.cost_usd / max_val).clamp(0.0, 1.0) as f32;
        let y = inner.bottom() - norm * inner.height();
        points.push(Pos2::new(x, y));
    }

    let painter = ui.painter();
    if points.len() >= 2 {
        painter.add(egui::Shape::line(points.clone(), Stroke::new(1.75, accent)));
    }
    if let Some(&last) = points.last() {
        painter.circle_filled(last, 2.5, accent);
    }

    if let Some(hover_pos) = response.hover_pos() {
        let mut closest_idx = 0usize;
        let mut best_dist = f32::MAX;
        for (i, p) in points.iter().enumerate() {
            let d = (p.x - hover_pos.x).abs();
            if d < best_dist {
                best_dist = d;
                closest_idx = i;
            }
        }
        let item = &daily[closest_idx];
        painter.circle_filled(points[closest_idx], 3.5, palette.fg);
        response.on_hover_text(format!(
            "{}: {} ({} sessions)",
            item.date,
            format::format_usd(item.cost_usd),
            item.sessions
        ));
    }
}

/// Interactive daily bar chart for Local Insights.
pub(crate) fn daily_bar_chart(
    ui: &mut Ui,
    palette: Palette,
    daily: &[LocalDailyUsage],
    height: f32,
    accent: Color32,
) {
    let width = ui.available_width().max(180.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();

    painter.rect_filled(rect, CornerRadius::same(8), palette.bg_elevated);
    if daily.is_empty() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "No daily activity recorded yet",
            FontId::proportional(12.0),
            palette.fg_faint,
        );
        return;
    }

    let chart = Rect::from_min_max(
        Pos2::new(rect.left() + 10.0, rect.top() + 10.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 22.0),
    );
    let max_val = daily
        .iter()
        .map(|d| d.cost_usd)
        .fold(0.0_f64, f64::max)
        .max(0.01);

    let count = daily.len();
    let slot_w = chart.width() / count as f32;
    let bar_w = (slot_w * 0.65).clamp(4.0, 28.0);
    let hover_pos = response.hover_pos();
    let mut hovered_item: Option<&LocalDailyUsage> = None;

    for (i, item) in daily.iter().enumerate() {
        let cx = chart.left() + slot_w * (i as f32 + 0.5);
        let norm = (item.cost_usd / max_val).clamp(0.0, 1.0) as f32;
        let bar_h = (norm * chart.height()).max(if item.cost_usd > 0.0 { 3.0 } else { 1.0 });
        let bar_rect = Rect::from_min_max(
            Pos2::new(cx - bar_w * 0.5, chart.bottom() - bar_h),
            Pos2::new(cx + bar_w * 0.5, chart.bottom()),
        );
        let is_hovered = hover_pos.is_some_and(|pos| (pos.x - cx).abs() <= slot_w * 0.5);
        if is_hovered {
            hovered_item = Some(item);
        }
        let color = if is_hovered { palette.ember } else { accent };
        painter.rect_filled(bar_rect, CornerRadius::same(3), color);

        // Date labels on first, middle, and last bar.
        if i == 0 || i + 1 == count || (count >= 6 && i == count / 2) {
            let short_date = item.date.get(5..).unwrap_or(&item.date);
            painter.text(
                Pos2::new(cx, rect.bottom() - 10.0),
                Align2::CENTER_CENTER,
                short_date,
                FontId::proportional(10.0),
                palette.fg_faint,
            );
        }
    }

    if let Some(item) = hovered_item {
        response.on_hover_text(format!(
            "{}\n{} · {} session{}",
            item.date,
            format::format_usd(item.cost_usd),
            item.sessions,
            if item.sessions == 1 { "" } else { "s" }
        ));
    }
}
