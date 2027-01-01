//! Modern macOS-inspired reusable egui widgets with rock-solid non-overlapping layouts.

use egui::{
    Align2, Color32, CornerRadius, FontId, Frame, Margin, Pos2, Rect, Response, RichText, Sense,
    Stroke, Ui, Vec2, containers::Sides,
};

use crate::models::{LocalDailyUsage, ProviderKind, SnapshotStatus, UsageBucketSnapshot};

use super::{format, theme::Palette};

/// A spinner that repaints at ~20 FPS instead of every frame, and not at all
/// while the window is occluded or minimized (`egui::Spinner` requests a
/// repaint on every frame, which keeps the GPU busy for a progress glyph).
pub(crate) fn throttled_spinner(ui: &mut Ui) {
    let size = ui.style().spacing.interact_size.y;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let color = ui.visuals().strong_text_color();
    paint_throttled_spinner(ui, rect, color);
}

pub(crate) fn paint_throttled_spinner(ui: &Ui, rect: Rect, color: Color32) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let hidden = ui.input(|i| {
        let viewport = i.viewport();
        viewport.occluded == Some(true) || viewport.minimized == Some(true)
    });
    let (start, sweep) = if hidden {
        (0.0_f64, 200.0_f64.to_radians())
    } else {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
        let time = ui.input(|i| i.time);
        (
            time * std::f64::consts::TAU,
            240.0_f64.to_radians() * time.sin(),
        )
    };
    let radius = (rect.height() / 2.0 - 2.0).max(1.0);
    let points: Vec<Pos2> = (0..=20)
        .map(|i| {
            let angle = start + sweep * f64::from(i) / 20.0;
            rect.center() + radius * Vec2::new(angle.cos() as f32, angle.sin() as f32)
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(3.0, color)));
}

pub(crate) fn card_frame(palette: Palette) -> Frame {
    Frame::NONE
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(12))
        .shadow(palette.card_shadow)
        .inner_margin(Margin::same(15))
}

pub(crate) fn compact_card_frame(palette: Palette) -> Frame {
    Frame::NONE
        .fill(palette.bg_card)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(10))
        .shadow(palette.card_shadow)
        .inner_margin(Margin::symmetric(12, 10))
}

pub(crate) fn primary_button(ui: &mut Ui, palette: Palette, text: &str) -> Response {
    ui.add(
        egui::Button::new(
            RichText::new(text)
                .size(12.5)
                .strong()
                .color(palette.accent_fg),
        )
        .fill(palette.accent_btn)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8)),
    )
}

pub(crate) fn subtle_button(ui: &mut Ui, palette: Palette, text: &str, enabled: bool) -> Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).size(12.0).color(palette.fg))
            .fill(palette.bg_elevated)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(7)),
    )
}

/// Crisp macOS-style rounded-square provider icon badge featuring the real brand logo.
pub(crate) fn provider_badge(ui: &mut Ui, provider: ProviderKind, compact: bool) {
    let dim = if compact { 26.0 } else { 32.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(dim), Sense::hover());
    let radius = CornerRadius::same(if compact { 7 } else { 9 });
    super::provider_icons::paint_provider_badge(ui, provider, rect, radius);
}

/// Matching rounded-square monogram badge for additional scriber-indexed harnesses
/// (e.g. Cursor, Goose, Zed, Kilo Code, Factory Droid, Kiro, Mistral Vibe, Crush, OpenHands, Qwen Code, Continue, Aider).
pub(crate) fn monogram_badge(ui: &mut Ui, short_code: &str, accent: Color32, compact: bool) {
    let dim = if compact { 26.0 } else { 32.0 };
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(dim), Sense::hover());
    let radius = CornerRadius::same(if compact { 7 } else { 9 });
    let is_dark = ui.visuals().dark_mode;
    let bg = Color32::from_rgba_unmultiplied(
        accent.r(),
        accent.g(),
        accent.b(),
        if is_dark { 28 } else { 20 },
    );
    let border = Color32::from_rgba_unmultiplied(
        accent.r(),
        accent.g(),
        accent.b(),
        if is_dark { 72 } else { 64 },
    );
    let painter = ui.painter();
    painter.rect_filled(rect, radius, bg);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        short_code,
        FontId::proportional((dim * 0.34).max(9.0)),
        accent,
    );
}

