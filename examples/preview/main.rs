//! Read-only Burnrate design preview. Run with scripts/preview.
mod accounts;
mod breakdown;
mod chart;
mod dropdown;
#[allow(dead_code)]
#[path = "../../src/models.rs"]
mod models;
#[allow(dead_code)]
#[path = "../../src/notifications.rs"]
mod notifications;
mod paint;
#[path = "../../src/ui/provider_icons.rs"]
mod provider_icons;
#[allow(dead_code)]
#[path = "../../src/ui/theme.rs"]
mod theme;
#[allow(dead_code)]
#[path = "../../src/tray.rs"]
mod tray;

use chrono::{DateTime, Local, Utc};
use egui::*;
use models::{
    AccountView, LocalUsageReport, SnapshotStatus, UsageBucketSnapshot as Bucket, UsageSnapshot,
};
use paint::*;
use serde::Deserialize;
use std::{path::PathBuf, process::Command, sync::mpsc, time::Duration};

#[derive(Deserialize)]
struct Entry {
    account: AccountView,
    snapshot: Option<UsageSnapshot>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    accounts: Vec<Entry>,
    generated_at: DateTime<Utc>,
}

struct Data {
    status: Snapshot,
    history: Option<LocalUsageReport>,
}

fn read<T: serde::de::DeserializeOwned>(args: &[&str]) -> anyhow::Result<T> {
    let path = std::env::current_exe()?;
    let cli = if path.parent().is_some_and(|p| p.ends_with("Contents/MacOS")) {
        path.with_file_name("burnrate")
    } else {
        path.parent()
            .and_then(|p| p.parent())
            .map(PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("Missing build directory"))?
            .join("burnrate")
    };
    let output = Command::new(cli).args(args).arg("--json").output()?;
    anyhow::ensure!(output.status.success(), "Cannot read Burnrate snapshot");
    Ok(serde_json::from_slice(&output.stdout)?)
}

enum Update {
    Accounts(Snapshot),
    History(Option<Box<LocalUsageReport>>),
}

#[derive(Default)]
struct Preview {
    dropdown: dropdown::Dropdown,
    sort: Option<(usize, bool)>,
    page: usize,
    breakdown_tab: usize,
    costs: breakdown::Costs,
    filter: usize,
    query: String,
    detail: Option<usize>,
    fortnight: bool,
    sessions: bool,
    source: Option<usize>,
    data: Option<Data>,
    pending: Option<mpsc::Receiver<Update>>,
    failed: bool,
    icon: Option<TextureHandle>,
}

impl Preview {
    fn reload(&mut self, ctx: &Context) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Ok(status) = read(&["status", "--cached"]) {
                if tx.send(Update::Accounts(status)).is_err() {
                    return;
                }
                ctx.request_repaint();
                let history = read::<LocalUsageReport>(&["insights"])
                    .ok()
                    .filter(|h| h.available);
                _ = tx.send(Update::History(history.map(Box::new)));
            }
            drop(tx);
            ctx.request_repaint();
        });
    }

    fn header(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter();
        let y = r.center().y;
        p.rect_filled(r, 0, BAR);
        line(p, r.left_bottom(), r.right_bottom(), RULE);
        let icon = self.icon.get_or_insert_with(|| {
            let img = image::load_from_memory(include_bytes!("../../icons/128x128.png"))
                .unwrap()
                .to_rgba8();
            ui.ctx().load_texture(
                "Burnrate",
                ColorImage::from_rgba_unmultiplied([128, 128], &img),
                TextureOptions::LINEAR,
            )
        });
        p.image(
            icon.id(),
            Rect::from_center_size(pos2(44., y), Vec2::splat(43.)),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        bold(p, 74., y, "Burnrate", 21., TEXT);
        let mut x = 191.;
        for (i, label) in ["Overview", "Resets", "Insights"].iter().enumerate() {
            let width = [127., 104., 110.][i];
            let tab = area(x, y - 18., width, 36.);
            let resp = click(ui, tab, ("page", i));
            if resp.clicked() {
                self.page = i;
            }
            let active = self.page == i;
            let color = if active { PEACH } else { SOFT };
            if active || resp.hovered() {
                p.rect_filled(tab, 9, if active { rgb(61, 43, 36) } else { HOVER });
            }
            glyph(p, pos2(x + 23., y), i, color);
            bold(p, x + 40., y, label, 14., color);
            x += width + 5.;
        }
        let quick = area(r.right() - 356., y - 17., 110., 34.);
        let resp = click(ui, quick, "quick");
        box_fill(p, quick, 9, if resp.hovered() { HOVER } else { PANEL });
        centered(p, quick.center(), "Quick view  ⌄", 14., TEXT);
        if resp.clicked() {
            self.dropdown.toggle(ui.ctx(), None);
        }
        let stamp = if self.pending.is_some() {
            "Reading cache…".into()
        } else if self.failed {
            "Reload failed".into()
        } else if let Some(d) = &self.data {
            format!(
                "Snapshot   {}",
                d.status
                    .generated_at
                    .with_timezone(&Local)
                    .format("%-I:%M %p")
            )
        } else {
            "No snapshot".into()
        };
        right(p, r.right() - 76., y, stamp, 13., SOFT);
        let refresh = area(r.right() - 62., y - 17., 34., 34.);
        let resp = click(ui, refresh, "reload")
            .on_hover_text("Reload cached accounts and local usage. No provider requests.");
        box_fill(p, refresh, 9, if resp.hovered() { HOVER } else { PANEL });
        glyph(p, refresh.center(), 3, TEXT);
        if resp.clicked() && self.pending.is_none() {
            self.reload(ui.ctx());
        }
    }
}

