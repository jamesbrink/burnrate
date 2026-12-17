use egui::*;
pub const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub bar: Color32,
    pub panel: Color32,
    pub hover: Color32,
    pub rule: Color32,
    pub text: Color32,
    pub soft: Color32,
    pub peach: Color32,
    pub mint: Color32,
    pub gold: Color32,
    pub red: Color32,
    pub selected: Color32,
    pub control: Color32,
}
const DARK: Palette = Palette {
    bg: rgb(16, 18, 22),
    bar: rgb(21, 23, 28),
    panel: rgb(26, 29, 35),
    hover: rgb(39, 43, 51),
    rule: rgb(48, 52, 60),
    text: rgb(244, 245, 247),
    soft: rgb(173, 181, 194),
    peach: rgb(255, 155, 99),
    mint: rgb(97, 219, 186),
    gold: rgb(255, 193, 91),
    red: rgb(255, 119, 124),
    selected: rgb(61, 43, 36),
    control: rgb(53, 58, 68),
};
const LIGHT: Palette = Palette {
    bg: rgb(240, 242, 246),
    bar: rgb(250, 251, 253),
    panel: Color32::WHITE,
    hover: rgb(231, 235, 242),
    rule: rgb(210, 217, 228),
    text: rgb(27, 32, 43),
    soft: rgb(83, 95, 113),
    peach: rgb(175, 65, 10),
    mint: rgb(0, 115, 90),
    gold: rgb(153, 88, 0),
    red: rgb(180, 34, 59),
    selected: rgb(255, 232, 215),
    control: rgb(213, 220, 231),
};

// Immediate-mode painting and all child viewports share one UI thread.
thread_local! {static COLORS:std::cell::Cell<Palette>=const{std::cell::Cell::new(DARK)};}
pub fn palette() -> Palette {
    COLORS.get()
}
pub fn use_dark(dark: bool) {
    COLORS.set(if dark { DARK } else { LIGHT });
}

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
    p.rect_stroke(
        r,
        radius,
        Stroke::new(1., palette().rule),
        StrokeKind::Inside,
    );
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
pub fn focus_row(ui: &Ui, resp: &Response) {
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(
            resp.rect,
            8,
            Stroke::new(2., palette().peach),
            StrokeKind::Outside,
        );
    }
}
pub fn click(ui: &Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> Response {
    let resp = ui
        .interact(r, ui.make_persistent_id(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if resp.has_focus() {
        ui.painter().rect_stroke(
            r.expand(1.),
            8,
            Stroke::new(2., palette().peach),
            StrokeKind::Outside,
        );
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
    p.rect_filled(r, 9, palette().bg);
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
            p.rect_filled(
                a,
                7,
                if i == active {
                    palette().control
                } else {
                    palette().hover
                },
            );
        }
        let color = if i == active || resp.hovered() {
            palette().text
        } else {
            palette().soft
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
                p.rect_filled(pill.expand(1.5), 10, palette().gold.gamma_multiply(0.12));
                p.rect_filled(pill, 9, rgb(255, 181, 86));
                rgb(51, 30, 8)
            } else {
                p.rect_filled(pill, 9, palette().control);
                palette().text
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
        7 => {
            p.circle_stroke(at - vec2(0., 3.5), 3.4, s);
            path(&[
                (-7., 7.),
                (-6., 4.),
                (-3., 2.),
                (3., 2.),
                (6., 4.),
                (7., 7.),
            ]);
        }
        8 => {
            for (y, x) in [(-5., 3.), (0., -3.), (5., 2.)] {
                path(&[(-7., y), (x - 2., y)]);
                path(&[(x + 2., y), (7., y)]);
                p.circle_stroke(at + vec2(x, y), 1.8, s);
            }
        }
        9 => {
            path(&[(-6., 0.), (6., 0.)]);
            path(&[(0., -6.), (0., 6.)]);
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