/// Intuitive 2×3 dot drag handle (`⋮⋮`) with Grab / Grabbing cursor feedback.
pub(crate) fn drag_grip_handle(
    ui: &mut Ui,
    palette: Palette,
    is_dragging: bool,
    salt: (&str, &str),
) -> Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 32.0), Sense::hover());
    let resp = ui
        .interact(rect, ui.make_persistent_id(salt), Sense::click_and_drag())
        .on_hover_cursor(if is_dragging {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        })
        .on_hover_text("Drag to reorder");

    let dot_color = if is_dragging || resp.dragged() {
        palette.accent
    } else if resp.hovered() {
        palette.fg
    } else {
        palette.fg_faint
    };

    let cx = rect.center().x;
    let cy = rect.center().y;
    let dx = 3.0;
    let dy = 5.0;
    let painter = ui.painter();
    for row in [-1.0, 0.0, 1.0] {
        for col in [-1.0, 1.0] {
            painter.circle_filled(Pos2::new(cx + col * dx, cy + row * dy), 1.45, dot_color);
        }
    }

    resp
}

/// Clean macOS-style pill toggle switch (clearer & more native than unlabeled checkboxes).
pub(crate) fn toggle_switch(ui: &mut Ui, palette: Palette, on: &mut bool) -> Response {
    let size = Vec2::new(34.0, 19.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, "Enabled")
    });
    resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let how_on = ui.ctx().animate_bool_responsive(resp.id, *on);
    let bg = if *on {
        palette.accent_btn
    } else {
        palette.track
    };
    let radius = CornerRadius::same(10);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, bg);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(
            if resp.has_focus() { 2.0 } else { 1.0 },
            if resp.has_focus() || *on {
                palette.accent
            } else {
                palette.border_strong
            },
        ),
        egui::StrokeKind::Inside,
    );
    let knob_r = 7.0;
    let knob_x = egui::lerp((rect.left() + 9.5)..=(rect.right() - 9.5), how_on);
    painter.circle_filled(Pos2::new(knob_x, rect.center().y), knob_r, Color32::WHITE);
    resp
}