impl eframe::App for Preview {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        Rgba::TRANSPARENT.to_array()
    }
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.tray_events(ctx);
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Update::Accounts(status)) => {
                    let history = self.data.take().and_then(|d| d.history);
                    self.data = Some(Data { status, history });
                    self.dropdown.expanded = None;
                    ctx.request_repaint_after(Duration::from_millis(100));
                    self.detail = None;
                    self.failed = false;
                }
                Ok(Update::History(history)) => {
                    if let Some(data) = self.data.as_mut() {
                        data.history = history.map(|h| *h);
                    }
                    self.costs = Default::default();
                    self.source = None;
                    self.failed = false;
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(150))
                }
                _ => {
                    self.failed = true;
                    self.pending = None;
                }
            }
        }
    }
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.show_dropdown(&ctx);
        if self.dropdown.hidden {
            return;
        }
        let r = ui.max_rect();
        ui.painter().rect_filled(r, 0, BG);
        self.header(ui, area(0., 0., r.width(), 70.));
        let Some(data) = self.data.take() else {
            centered(
                ui.painter(),
                r.center(),
                if self.failed {
                    "Could not load the snapshot. Run scripts/preview to rebuild."
                } else {
                    "Reading cached usage…"
                },
                16.,
                SOFT,
            );
            return;
        };
        if self.detail.is_none() {
            for (i, key) in [Key::Num1, Key::Num2, Key::Num3].iter().enumerate() {
                if ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, *key)) {
                    self.page = i;
                }
            }
        }
        let w = r.width() - 56.;
        let top = 94.;
        match self.page {
            0 => {
                let h = (r.height() * 0.33).clamp(252., 320.);
                let side = (w * 0.35).clamp(335., 476.);
                self.chart(
                    ui,
                    area(28., top, w - side - 18., h),
                    data.history.as_ref(),
                    None,
                );
                self.alerts(
                    ui,
                    area(r.right() - 28. - side, top, side, h),
                    &data.status.accounts,
                );
                self.accounts(
                    ui,
                    area(28., top + h + 18., w, r.height() - top - h - 40.),
                    &data.status.accounts,
                );
            }
            1 => self.resets(
                ui,
                area(28., top, w, r.height() - top - 24.),
                &data.status.accounts,
            ),
            _ => self.insights(
                ui,
                area(28., top, w, r.height() - top - 24.),
                data.history.as_ref(),
            ),
        }
        if let Some(i) = self.detail {
            self.details(ui, &data.status.accounts[i]);
        }
        self.data = Some(data);
        ctx.request_repaint_after(Duration::from_secs(30));
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Burnrate   ·   Design Preview")
            .with_transparent(true)
            .with_inner_size([1260., 830.])
            .with_min_inner_size([960., 650.]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Burnrate Preview",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(ThemePreference::Dark);
            fonts(&cc.egui_ctx);
            let mut app = Preview::default();
            tray::set_dock_icon_if_unbundled();
            app.dropdown.install(&cc.egui_ctx);
            if std::env::args().any(|a| a == "--quick") {
                app.dropdown.toggle(&cc.egui_ctx, None);
            }
            app.reload(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}
