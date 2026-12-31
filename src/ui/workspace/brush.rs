//! Direct manipulation of an inclusive interval of calendar days.
use super::*;
use history::Usage;

#[derive(Clone, Copy)]
enum Gesture {
    Plot(usize),
    New(usize),
    Start(f32),
    End(f32),
    Move(f32),
}
#[derive(Clone, Copy)]
struct Drag {
    gesture: Gesture,
    original: Span,
    selected: Span,
}
impl Drag {
    fn update(&mut self, day: usize, last: usize) {
        let old = self.original;
        self.selected = match self.gesture {
            Gesture::Plot(anchor) | Gesture::New(anchor) => Span {
                start: day.min(anchor),
                end: day.max(anchor),
            },
            Gesture::Start(_) => Span {
                start: day.min(old.end),
                ..old
            },
            Gesture::End(_) => Span {
                end: day.max(old.start),
                ..old
            },
            Gesture::Move(_) => {
                let start = day.min(last + 1 - old.len());
                Span {
                    start,
                    end: start + old.len() - 1,
                }
            }
        }
    }
}
#[derive(Default)]
pub struct Brush {
    pub period: Period,
    drag: Option<Drag>,
    previous: Period,
    cursor: Option<usize>,
}
impl Brush {
    pub fn cancel(&mut self) {
        self.drag = None;
    }
    pub fn active(&self) -> bool {
        self.drag.is_some()
    }
    pub fn preview(&self, h: &History) -> Period {
        self.drag.map_or(self.period, |d| {
            Period::Custom(h.date(d.selected.start), h.date(d.selected.end))
        })
    }
    pub fn presets(&mut self, ui: &Ui, r: Rect) {
        let active = match self.period {
            Period::Week => 0,
            Period::Fortnight => 1,
            Period::All => 2,
            Period::Custom(..) => 3,
        };
        let choice = segment(ui, r, "range", &["7 days", "14 days", "All time"], active);
        if choice != active {
            self.period = [Period::Week, Period::Fortnight, Period::All][choice];
            self.cancel();
            ui.ctx().request_repaint();
        }
    }
    pub fn restore(&mut self) {
        if self.drag.is_some() {
            self.cancel()
        } else if matches!(self.period, Period::Custom(..)) {
            self.period = self.previous;
        }
    }
    fn finish(&mut self, h: &History) {
        if let Some(d) = self.drag.take() {
            if !matches!(self.period, Period::Custom(..)) {
                self.previous = self.period;
            }
            self.period = Period::Custom(h.date(d.selected.start), h.date(d.selected.end));
        }
    }
    pub fn interact(&mut self, ui: &Ui, h: &History, graph: Rect, nav: Rect) -> Option<Pos2> {
        let full = h.span(Period::All);
        let visible = h.span(self.period);
        let plot = ui
            .interact(
                graph.expand(4.),
                ui.make_persistent_id("plot"),
                Sense::click_and_drag(),
            )
            .on_hover_cursor(CursorIcon::Crosshair);
        let rail = ui.interact(
            nav.expand2(vec2(23., 5.)),
            ui.make_persistent_id("rail"),
            Sense::click_and_drag(),
        );
        plot.widget_info(|| {
            WidgetInfo::labeled(
                Role::Slider,
                true,
                "Inspect daily usage with left and right arrows",
            )
        });
        rail.widget_info(|| {
            WidgetInfo::labeled(
                Role::Slider,
                true,
                format!("Date range, {}", h.caption(self.period)),
            )
        });
        if !plot.has_focus() {
            self.cursor = None;
        }
        for response in [&plot, &rail] {
            if !response.has_focus() || self.drag.is_some() {
                continue;
            }
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    response.id,
                    EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
            ui.painter().rect_stroke(
                response.rect,
                5,
                Stroke::new(1.5, palette().peach),
                StrokeKind::Outside,
            );
            if let Some((delta, resize)) = ui.input_mut(|i| {
                for (key, d) in [(Key::ArrowLeft, -1isize), (Key::ArrowRight, 1)] {
                    if i.consume_key(Modifiers::SHIFT, key) {
                        return Some((d, true));
                    }
                    if i.consume_key(Modifiers::NONE, key) {
                        return Some((d, false));
                    }
                }
                None
            }) {
                if response.id == plot.id {
                    self.cursor = Some(
                        self.cursor
                            .unwrap_or(visible.end)
                            .saturating_add_signed(delta)
                            .clamp(visible.start, visible.end),
                    );
                } else {
                    let selection = step_range(visible, full.end, delta, resize);
                    if selection != visible {
                        if !matches!(self.period, Period::Custom(..)) {
                            self.previous = self.period;
                        }
                        self.period =
                            Period::Custom(h.date(selection.start), h.date(selection.end));
                    }
                }
                ui.ctx().request_repaint();
            }
        }
        let (left, right) = handles(nav, full, visible);
        let mode = |x: f32| {
            if x >= left && x <= right && visible != full {
                Gesture::Move(x)
            } else if (x - (left - 4.)).abs() < 7. {
                Gesture::Start(x)
            } else if (x - (right + 4.)).abs() < 7. {
                Gesture::End(x)
            } else {
                Gesture::New(day_at(nav, full, x))
            }
        };
        if let Some(pos) = rail.hover_pos() {
            ui.ctx().set_cursor_icon(match mode(pos.x) {
                Gesture::Move(_) => CursorIcon::Grab,
                Gesture::Start(_) | Gesture::End(_) => CursorIcon::ResizeHorizontal,
                _ => CursorIcon::Crosshair,
            });
        }
        if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
            let gesture = if plot.drag_started() {
                Some(Gesture::Plot(day_at(graph, visible, origin.x)))
            } else if rail.drag_started() {
                Some(mode(origin.x))
            } else {
                None
            };
            if let Some(gesture) = gesture {
                self.drag = Some(Drag {
                    gesture,
                    original: visible,
                    selected: visible,
                });
            }
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.restore();
            ui.ctx().request_repaint();
            return None;
        }
        if let Some(drag) = self.drag.as_mut() {
            if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
                let shifted = |i, origin| day_at(nav, full, x_at(nav, full, i) + (pos.x - origin));
                let day = match drag.gesture {
                    Gesture::Plot(_) => day_at(graph, visible, pos.x),
                    Gesture::New(_) => day_at(nav, full, pos.x),
                    Gesture::Move(x) | Gesture::Start(x) => shifted(drag.original.start, x),
                    Gesture::End(x) => shifted(drag.original.end, x),
                };
                drag.update(day, full.end);
            }
            if plot.drag_stopped()
                || rail.drag_stopped()
                || ui.input(|i| i.pointer.primary_released())
            {
                self.finish(h);
                ui.ctx().request_repaint();
            } else if !ui.input(|i| i.pointer.primary_down()) {
                self.cancel();
            }
            return None;
        }
        if ui.input(|i| i.pointer.is_moving()) {
            self.cursor = None;
        }
        self.cursor
            .map(|day| {
                pos2(
                    x_at(graph, visible, day.clamp(visible.start, visible.end)),
                    graph.center().y,
                )
            })
            .or_else(|| plot.hover_pos())
    }
    pub fn shade(&self, p: &Painter, graph: Rect, visible: Span, color: Color32) {
        let Some(Drag {
            gesture: Gesture::Plot(_),
            selected,
            ..
        }) = self.drag
        else {
            return;
        };
        let l = x_at(graph, visible, selected.start);
        let r = x_at(graph, visible, selected.end);
        for (a, b) in [(graph.left(), l), (r, graph.right())] {
            p.rect_filled(
                area(a, graph.top(), b - a, graph.height()),
                0,
                palette().panel.gamma_multiply(0.7),
            );
        }
        p.rect_filled(
            area(l, graph.top(), (r - l).max(1.), graph.height()),
            0,
            color.gamma_multiply(0.16),
        );
        for x in [l, r] {
            line(p, pos2(x, graph.top()), pos2(x, graph.bottom()), color);
            p.circle_filled(pos2(x, graph.top()), 3., color);
        }
    }
    pub fn navigator(
        &self,
        p: &Painter,
        nav: Rect,
        h: &History,
        daily: &[Usage],
        values: impl Fn(&Usage) -> f64,
        color: Color32,
    ) {
        let full = h.span(Period::All);
        let selected = h.span(self.preview(h));
        let (left, right) = handles(nav, full, selected);
        let peak = daily.iter().map(&values).fold(1., f64::max);
        p.rect_filled(nav.expand2(vec2(0., 3.)), 5, palette().bg);
        let path: Vec<_> = daily
            .iter()
            .enumerate()
            .map(|(i, v)| {
                pos2(
                    x_at(nav, full, i),
                    nav.bottom() - nav.height() * (values(v) / peak) as f32,
                )
            })
            .collect();
        p.add(Shape::line(path, Stroke::new(1.25, rgb(127, 140, 161))));
        let window = area(
            left,
            nav.top() - 3.,
            (right - left).max(1.),
            nav.height() + 6.,
        );
        p.rect_filled(window, 2, color.gamma_multiply(0.15));
        p.rect_stroke(window, 2, Stroke::new(1., color), StrokeKind::Inside);
        for x in [left - 4., right + 4.] {
            p.rect_filled(
                area(x - 4., nav.top() - 3., 8., nav.height() + 6.),
                3,
                color,
            );
            line(
                p,
                pos2(x, nav.center().y - 4.),
                pos2(x, nav.center().y + 4.),
                palette().bg,
            );
        }
    }
}