/// Crisp macOS-style percentage threshold slider with a clearly visible track,
/// semantic active fill, circular thumb, and fixed-width integer value pill.
///
/// Allocates one exact-sized rect (`244×26`) and paints left-to-right directly,
/// so stacked rows inside `Sides` align pixel-for-pixel in both Light and Dark mode.
#[allow(clippy::too_many_arguments)]
pub(crate) fn threshold_slider(
    ui: &mut Ui,
    palette: Palette,
    id_salt: impl egui::AsIdSalt,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    step: f64,
    fill_color: Color32,
    enabled: bool,
) -> Response {
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(f64::EPSILON);

    let total_w = 244.0_f32;
    let total_h = 26.0_f32;
    let pill_w = 68.0_f32;
    let gap = 10.0_f32;
    let track_pad = 8.0_f32;

    let (outer_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, total_h), Sense::hover());
    let track_hit_rect = Rect::from_min_max(
        outer_rect.min,
        Pos2::new(outer_rect.right() - pill_w - gap, outer_rect.bottom()),
    );
    let track_left = track_hit_rect.left() + track_pad;
    let track_right = track_hit_rect.right() - track_pad;
    let track_w = (track_right - track_left).max(1.0);

    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let mut resp = ui.interact(track_hit_rect, ui.make_persistent_id(id_salt), sense);
    if enabled {
        let cursor = if resp.dragged() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::PointingHand
        };
        resp = resp.on_hover_cursor(cursor);
    }

    let snap = |raw: f64| -> f64 {
        let clamped = raw.clamp(min, max);
        if step > 0.0 {
            (((clamped - min) / step).round() * step + min).clamp(min, max)
        } else {
            clamped
        }
    };

    let before = *value;
    if enabled {
        if (resp.clicked() || resp.dragged())
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let t = f64::from(((pos.x - track_left) / track_w).clamp(0.0, 1.0));
            *value = snap(min + t * span);
        }
        if resp.has_focus() {
            let delta = ui.input(|i| {
                if i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp) {
                    Some(step.max(1.0))
                } else if i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown)
                {
                    Some(-step.max(1.0))
                } else {
                    None
                }
            });
            if let Some(d) = delta {
                *value = snap(*value + d);
            }
        }
    }
    if (*value - before).abs() > f64::EPSILON {
        resp.mark_changed();
    }

    let frac = ((*value - min) / span).clamp(0.0, 1.0) as f32;
    let cy = outer_rect.center().y;
    let knob_x = track_left + frac * track_w;

    let painter = ui.painter();
    let track_h = 6.0_f32;
    let track_rect = Rect::from_min_max(
        Pos2::new(track_left, cy - track_h * 0.5),
        Pos2::new(track_right, cy + track_h * 0.5),
    );
    let track_radius = CornerRadius::same(3);

    // 1. Clearly visible background rail (high contrast in both Light and Dark mode)
    let rail_fill = if enabled {
        palette.track
    } else {
        palette.bg_elevated
    };
    let rail_border = if palette.is_dark {
        palette.border
    } else {
        palette.border_strong
    };
    painter.rect_filled(track_rect, track_radius, rail_fill);
    painter.rect_stroke(
        track_rect,
        track_radius,
        Stroke::new(1.0, rail_border),
        egui::StrokeKind::Inside,
    );

    // 2. Semantic filled portion up to knob
    let active_fill = if enabled {
        fill_color
    } else {
        palette.fg_faint
    };
    if knob_x > track_left + 1.0 {
        let filled_rect = Rect::from_min_max(
            track_rect.min,
            Pos2::new(knob_x.min(track_right), track_rect.bottom()),
        );
        painter.rect_filled(filled_rect, track_radius, active_fill);
    }

    // 3. Crisp macOS circular thumb with subtle shadow & focus/hover ring
    let knob_r = if enabled && (resp.hovered() || resp.dragged()) {
        8.25
    } else {
        7.5
    };
    let knob_center = Pos2::new(knob_x, cy);
    painter.circle_filled(
        Pos2::new(knob_center.x, knob_center.y + 1.0),
        knob_r + 0.5,
        Color32::from_black_alpha(if palette.is_dark { 80 } else { 32 }),
    );
    painter.circle_filled(
        knob_center,
        knob_r,
        if enabled {
            Color32::WHITE
        } else {
            palette.bg_elevated
        },
    );
    let knob_stroke_color = if enabled && (resp.hovered() || resp.dragged() || resp.has_focus()) {
        active_fill
    } else {
        palette.border_strong
    };
    painter.circle_stroke(
        knob_center,
        knob_r,
        Stroke::new(
            if enabled && (resp.dragged() || resp.has_focus()) {
                2.0
            } else {
                1.25
            },
            knob_stroke_color,
        ),
    );

    // 4. Fixed-width integer readout pill (`80% used`, `95% used`) aligned cleanly to right edge
    let pill_rect = Rect::from_min_max(
        Pos2::new(outer_rect.right() - pill_w, cy - 12.0),
        Pos2::new(outer_rect.right(), cy + 12.0),
    );
    let pill_radius = CornerRadius::same(7);
    painter.rect_filled(pill_rect, pill_radius, palette.bg_elevated);
    painter.rect_stroke(
        pill_rect,
        pill_radius,
        Stroke::new(
            1.0,
            if enabled && (resp.hovered() || resp.dragged()) {
                palette.border_strong
            } else {
                palette.border
            },
        ),
        egui::StrokeKind::Inside,
    );
    let value_text = format!("{}% used", value.round() as i32);
    painter.text(
        pill_rect.center(),
        Align2::CENTER_CENTER,
        value_text,
        FontId::proportional(11.5),
        if enabled {
            palette.fg
        } else {
            palette.fg_faint
        },
    );

    resp
}

