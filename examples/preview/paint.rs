use egui::*;
pub const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
pub const BG: Color32 = rgb(16, 18, 22);
pub const BAR: Color32 = rgb(21, 23, 28);
pub const PANEL: Color32 = rgb(26, 29, 35);
pub const HOVER: Color32 = rgb(39, 43, 51);
pub const RULE: Color32 = rgb(48, 52, 60);
pub const TEXT: Color32 = rgb(244, 245, 247);
pub const SOFT: Color32 = rgb(173, 181, 194);
pub const PEACH: Color32 = rgb(255, 155, 99);
pub const MINT: Color32 = rgb(97, 219, 186);
pub const GOLD: Color32 = rgb(255, 193, 91);
pub const RED: Color32 = rgb(255, 119, 124);

pub fn fonts(ctx: &Context) {
    let mut defs = FontDefinitions::default();
    let mut bold = defs.families[&FontFamily::Proportional].clone();
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/HelveticaNeue.ttc") {
        let mut medium = FontData::from_owned(bytes);
        medium.index = 1;
        defs.font_data.insert("headline".into(), medium.into());
        bold.insert(0, "headline".into());
    }
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        defs.font_data
            .insert("system".into(), FontData::from_owned(bytes).into());
        defs.families
            .get_mut(&FontFamily::Proportional)
            .unwrap()
            .insert(0, "system".into());
    }
    defs.families
        .insert(FontFamily::Name("strong".into()), bold);
    ctx.set_fonts(defs);
}
pub fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
pub fn box_fill(p: &Painter, r: Rect, radius: u8, color: Color32) {
    p.rect_filled(r, radius, color);
    p.rect_stroke(r, radius, Stroke::new(1., RULE), StrokeKind::Inside);
}
pub fn line(p: &Painter, a: Pos2, b: Pos2, c: Color32) {
    p.line_segment([a, b], Stroke::new(1., c));
}
pub fn strong(s: f32) -> FontId {
    FontId::new(s, FontFamily::Name("strong".into()))
}
pub fn bold(p: &Painter, x: f32, y: f32, t: impl ToString, s: f32, c: Color32) -> Rect {
    p.text(pos2(x, y), Align2::LEFT_CENTER, t, strong(s), c)
}
pub fn label(p: &Painter, x: f32, y: f32, t: impl ToString, s: f32, c: Color32) {
    p.text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        t,
        FontId::proportional(s),
        c,
    );
}
pub fn right(p: &Painter, x: f32, y: f32, t: impl ToString, s: f32, c: Color32) {
    p.text(
        pos2(x, y),
        Align2::RIGHT_CENTER,
        t,
        FontId::proportional(s),
        c,
    );
}
pub fn centered(p: &Painter, at: Pos2, t: impl ToString, s: f32, c: Color32) {
    p.text(at, Align2::CENTER_CENTER, t, FontId::proportional(s), c);
}
pub fn click(ui: &Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> Response {
    let resp = ui
        .interact(r, ui.make_persistent_id(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if resp.has_focus() {
        ui.painter()
            .rect_stroke(r, 7, Stroke::new(1., PEACH), StrokeKind::Inside);
    }
    resp
}
pub fn segment(ui: &Ui, r: Rect, id: &str, labels: &[&str], active: usize) -> usize {
    segment_with_badges(ui, r, id, labels, active, &[])
}

fn badge_text(count: usize) -> Option<String> {
    match count {
        0 => None,
        1..=99 => Some(count.to_string()),
        _ => Some("99+".into()),
    }
}

pub fn segment_with_badges(
    ui: &Ui,
    r: Rect,
    id: &str,
    labels: &[&str],
    active: usize,
    badges: &[(usize, usize)],
) -> usize {
    let p = ui.painter();
    p.rect_filled(r, 9, BG);
    let mut value = active;
    let w = (r.width() - 6.) / labels.len() as f32;
    for (i, name) in labels.iter().enumerate() {
        let a = area(
            r.left() + 3. + i as f32 * w,
            r.top() + 3.,
            w,
            r.height() - 6.,
        );
        let resp = click(ui, a, (id, i));
        let count = badges
            .iter()
            .find(|(index, _)| *index == i)
            .map(|&(_, n)| n);
        resp.widget_info(|| {
            let accessible = count.map_or_else(|| name.to_string(), |n| format!("{name}, {n}"));
            WidgetInfo::selected(Role::Button, true, active == i, accessible)
        });
        if resp.clicked() {
            value = i;
        }
        if i == active || resp.hovered() {
            p.rect_filled(a, 7, if i == active { rgb(53, 58, 68) } else { HOVER });
        }
        let color = if i == active || resp.hovered() {
            TEXT
        } else {
            SOFT
        };
        if let Some(digits) = count.and_then(badge_text) {
            let width = match digits.len() {
                1 => 17.,
                2 => 22.,
                _ => 28.,
            };
            let gap = 6.;
            let caption = p.layout_no_wrap(name.to_string(), FontId::proportional(13.), color);
            let start = a.center().x - (caption.size().x + gap + width) * 0.5;
            let center = pos2(start + caption.size().x + gap + width * 0.5, a.center().y);
            p.galley(
                pos2(start, a.center().y - caption.size().y * 0.5),
                caption,
                color,
            );
            let pill = Rect::from_center_size(center, vec2(width, 17.));
            let ink = if badges.len() == 1 || active == i {
                p.rect_filled(pill.expand(1.5), 10, GOLD.gamma_multiply(0.12));
                p.rect_filled(pill, 9, rgb(255, 181, 86));
                rgb(51, 30, 8)
            } else {
                p.rect_filled(pill, 9, rgb(48, 53, 63));
                TEXT
            };
            p.text(center, Align2::CENTER_CENTER, digits, strong(11.5), ink);
        } else {
            centered(p, a.center(), name, 13., color);
        }
    }
    value
}
pub fn glyph(p: &Painter, at: Pos2, kind: usize, c: Color32) {
    let s = Stroke::new(1.6, c);
    let path = |points: &[(f32, f32)]| {
        p.add(Shape::line(
            points.iter().map(|&(x, y)| at + vec2(x, y)).collect(),
            s,
        ));
    };
    match kind {
        0 => {
            for x in [-7., 1.5] {
                for y in [-7., 1.5] {
                    p.rect_stroke(
                        Rect::from_min_size(at + vec2(x, y), Vec2::splat(5.5)),
                        1,
                        s,
                        StrokeKind::Middle,
                    );
                }
            }
        }
        1 => {
            p.circle_stroke(at, 7.3, s);
            path(&[(0., -4.5), (0., 0.), (3., 2.)]);
        }
        2 => {
            for (x, y) in [(-6., 1.), (0., -6.), (6., -2.)] {
                path(&[(x, y), (x, 7.)]);
            }
        }
        3 => {
            for k in [-1., 1.] {
                let points = (0..=20)
                    .map(|i| at + Vec2::angled(i as f32 * 0.13 + 0.26) * 7. * k)
                    .collect();
                p.add(Shape::line(points, s));
                path(&[(-7. * k, 5.5 * k), (-7. * k, 1.5 * k), (-3. * k, 1.5 * k)]);
            }
        }
        4 => path(&[(-2., -4.5), (2.5, 0.), (-2., 4.5)]),
        5 => {
            p.circle_stroke(at - vec2(1.5, 1.5), 5.4, s);
            path(&[(2.5, 2.5), (7., 7.)]);
        }
        _ => {
            path(&[(-5., -5.), (5., 5.)]);
            path(&[(-5., 5.), (5., -5.)]);
        }
    }
}

pub fn money(n: f64) -> String {
    let cents = (n.abs() * 100.).round() as u64;
    let digits = (cents / 100).to_string();
    let mut out = String::from(if n < -0.005 { "−$" } else { "$" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out}.{:02}", cents % 100)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn badge_omits_zero_and_fits_large_counts() {
        assert_eq!(badge_text(0), None);
        assert_eq!(badge_text(3).as_deref(), Some("3"));
        assert_eq!(badge_text(12).as_deref(), Some("12"));
        assert_eq!(badge_text(100).as_deref(), Some("99+"));
    }
}