fn step_range(span: Span, last: usize, delta: isize, resize: bool) -> Span {
    if resize {
        Span {
            end: span
                .end
                .saturating_add_signed(delta)
                .clamp(span.start, last),
            ..span
        }
    } else {
        let start = span
            .start
            .saturating_add_signed(delta)
            .min(last + 1 - span.len());
        Span {
            start,
            end: start + span.len() - 1,
        }
    }
}

pub fn day_at(r: Rect, span: Span, x: f32) -> usize {
    span.start
        + (((x - r.left()) / r.width()).clamp(0., 1.) * (span.len() - 1) as f32).round() as usize
}
pub fn x_at(r: Rect, span: Span, day: usize) -> f32 {
    if span.len() == 1 {
        return r.center().x;
    }
    r.left() + r.width() * (day - span.start) as f32 / (span.len() - 1) as f32
}

// Leave room to grab and pan even a single day on a multi-year timeline.
fn handles(nav: Rect, full: Span, selected: Span) -> (f32, f32) {
    let left = x_at(nav, full, selected.start);
    let right = x_at(nav, full, selected.end);
    let pad = (22. - (right - left)).max(0.) * 0.5;
    (left - pad, right + pad)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn click_inspects_reverse_drag_zooms_and_reset_restores() {
        let ctx = Context::default();
        let mut brush = Brush::default();
        let mut combined = history::Series::default();
        combined.daily.resize(14, Usage::default());
        let h = History {
            first: Local::now().date_naive(),
            local_host: "local".into(),
            host_filter: None,
            hosts: vec![],
            all_hosts: history::Series::default(),
            combined,
            providers: vec![],
        };
        let plot = area(50., 50., 600., 120.);
        let rail = area(50., 200., 600., 16.);
        let frame = |brush: &mut Brush, events| {
            let mut out = ctx.run_ui(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    brush.interact(ui, &h, plot, rail);
                },
            );
            out.textures_delta.clear();
        };
        let a = pos2(550., 100.);
        let b = pos2(150., 100.);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        frame(&mut brush, vec![Event::PointerMoved(a)]);
        frame(&mut brush, vec![button(a, true)]);
        frame(&mut brush, vec![button(a, false)]);
        assert_eq!(brush.period, Period::Week);
        frame(&mut brush, vec![button(a, true)]);
        frame(&mut brush, vec![Event::PointerMoved(b)]);
        assert_eq!(brush.preview(&h), Period::Custom(h.date(8), h.date(12)));
        frame(&mut brush, vec![button(b, false)]);
        assert_eq!(brush.period, Period::Custom(h.date(8), h.date(12)));
        brush.restore();
        assert_eq!(brush.period, Period::Week);
    }
    #[test]
    fn keyboard_pan_and_resize_stay_inside_history() {
        let week = Span { start: 7, end: 13 };
        assert_eq!(step_range(week, 13, 1, false), week);
        assert_eq!(step_range(week, 13, -1, false), Span { start: 6, end: 12 });
        assert_eq!(step_range(week, 13, -1, true), Span { start: 7, end: 12 });
        assert_eq!(step_range(week, 13, -10, true), Span { start: 7, end: 7 });
    }
    #[test]
    fn pan_clamps_and_single_days_remain_grabbable() {
        let mut d = Drag {
            gesture: Gesture::Move(0.),
            original: Span { start: 1, end: 4 },
            selected: Span { start: 1, end: 4 },
        };
        d.update(12, 13);
        assert_eq!(d.selected, Span { start: 10, end: 13 });
        let (l, r) = handles(
            area(0., 0., 445., 16.),
            Span { start: 0, end: 600 },
            Span { start: 22, end: 22 },
        );
        assert!(r - l >= 11.99);
    }
}