/// Full-width rounded progress bar for download/install progress and similar meters.
#[cfg_attr(not(feature = "updater"), allow(dead_code))]
pub(crate) fn full_width_progress_bar(
    ui: &mut Ui,
    palette: Palette,
    fraction: f32,
    fg: Color32,
    height: f32,
) {
    let width = ui.available_width().max(40.0);
    let size = Vec2::new(width, height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let radius = CornerRadius::same((height * 0.5).ceil() as u8);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, palette.track);
    let clamped = fraction.clamp(0.0, 1.0);
    let fill_w = (rect.width() * clamped).max(if clamped > 0.0 { height } else { 0.0 });
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w.min(rect.width()), height));
        painter.rect_filled(fill_rect, radius, fg);
    }
}

/// Compact inline rounded micro progress bar for dense HUD and Accounts rows.
pub(crate) fn micro_progress_bar(
    ui: &mut Ui,
    palette: Palette,
    fraction: f32,
    fg: Color32,
    width: f32,
) {
    let size = Vec2::new(width, 5.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let radius = CornerRadius::same(3);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, palette.track);
    let clamped = fraction.clamp(0.0, 1.0);
    let fill_w = (rect.width() * clamped).max(if clamped > 0.0 { 3.5 } else { 0.0 });
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        painter.rect_filled(fill_rect, radius, fg);
    }
}

/// Exact-sized status pill (`• Status`) painted directly so it NEVER expands
/// to fill parent width inside `Sides` or reverses under `right_to_left` layouts.
pub(crate) fn status_pill(ui: &mut Ui, palette: Palette, status: SnapshotStatus, short: bool) {
    let (fg, bg) = palette.status_colors(status);
    let text = if short {
        status.short_label()
    } else {
        status.long_label()
    };
    let font = FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let pad_x = 9.0;
    let dot_d = 6.0;
    let gap = 5.0;
    let width = pad_x + dot_d + gap + galley.size().x + pad_x;
    let height = 22.0;

    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let radius = CornerRadius::same(11);
    let border = Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 70);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, bg);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );

    let dot_center = Pos2::new(rect.left() + pad_x + dot_d * 0.5, rect.center().y);
    painter.circle_filled(dot_center, dot_d * 0.5, fg);

    let text_pos = Pos2::new(
        rect.left() + pad_x + dot_d + gap,
        rect.center().y - galley.size().y * 0.5,
    );
    painter.galley(text_pos, galley, fg);
}

/// Compact exact-sized text pill badge that never expands inside `Sides`.
pub(crate) fn text_pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) {
    let font = FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let pad_x = 8.0;
    let width = pad_x + galley.size().x + pad_x;
    let height = 20.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let radius = CornerRadius::same(10);
    let border = Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 65);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, bg);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let text_pos = Pos2::new(rect.left() + pad_x, rect.center().y - galley.size().y * 0.5);
    painter.galley(text_pos, galley, fg);
}

