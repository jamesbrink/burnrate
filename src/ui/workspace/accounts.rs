use super::*;
use SnapshotStatus::*;
use models::ProviderCategory;

impl Entry {
    pub(super) fn banked(&self) -> Option<u64> {
        self.snapshot.as_ref()?.subscription.as_ref()?.banked_resets
    }
    pub(super) fn plan(&self) -> String {
        use models::{ProviderKind::*, SubscriptionPlan};
        if let Some(s) = self.snapshot.as_ref().and_then(|s| s.subscription.as_ref()) {
            match s.plan {
                SubscriptionPlan::Free => return "Free plan".into(),
                SubscriptionPlan::Unknown
                    if s.plan_label.is_empty() || s.plan_label == "Unknown plan" => {}
                SubscriptionPlan::Unknown => return s.plan_label.clone(),
                _ => return format!("{} subscription", s.plan_label),
            }
        }
        match self.account.provider {
            OpenAiApi | AnthropicApi | DeepSeek | OpenRouter => "API account",
            Aws | Runpod => "Cloud billing",
            Nous => "Credits",
            _ if self.category() == 3 => "Local · API equivalent",
            _ => "Quota · Plan unavailable",
        }
        .into()
    }
    pub(super) fn plan_info(&self) -> String {
        match self.banked() {
            Some(n) => format!(
                "{}  ·  {n} banked reset{}",
                self.plan(),
                if n == 1 { "" } else { "s" }
            ),
            None if self.account.provider == models::ProviderKind::Codex => {
                format!("{}  ·  Banked resets unavailable", self.plan())
            }
            None => self.plan(),
        }
    }
    pub(super) fn accessible_name(&self) -> String {
        let mut text = format!("{}, {}", self.account.label, self.plan_info());
        if !self.account.enabled {
            return format!("{text}, disabled");
        }
        if let Some(s) = self.status() {
            let status_label = if s == Error {
                self.error_subtitle()
            } else {
                s.long_label()
            };
            text.push_str(&format!(", {status_label}"));
        }
        if let Some(b) = self.primary() {
            text.push_str(&format!(", {} {}", b.label, reading(b)));
        }
        text
    }
    pub(super) fn status(&self) -> Option<SnapshotStatus> {
        self.snapshot
            .as_ref()
            .map(|s| s.status)
            .filter(|_| self.account.enabled)
    }
    pub(super) fn buckets(&self) -> &[Bucket] {
        self.snapshot.as_ref().map_or(&[], |s| &s.usage_buckets)
    }
    pub(super) fn priority(&self) -> usize {
        match self.status() {
            Some(Error | Exhausted) => 0,
            Some(Warning | Stale) => 1,
            _ if !self.account.enabled => 3,
            _ => 2,
        }
    }
    pub(super) fn category(&self) -> usize {
        match self.account.provider.category() {
            ProviderCategory::QuotaHarness => 1,
            ProviderCategory::CloudAndApi => 2,
            ProviderCategory::LocalHarness => 3,
        }
    }
    pub(super) fn primary(&self) -> Option<&Bucket> {
        let buckets = self.buckets();
        if self.account.provider == models::ProviderKind::Nous {
            return buckets
                .iter()
                .find(|b| b.id == "total-credits")
                .or_else(|| buckets.iter().find(|b| b.id != "subscription-rollover"));
        }
        if self.category() != 1 {
            return buckets
                .iter()
                .find(|b| matches!(b.status, Warning | Exhausted))
                .or(buckets.first());
        }
        buckets
            .iter()
            .max_by(|a, b| fraction(a).total_cmp(&fraction(b)))
    }
    pub(super) fn notice(&self) -> Option<&'static str> {
        let s = self.snapshot.as_ref()?;
        if s.provider == models::ProviderKind::Aws
            && s.message
                .as_deref()
                .is_some_and(|m| m.contains("partial results"))
        {
            return Some("Partial costs. AWS reached its request cap.");
        }
        match s.status {
            Error
                if s.message
                    .as_deref()
                    .is_some_and(crate::insights::is_newer_scriber_schema) =>
            {
                Some("Update Burnrate — Scriber index schema is newer than this build.")
            }
            Error
                if self.category() == 3
                    || s.message.as_deref().is_some_and(is_local_index_error) =>
            {
                Some("Local index error. Open details in Burnrate.")
            }
            Error => Some("Fetch failed. Check the connection in Burnrate."),
            Stale => Some("This cached reading may be out of date."),
            NotConfigured => Some("Complete setup in Burnrate."),
            _ if s.usage_buckets.is_empty() => Some("No usage figures in this snapshot."),
            _ => None,
        }
    }
    pub(super) fn error_subtitle(&self) -> &'static str {
        let Some(s) = self.snapshot.as_ref() else {
            return "No snapshot";
        };
        if s.status == Error {
            if s.message
                .as_deref()
                .is_some_and(crate::insights::is_newer_scriber_schema)
            {
                return "Update Burnrate · newer index";
            }
            if self.category() == 3 || s.message.as_deref().is_some_and(is_local_index_error) {
                return "Local index error";
            }
        }
        s.status.long_label()
    }
    pub(super) fn badge(&self, ui: &mut Ui, x: f32, y: f32) {
        provider_icons::paint_provider_badge(
            ui,
            self.account.provider,
            area(x, y - 17., 34., 34.),
            9.into(),
        );
    }
}