/// Clean macOS-style segmented control pill group.
pub(crate) fn segmented_control<T: Copy + PartialEq>(
    ui: &mut Ui,
    palette: Palette,
    current: &mut T,
    options: &[(T, &str)],
    compact: bool,
) -> bool {
    let mut changed = false;
    Frame::NONE
        .fill(palette.bg_segment)
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            let is_rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                // When placed inside Sides' right_to_left slot, iterate in reverse
                // so the options still read naturally left-to-right on screen.
                let iter: Vec<(T, &str)> = if is_rtl {
                    options.iter().rev().copied().collect()
                } else {
                    options.to_vec()
                };
                for (value, label) in iter {
                    let selected = *current == value;
                    let fill = if selected {
                        palette.bg_segment_active
                    } else {
                        Color32::TRANSPARENT
                    };
                    let stroke = if selected {
                        Stroke::new(1.0, palette.border_subtle)
                    } else {
                        Stroke::NONE
                    };
                    let fg = if selected {
                        palette.fg
                    } else {
                        palette.fg_soft
                    };
                    let pad = if compact {
                        Vec2::new(7.0, 3.0)
                    } else {
                        Vec2::new(10.0, 4.5)
                    };
                    let text = RichText::new(label)
                        .size(if compact { 11.0 } else { 12.0 })
                        .color(fg);
                    let text = if selected { text.strong() } else { text };
                    let btn = egui::Button::new(text)
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(7));
                    let resp = ui.scope(|ui| {
                        ui.spacing_mut().button_padding = pad;
                        ui.add(btn)
                    });
                    if resp.inner.clicked() && !selected {
                        *current = value;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Full-width non-overlapping quota bucket row (label left, value right, smooth progress bar below).
pub(crate) fn quota_bucket_row(
    ui: &mut Ui,
    palette: Palette,
    bucket: &UsageBucketSnapshot,
    compact: bool,
) {
    let (status_fg, _) = palette.status_colors(bucket.status);
    let label_size = if compact { 11.5 } else { 12.5 };

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = if compact { 4.0 } else { 5.0 };

        Sides::new().shrink_left().show(
            ui,
            |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&bucket.label)
                            .size(label_size)
                            .color(palette.fg_soft),
                    )
                    .truncate(),
                );
            },
            |ui| {
                ui.label(
                    RichText::new(format::format_bucket_value(bucket))
                        .size(label_size)
                        .strong()
                        .color(palette.fg),
                );
            },
        );

        if let Some(fraction) = format::bucket_bar_fraction(bucket) {
            let height = if compact { 5.0 } else { 6.0 };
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
        } else if let Some(window) = bucket
            .window
            .as_deref()
            .filter(|w| !w.trim().is_empty() && !w.eq_ignore_ascii_case("month-to-date"))
        {
            ui.add(
                egui::Label::new(RichText::new(window).size(10.5).color(palette.fg_faint))
                    .truncate(),
            )
            .on_hover_text(window);
        }
    });
}

/// Full-width KPI summary card designed to sit inside an equal-width column grid.
pub(crate) fn kpi_card(
    ui: &mut Ui,
    palette: Palette,
    title: &str,
    value: &str,
    subtitle: &str,
    accent: Color32,
) {
    card_frame(palette).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(
                RichText::new(title)
                    .size(11.5)
                    .strong()
                    .color(palette.fg_soft),
            );
            ui.label(RichText::new(value).size(22.0).strong().color(accent));
            ui.add(
                egui::Label::new(RichText::new(subtitle).size(11.0).color(palette.fg_faint))
                    .truncate(),
            );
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

    let inner = rect.shrink(2.0);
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

    painter.rect_filled(rect, CornerRadius::same(10), palette.bg_elevated);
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

    let max_val = daily
        .iter()
        .map(|d| d.cost_usd)
        .fold(0.0_f64, f64::max)
        .max(0.01);

    // Subtle Y-axis peak & baseline labels so scale is legible without hovering
    let peak_label = format::format_usd(max_val);
    let peak_galley =
        painter.layout_no_wrap(peak_label, FontId::proportional(9.5), palette.fg_faint);
    let y_axis_w = (peak_galley.size().x + 12.0).max(42.0);

    let chart = Rect::from_min_max(
        Pos2::new(rect.left() + y_axis_w, rect.top() + 12.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 24.0),
    );
    painter.galley(
        Pos2::new(rect.left() + 8.0, chart.top() - 2.0),
        peak_galley,
        palette.fg_faint,
    );
    painter.text(
        Pos2::new(rect.left() + 8.0, chart.bottom()),
        Align2::LEFT_BOTTOM,
        "$0",
        FontId::proportional(9.5),
        palette.fg_faint,
    );
    // Subtle top & mid horizontal gridlines
    painter.line_segment(
        [
            Pos2::new(chart.left(), chart.top()),
            Pos2::new(chart.right(), chart.top()),
        ],
        Stroke::new(1.0, palette.border_subtle),
    );
    painter.line_segment(
        [
            Pos2::new(chart.left(), chart.center().y),
            Pos2::new(chart.right(), chart.center().y),
        ],
        Stroke::new(1.0, palette.border_subtle),
    );

    let count = daily.len();
    let slot_w = chart.width() / count as f32;
    let bar_w = (slot_w * 0.62).clamp(4.0, 28.0);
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
        painter.rect_filled(bar_rect, CornerRadius::same(4), color);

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