fn is_local_index_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("local insights worker")
        || lower.contains("local index")
        || lower.contains("premium request scan task failed")
}

pub(super) fn tint(s: Option<SnapshotStatus>) -> Color32 {
    match s {
        Some(Healthy) => palette().mint,
        Some(Warning | Stale) => palette().gold,
        Some(Exhausted | Error) => palette().red,
        _ => palette().soft,
    }
}
fn fraction_or_missing(e: &Entry) -> f64 {
    e.primary()
        .and_then(notifications::bucket_used_pct)
        .unwrap_or(-1.)
}
fn fraction(b: &Bucket) -> f64 {
    notifications::bucket_used_pct(b).unwrap_or_default() / 100.
}
pub(super) fn reading(b: &Bucket) -> String {
    if !b.id.starts_with("aws-")
        && (matches!(
            b.id.as_str(),
            "balance" | "credits" | "subscription-rollover"
        ) || b.id.ends_with("-credits")
            || b.id.starts_with("balance-")
            || b.id.starts_with("granted-")
            || b.id.starts_with("topped-up-"))
    {
        return match b.remaining {
            Some(left) if b.unit == "USD" => format!("{} left", money(left)),
            Some(left) => format!("{left:.2} {} left", b.unit),
            None => "Unknown".to_string(),
        };
    }
    match b.unit.as_str() {
        "%" => format!("{:.0}%", fraction(b) * 100.),
        "USD" => money(b.used),
        "USD/hr" => format!("{}/hr", money(b.used)),
        _ => format!("{} {}", b.used, b.unit),
    }
}
pub(super) fn until(t: DateTime<Utc>) -> String {
    let mins = (t - Utc::now()).num_minutes();
    if mins < 0 {
        "Passed".into()
    } else if mins < 60 {
        format!("{}m", mins.max(1))
    } else if mins < 1440 {
        format!("{}h {}m", mins / 60, mins % 60)
    } else {
        format!("{}d {}h", mins / 1440, mins % 1440 / 60)
    }
}
pub(super) fn meter(p: &Painter, x: f32, y: f32, width: f32, b: &Bucket) {
    let f = fraction(b).clamp(0., 1.) as f32;
    let step = width / 42.;
    for i in 0..42 {
        let rect = area(x + i as f32 * step, y - 5., step - 1.5, 10.);
        p.rect_filled(rect, 1, palette().control);
        let filled = (42. * f - i as f32).clamp(0., 1.);
        if filled > 0. {
            p.rect_filled(
                area(rect.left(), rect.top(), rect.width() * filled, 10.),
                1,
                tint(Some(b.status)),
            );
        }
    }
}
pub(super) fn reason(e: &Entry) -> String {
    if e.status() == Some(Error) {
        let sub = e.error_subtitle();
        if sub != "Error" {
            return sub.into();
        }
    }
    if let Some(note) = e.notice() {
        return note.into();
    }
    if let Some(b) = e.primary() {
        if b.id == "aws-projected"
            && let Some(limit) = b.limit
            && b.used > limit
        {
            return format!("Projected {} over budget", money(b.used - limit));
        }
        if b.id == "credits" && b.remaining == Some(0.) {
            return "No credits remaining".into();
        }
        if b.unit == "%"
            && let Some(left) = b.remaining
        {
            return format!("{} · {:.0}% left", b.label, left);
        }
    }
    e.status().map_or("No snapshot", |s| s.long_label()).into()
}
fn row(ui: &mut Ui, e: &Entry, h: f32) -> (Rect, bool) {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    focus_row(ui, &response);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, e.accessible_name()));
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(r, 7, palette().hover);
    }
    glyph(
        ui.painter(),
        r.right_center() - vec2(16., 0.),
        4,
        palette().soft,
    );
    (r, response.clicked())
}
pub(super) fn scroll(ui: &mut Ui, r: Rect, id: &str, f: impl FnOnce(&mut Ui)) {
    let mut child = ui.new_child(UiBuilder::new().max_rect(r));
    child.spacing_mut().item_spacing.y = 0.;
    ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(&mut child, f);
}
impl Workspace {
    pub(super) fn alerts(&mut self, ui: &mut Ui, r: Rect, entries: &[Entry]) {
        let mut alerts: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.priority() < 2)
            .collect();
        alerts.sort_by_key(|(_, e)| e.priority());
        let p = ui.painter();
        box_fill(p, r, 16, palette().panel);
        let x = r.left() + 22.;
        let y = r.top() + 34.;
        let end = bold(p, x, y, "Needs attention", 16., palette().text).right();
        p.circle_filled(pos2(end + 22., y), 11., palette().gold.gamma_multiply(0.14));
        centered(p, pos2(end + 22., y), alerts.len(), 13., palette().gold);
        if alerts.is_empty() {
            centered(p, r.center(), "No active alerts", 15., palette().soft);
            return;
        }
        let list = Rect::from_min_max(pos2(x - 10., r.top() + 57.), r.max - vec2(12., 12.));
        scroll(ui, list, "alerts", |ui| {
            for (idx, (_, e)) in alerts.iter().enumerate() {
                let (rect, clicked) = row(ui, e, list.height() / 3.);
                if clicked {
                    self.detail = Some(e.account.id.clone());
                }
                let y = rect.center().y;
                e.badge(ui, x, y);
                let p = ui.painter().with_clip_rect(
                    rect.intersect(Rect::from_min_max(rect.min, rect.max - vec2(32., 0.))),
                );
                if idx > 0 {
                    line(&p, pos2(x, rect.top()), rect.right_top(), palette().rule);
                }
                bold(&p, x + 48., y - 10., &e.account.label, 15., palette().text);
                label(&p, x + 48., y + 11., reason(e), 13.5, tint(e.status()));
            }
        });
    }

    pub(super) fn accounts(&mut self, ui: &mut Ui, r: Rect, entries: &[Entry]) {
        let x = r.left();
        let y = r.top() + 28.;
        let p = ui.painter().clone();
        bold(&p, x, y, "Accounts", 20., palette().text);
        let filters = ["All", "Quotas", "Cloud & APIs", "Local"];
        let mut counts = [(0, entries.len()), (1, 0), (2, 0), (3, 0)];
        for entry in entries {
            counts[entry.category()].1 += 1;
        }
        let tabs = area(x + 116., y - 18., 506., 36.);
        self.filter = segment_with_badges(ui, tabs, "filter", &filters, self.filter, &counts);
        let search = area(r.right() - 229., y - 17., 229., 34.);
        box_fill(&p, search, 9, palette().panel);
        glyph(&p, search.left_center() + vec2(18., 0.), 5, palette().soft);
        let resp = ui.put(
            search.shrink2(vec2(33., 6.)),
            TextEdit::singleline(&mut self.query)
                .frame(Frame::NONE)
                .font(FontId::proportional(14.))
                .hint_text(RichText::new("Search accounts").color(palette().soft)),
        );
        if self.detail.is_none() && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            resp.request_focus();
        }
        let end = search.right_center() - vec2(19., 0.);
        if self.query.is_empty() {
            centered(&p, end, "⌘F", 12., palette().soft);
        } else {
            glyph(&p, end, 6, palette().soft);
            if click(ui, Rect::from_center_size(end, Vec2::splat(24.)), "clear").clicked()
                || ui.input(|i| i.key_pressed(Key::Escape)) && self.detail.is_none()
            {
                self.query.clear();
            }
        }
        let table = Rect::from_min_max(pos2(x, y + 35.), r.max);
        box_fill(&p, table, 14, palette().panel);
        let col = |f: f32| x + table.width() * f;
        let hy = table.top() + 21.;
        let columns = [
            (x + 22., "Account"),
            (col(0.24), "Window"),
            (col(0.44), "Usage"),
            (col(0.72), "Resets in"),
            (col(0.85), "Status"),
        ];
        for (i, (left, title)) in columns.into_iter().enumerate() {
            let resp = click(ui, area(left - 4., hy - 16., 98., 32.), ("sort", i));
            if resp.clicked() {
                self.sort = match self.sort {
                    Some((k, false)) if k == i => Some((i, true)),
                    Some((k, true)) if k == i => None,
                    _ => Some((i, false)),
                };
            }
            resp.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("Sort by {title}"))
            });
            let active = self.sort.is_some_and(|(k, _)| k == i);
            let color = if active {
                palette().peach
            } else if resp.hovered() {
                palette().text
            } else {
                palette().soft
            };
            let end = p
                .text(
                    pos2(left, hy),
                    Align2::LEFT_CENTER,
                    title,
                    FontId::proportional(13.),
                    color,
                )
                .right()
                + 12.;
            let dir = if active && self.sort == Some((i, i != 2)) {
                1.
            } else {
                -1.
            };
            for side in [-1., 1.] {
                if !active || dir == side {
                    let offset = if active { 0. } else { side * 3. };
                    let mid = pos2(end, hy + offset + 1.5 * side);
                    for dx in [-3., 3.] {
                        line(&p, mid, mid + vec2(dx, -3. * side), color);
                    }
                }
            }
        }
        line(
            &p,
            pos2(x + 1., hy + 21.),
            pos2(r.right() - 1., hy + 21.),
            palette().rule,
        );
        let list = Rect::from_min_max(pos2(x + 7., hy + 22.), table.max - vec2(7., 7.));
        let query = self.query.trim().to_lowercase();
        let mut rows: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                (self.filter == 0 || self.filter == e.category())
                    && (e.account.label.to_lowercase().contains(&query)
                        || e.account
                            .provider
                            .display_name()
                            .to_lowercase()
                            .contains(&query))
            })
            .collect();
        if let Some((i, reverse)) = self.sort {
            rows.sort_by(|(_, a), (_, b)| {
                let cmp = match i {
                    0 => a
                        .account
                        .label
                        .to_lowercase()
                        .cmp(&b.account.label.to_lowercase()),
                    1 => a
                        .primary()
                        .map(|v| &v.label)
                        .cmp(&b.primary().map(|v| &v.label)),
                    2 => fraction_or_missing(b).total_cmp(&fraction_or_missing(a)),
                    3 => a
                        .primary()
                        .and_then(|v| v.reset_at)
                        .unwrap_or(DateTime::<Utc>::MAX_UTC)
                        .cmp(
                            &b.primary()
                                .and_then(|v| v.reset_at)
                                .unwrap_or(DateTime::<Utc>::MAX_UTC),
                        ),
                    _ => a.priority().cmp(&b.priority()),
                };
                if reverse { cmp.reverse() } else { cmp }
            });
        }
        rows.sort_by_key(|(_, e)| !e.account.enabled);
        if rows.is_empty() {
            centered(
                &p,
                list.center(),
                "No matching accounts",
                15.,
                palette().soft,
            );
        }
        scroll(ui, list, "accounts", |ui| {
            for (idx, (_, e)) in rows.iter().enumerate() {
                let (rect, clicked) = row(
                    ui,
                    e,
                    (list.height() / (list.height() / 60.).round().max(1.)).clamp(52., 68.),
                );
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                if clicked {
                    self.detail = Some(e.account.id.clone());
                }
                let y = rect.center().y;
                e.badge(ui, x + 15., y);
                let p = ui.painter();
                if idx > 0 {
                    line(
                        p,
                        rect.left_top() + vec2(12., 0.),
                        rect.right_top() - vec2(12., 0.),
                        palette().rule,
                    );
                }
                let clip = |left: f32, right: f32| {
                    p.with_clip_rect(area(left, rect.top(), right - left - 9., rect.height()))
                };
                let c = if e.account.enabled {
                    palette().text
                } else {
                    palette().soft
                };
                let name = clip(x, col(0.24));
                bold(&name, x + 61., y - 10., &e.account.label, 15., c);
                label(&name, x + 61., y + 11., e.plan(), 12., palette().soft);
                if let Some(b) = e.primary().filter(|_| e.account.enabled) {
                    let name = match b.id.as_str() {
                        "aws-mtd" => "Month to date",
                        "aws-projected" => "Projected month",
                        "local-mtd" => "Local month to date",
                        _ => &b.label,
                    };
                    let window = clip(col(0.24), col(0.44));
                    if let Some(n) = e.banked() {
                        label(&window, col(0.24), y - 10., name, 14., palette().text);
                        label(
                            &window,
                            col(0.24),
                            y + 11.,
                            format!("{n} banked reset{}", if n == 1 { "" } else { "s" }),
                            12.,
                            if n > 0 {
                                palette().mint
                            } else {
                                palette().soft
                            },
                        );
                    } else {
                        label(&window, col(0.24), y, name, 14., palette().soft);
                    }
                    if b.limit.is_some_and(|l| l > 0.) {
                        meter(p, col(0.44), y, col(0.60) - col(0.44), b);
                        bold(
                            &clip(col(0.60), col(0.72)),
                            col(0.60) + 12.,
                            y,
                            reading(b),
                            14.,
                            tint(Some(b.status)),
                        );
                    } else {
                        label(p, col(0.44), y, reading(b), 14., palette().text);
                    }
                    label(
                        p,
                        col(0.72),
                        y,
                        b.reset_at.map(until).unwrap_or_else(|| "—".into()),
                        14.,
                        palette().text,
                    );
                } else if e.account.enabled
                    && e.status() == Some(Error)
                    && let Some(note) = e.notice()
                {
                    let err_clip = clip(col(0.24), col(0.84));
                    label(&err_clip, col(0.24), y, note, 13., palette().soft);
                }
                let status = e.status().map_or(
                    if e.account.enabled {
                        "No data"
                    } else {
                        "Disabled"
                    },
                    |s| s.long_label(),
                );
                let color = tint(e.status());
                p.circle_filled(pos2(col(0.85) + 3., y), 3.5, color);
                label(p, col(0.85) + 15., y, status, 13.5, color);
            }
        });
    }

    pub(super) fn resets(&mut self, ui: &mut Ui, r: Rect, entries: &[Entry]) {
        let p = ui.painter();
        bold(
            p,
            r.left(),
            r.top() + 20.,
            "Upcoming resets",
            23.,
            palette().text,
        );
        right(
            p,
            r.right(),
            r.top() + 20.,
            "Local time",
            14.,
            palette().soft,
        );
        let now = Utc::now();
        let mut events: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.account.enabled)
            .flat_map(|(i, e)| {
                e.buckets()
                    .iter()
                    .filter_map(move |b| Some((b.reset_at?, i, e, b)))
            })
            .filter(|(time, ..)| *time > now)
            .collect();
        events.sort_by_key(|v| v.0);
        let list = Rect::from_min_max(r.min + vec2(0., 56.), r.max);
        box_fill(p, list, 16, palette().panel);
        if events.is_empty() {
            centered(
                p,
                r.center(),
                "No upcoming resets in this snapshot",
                15.,
                palette().soft,
            );
        }
        scroll(ui, list.shrink(12.), "resets", |ui| {
            let mut prev = None;
            for (time, _, e, b) in events {
                let local = time.with_timezone(&Local);
                let date = local.date_naive();
                if prev != Some(date) {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::hover());
                    bold(
                        ui.painter(),
                        rect.left() + 12.,
                        rect.center().y,
                        date.format("%A, %B %-d"),
                        15.,
                        palette().peach,
                    );
                    prev = Some(date);
                }
                let (rect, clicked) = row(ui, e, 57.);
                if clicked {
                    self.detail = Some(e.account.id.clone())
                }
                let y = rect.center().y;
                let x = |f: f32| rect.left() + rect.width() * f;
                e.badge(ui, x(0.15), y);
                let p = ui.painter();
                line(p, rect.left_bottom(), rect.right_bottom(), palette().rule);
                label(
                    p,
                    x(0.) + 12.,
                    y,
                    local.format("%-I:%M %p"),
                    15.,
                    palette().text,
                );
                bold(
                    &p.with_clip_rect(area(x(0.15), y - 20., rect.width() * 0.24, 40.)),
                    x(0.15) + 48.,
                    y - 9.,
                    &e.account.label,
                    15.,
                    palette().text,
                );
                label(
                    &p.with_clip_rect(area(x(0.15), y, rect.width() * 0.25, 24.)),
                    x(0.15) + 48.,
                    y + 11.,
                    e.plan(),
                    12.,
                    palette().soft,
                );
                let w = if e.banked().is_some() { 0.12 } else { 0.25 };
                label(
                    &p.with_clip_rect(area(x(0.40), y - 12., w * rect.width(), 24.)),
                    x(0.40),
                    y,
                    &b.label,
                    14.,
                    palette().soft,
                );
                if let Some(n) = e.banked() {
                    label(
                        p,
                        x(0.53),
                        y,
                        format!("{n} banked"),
                        13.,
                        if n > 0 {
                            palette().mint
                        } else {
                            palette().soft
                        },
                    );
                }
                bold(p, x(0.66), y, reading(b), 14., tint(Some(b.status)));
                right(
                    p,
                    rect.right() - 46.,
                    y,
                    format!("in {}", until(time)),
                    14.,
                    palette().text,
                );
            }
        });
    }

    pub(super) fn details(&mut self, ui: &Ui, e: &Entry) {
        let result = Modal::new(Id::unique("detail"))
            .frame(
                Frame::NONE
                    .fill(palette().panel)
                    .corner_radius(18)
                    .inner_margin(24)
                    .stroke(Stroke::new(1., palette().rule)),
            )
            .backdrop_color(Color32::from_black_alpha(155))
            .show(ui.ctx(), |ui| {
                ui.set_width(520.);
                let (head, _) = ui.allocate_exact_size(vec2(520., 60.), Sense::hover());
                let x = head.left();
                let y = head.center().y;
                e.badge(ui, x, y);
                let p = ui.painter();
                bold(
                    &p.with_clip_rect(head.shrink2(vec2(40., 0.))),
                    x + 48.,
                    y - 11.,
                    &e.account.label,
                    20.,
                    palette().text,
                );
                let fetched = e
                    .snapshot
                    .as_ref()
                    .map(|s| {
                        format!(
                            "Fetched {}",
                            s.fetched_at
                                .with_timezone(&Local)
                                .format("%b %-d at %-I:%M %p")
                        )
                    })
                    .unwrap_or_else(|| "No cached reading".into());
                label(
                    p,
                    x + 48.,
                    y + 13.,
                    format!("{}   ·   {}", e.account.provider.display_name(), fetched),
                    13.,
                    palette().soft,
                );
                let close = area(head.right() - 32., y - 16., 32., 32.);
                let resp = click(ui, close, "close");
                p.rect_filled(
                    close,
                    8,
                    if resp.hovered() {
                        palette().rule
                    } else {
                        palette().hover
                    },
                );
                glyph(p, close.center(), 6, palette().text);
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    ui.colored_label(
                        if e.banked().is_some_and(|v| v > 0) {
                            palette().mint
                        } else {
                            palette().soft
                        },
                        e.plan_info(),
                    );
                    if e.account.enabled && e.category() == 1 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(!self.busy, Button::new("Refresh quota"))
                                .clicked()
                            {
                                self.action = Some(Action::Fetch(e.account.id.clone()));
                            }
                        });
                    }
                });

                ui.horizontal(|ui| {
                    if ui.button("Full details").clicked() {
                        self.action = Some(Action::Full(e.account.id.clone()));
                    }
                    if ui.button("Edit account").clicked() {
                        self.action = Some(Action::Edit(e.account.id.clone()));
                    }
                });
                if !e.account.enabled {
                    ui.label("This account is disabled.");
                } else if let Some(note) = e.notice() {
                    ui.colored_label(palette().gold, note);
                }
                detail_rows(ui, &e.account.id, head.top(), e.buckets());
                resp.clicked()
            });
        if self.action.is_some() || result.inner || result.should_close() {
            self.detail = None;
        }
    }
}

// Use the viewport, not the previous frame's floating area height. The
// latter can be the height of a different account or the initial sizing pass.
fn detail_rows(ui: &mut Ui, id: &str, top: f32, buckets: &[Bucket]) -> bool {
    const ROW: f32 = 76.;
    const INSET: f32 = 24.;
    const FRAME: f32 = 25.;
    let start = ui.cursor().top();
    let room = (ui.ctx().content_rect().height() - 2. * (INSET + FRAME) - (start - top)).max(ROW);
    let height = buckets.len() as f32 * ROW;
    let render = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        for b in buckets {
            let (r, row_resp) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
            let x = r.left();
            let y = r.top() + 23.;
            let p = ui.painter();
            line(p, r.left_top(), r.right_top(), palette().rule);
            let value = if let Some(l) = b.limit.filter(|v| *v > 0.)
                && b.unit == "USD"
                && b.id != "credits"
            {
                format!("{} / {}", reading(b), money(l))
            } else if b.unit == "%" {
                format!("{} used", reading(b))
            } else {
                reading(b)
            };
            let number = p.layout_no_wrap(value, FontId::proportional(15.), tint(Some(b.status)));
            let left = r.right() - 10. - number.size().x;
            bold(
                &p.with_clip_rect(area(x, r.top(), (left - x - 8.).max(1.), 44.)),
                x,
                y,
                &b.label,
                15.,
                palette().text,
            );
            p.galley(pos2(left, y - number.size().y / 2.), number, palette().text);
            if b.limit.is_some_and(|l| l > 0.) {
                meter(p, x, y + 28., 211., b);
            } else if let Some(subtitle) = b
                .window
                .as_deref()
                .filter(|w| !w.trim().is_empty() && !w.eq_ignore_ascii_case("month-to-date"))
            {
                let reset_reserve = if b.reset_at.is_some() { 155. } else { 0. };
                let sub_max_w = (r.width() - 20. - reset_reserve).max(40.);
                let mut job = egui::text::LayoutJob::simple_singleline(
                    subtitle.to_string(),
                    FontId::proportional(12.5),
                    palette().soft,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(sub_max_w);
                let galley = p.layout_job(job);
                let truncated = galley.text().contains('…');
                p.galley(
                    pos2(x, y + 26. - galley.size().y * 0.5),
                    galley,
                    palette().soft,
                );
                if truncated {
                    row_resp.on_hover_text(format!("{}\n{subtitle}", b.label));
                }
            }
            if let Some(t) = b.reset_at {
                right(
                    p,
                    r.right() - 10.,
                    y + 28.,
                    t.with_timezone(&Local).format("Reset  %b %-d, %-I:%M %p"),
                    13.,
                    palette().soft,
                );
            }
        }
    };
    if height <= room {
        ui.scope(render);
        false
    } else {
        let rect = area(ui.cursor().left(), start, ui.available_width(), room);
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            ScrollArea::vertical()
                .id_salt(("quota-windows", id))
                .auto_shrink([false, false])
                .show(ui, render);
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn balance(id: &str, unit: &str, remaining: Option<f64>) -> Bucket {
        Bucket {
            id: id.into(),
            label: "Balance".into(),
            window: None,
            used: 0.,
            remaining,
            limit: None,
            unit: unit.into(),
            reset_at: None,
            status: Healthy,
        }
    }
    #[test]
    fn account_dialog_grows_to_fit_and_scrolls_only_for_overflow() {
        let ctx = Context::default();
        theme::install_system_fonts(&ctx);
        for (screen, n, overflow) in [
            (650., 1, false),
            (650., 4, false),
            (650., 9, true),
            (1010., 9, false),
            (650., 4, false),
        ] {
            let items = vec![balance("window", "%", Some(12.)); n];
            let mut rect = Rect::NOTHING;
            for _ in 0..4 {
                let mut out = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(area(0., 0., 960., screen)),
                        ..Default::default()
                    },
                    |ui| {
                        let result = Modal::new(Id::unique("dialog"))
                            .frame(Frame::NONE.inner_margin(24))
                            .show(ui.ctx(), |ui| {
                                ui.set_width(520.);
                                let top = ui.cursor().top();
                                ui.add_space(113.);
                                assert_eq!(detail_rows(ui, "test", top, &items), overflow);
                            });
                        rect = result.response.rect;
                    },
                );
                out.textures_delta.clear();
            }
            assert!(
                rect.top() >= 20. && rect.bottom() <= screen - 20.,
                "{rect:?}"
            );
            if !overflow {
                assert!(rect.height() >= n as f32 * 76. + 160., "{rect:?}");
            } else {
                assert!(rect.height() >= screen - 55., "{rect:?}");
            }
        }
    }
    #[test]
    fn balance_is_not_spend() {
        for id in [
            "total-credits",
            "subscription-credits",
            "balance-usd",
            "granted-usd",
            "topped-up-usd",
            "credits",
            "balance",
        ] {
            assert_eq!(reading(&balance(id, "USD", Some(42.5))), "$42.50 left");
        }
        assert_eq!(
            reading(&balance("balance-cny", "CNY", Some(23.))),
            "23.00 CNY left"
        );
        assert_eq!(reading(&balance("credits", "USD", None)), "Unknown");
        assert_eq!(reading(&balance("aws-mtd", "USD", Some(150.))), "$0.00");
    }
    #[test]
    fn percent_and_meter_use_same_numerator() {
        let b = balance("weekly", "%", Some(38.));
        assert_eq!(reading(&b), "62%");
        assert_eq!(fraction(&b), 0.62);
    }

    #[test]
    fn schema_mismatch_and_local_errors_show_actionable_notices() {
        let make = |provider: models::ProviderKind, message: &str| Entry {
            account: models::AccountView {
                id: "a".into(),
                provider,
                label: provider.display_name().into(),
                enabled: true,
                auto_detected: true,
                credential_path: None,
                endpoint_override: None,
                secret_storage: models::SecretStorageMode::Keyring,
                has_secret: false,
                email: None,
                config_dir: None,
                aws_profile: None,
                aws_region: None,
                aws_monthly_budget_usd: None,
                aws_categories: Vec::new(),
                copilot_plan: None,
                copilot_custom_limit: None,
                refresh_policy: models::RefreshPolicy::default(),
                monthly_budget_usd: None,
                notifications: models::AccountNotificationConfig::default(),
                created_at: Utc::now(),
                updated_at: Utc::now(),
            },
            snapshot: Some(models::UsageSnapshot {
                account_id: "a".into(),
                provider,
                label: provider.display_name().into(),
                status: Error,
                email: None,
                subscription: None,
                usage_buckets: Vec::new(),
                quota: None,
                message: Some(message.into()),
                fetched_at: Utc::now(),
            }),
        };

        let newer = make(
            models::ProviderKind::OpenCode,
            "Update Burnrate to read the newer Scriber index (schema v16; this build supports up to v15).",
        );
        assert_eq!(
            newer.notice(),
            Some("Update Burnrate — Scriber index schema is newer than this build.")
        );
        assert_eq!(newer.error_subtitle(), "Update Burnrate · newer index");
        assert_eq!(reason(&newer), "Update Burnrate · newer index");
        assert!(
            newer
                .accessible_name()
                .contains("Update Burnrate · newer index")
        );

        let local_err = make(models::ProviderKind::Pi, "database is locked");
        assert_eq!(
            local_err.notice(),
            Some("Local index error. Open details in Burnrate.")
        );
        assert_eq!(local_err.error_subtitle(), "Local index error");
        assert_eq!(reason(&local_err), "Local index error");

        let copilot_local = make(
            models::ProviderKind::Copilot,
            "local insights worker timed out",
        );
        assert_eq!(
            copilot_local.notice(),
            Some("Local index error. Open details in Burnrate.")
        );
        assert_eq!(copilot_local.error_subtitle(), "Local index error");

        let cloud_err = make(models::ProviderKind::OpenRouter, "HTTP 500");
        assert_eq!(
            cloud_err.notice(),
            Some("Fetch failed. Check the connection in Burnrate.")
        );
        assert_eq!(cloud_err.error_subtitle(), "Error");
    }
}
