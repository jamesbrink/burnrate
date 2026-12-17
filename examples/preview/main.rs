//! Snapshot-based Burnrate design preview. Run with scripts/preview.
mod accounts;
mod breakdown;
mod brush;
mod chart;
mod explore;
mod explore_data;
mod history;
use history::{History, Period, Span};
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
use models::{AccountView, SnapshotStatus, UsageBucketSnapshot as Bucket, UsageSnapshot};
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
    history: Option<History>,
}

fn read<T: serde::de::DeserializeOwned>(args: &[&str]) -> anyhow::Result<T> {
    // The standard CLI creates the config database on a first launch. A
    // preview should only run against an existing, current installation.
    let dir = std::env::var_os("BURNRATE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            dirs::data_local_dir()
                .or_else(dirs::config_local_dir)
                .map(|d| d.join("burnrate"))
        })
        .ok_or_else(|| anyhow::anyhow!("Missing config directory"))?;
    let db = rusqlite::Connection::open_with_flags(
        dir.join("burnrate.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    anyhow::ensure!(version == 7, "Preview requires the current database schema");
    drop(db);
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

#[derive(Deserialize)]
struct Refresh {
    snapshots: Vec<UsageSnapshot>,
}

enum Update {
    Quota(String, Option<Box<UsageSnapshot>>),
    Accounts(Snapshot),
    History(Option<Box<History>>),
}

#[derive(Default)]
struct Preview {
    dropdown: dropdown::Dropdown,
    sort: Option<(usize, bool)>,
    page: usize,
    breakdown_tab: usize,
    details: breakdown::Details,
    filter: usize,
    query: String,
    detail: Option<usize>,
    brush: brush::Brush,
    sessions: bool,
    source: Option<usize>,
    data: Option<Data>,
    pending: Option<mpsc::Receiver<Update>>,
    failed: bool,
    quota_error: Option<String>,
    #[cfg(target_os = "macos")]
    opaque: bool,
}

const TITLE: &str = "Burnrate   ·   Design Preview";

fn logo(ui: &Ui, center: Pos2, size: f32) {
    let id = Id::unique("preview-icon");
    let icon = ui
        .ctx()
        .data(|d| d.get_temp::<TextureHandle>(id))
        .unwrap_or_else(|| {
            let img = image::load_from_memory(include_bytes!("../../icons/128x128.png"))
                .unwrap()
                .to_rgba8();
            let tex = ui.ctx().load_texture(
                "Burnrate",
                ColorImage::from_rgba_unmultiplied([128, 128], &img),
                TextureOptions::LINEAR,
            );
            ui.ctx().data_mut(|d| d.insert_temp(id, tex.clone()));
            tex
        });
    ui.painter().image(
        icon.id(),
        Rect::from_center_size(center, Vec2::splat(size)),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}

impl Preview {
    fn refresh_quota(&mut self, ctx: &Context, e: &Entry) {
        if self.pending.is_some()
            || !e.account.enabled
            || e.category() != 1
            || e.account.provider.is_billable()
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.quota_error = None;
        let id = e.account.id.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            // Same account-specific, non-billable path as Burnrate CLI. Never
            // send --force-billable or a reset redemption request.
            let result = read::<Refresh>(&["refresh", &id])
                .ok()
                .and_then(|r| r.snapshots.into_iter().find(|s| s.account_id == id));
            _ = tx.send(Update::Quota(id, result.map(Box::new)));
            ctx.request_repaint();
        });
    }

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
                let history = read::<models::AppSettings>(&["settings", "get"])
                    .ok()
                    .filter(|settings| settings.local_insights)
                    .and_then(|_| history::load().ok());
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
        logo(ui, pos2(44., y), 43.);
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
            resp.widget_info(|| WidgetInfo::selected(Role::Button, true, active, label));
            let color = if active { PEACH } else { SOFT };
            if active || resp.hovered() {
                p.rect_filled(tab, 9, if active { rgb(61, 43, 36) } else { HOVER });
            }
            glyph(p, pos2(x + 23., y), i, color);
            bold(p, x + 40., y, label, 14., color);
            x += width + 5.;
        }

        let stamp = if self.pending.is_some() {
            "Reading cache…".into()
        } else if self.failed {
            "Reload failed".into()
        } else if let Some(d) = &self.data {
            format!(
                "Cache read   {}",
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
            .on_hover_text("Reload cached accounts and update local history with Scriber.");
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
                Ok(Update::Quota(id, snapshot)) => {
                    if let Some(s) = snapshot
                        && let Some(entry) = self.data.as_mut().and_then(|d| {
                            d.status
                                .accounts
                                .iter_mut()
                                .find(|e| e.account.id == id && e.account.provider == s.provider)
                        })
                    {
                        entry.snapshot = Some(*s);
                    } else {
                        self.quota_error = Some(id);
                    }
                    self.pending = None;
                }
                Ok(Update::Accounts(status)) => {
                    self.quota_error = None;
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
                    self.details.invalidate();
                    self.brush.cancel();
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
        #[cfg(target_os = "macos")]
        if !self.opaque {
            self.opaque = tray::configure_macos_window_opaque(TITLE);
        }
        self.show_dropdown(&ctx);
        if self.dropdown.hidden {
            return;
        }
        let r = ui.max_rect();
        // Window size limits are in OS points. Constrain keyboard zoom to the
        // same minimum layout size, including after resizing a zoomed window.
        let fit = (r.width() / 960.).min(r.height() / 650.);
        if fit < 0.999 && ctx.zoom_factor() > 1. {
            ctx.set_zoom_factor((ctx.zoom_factor() * fit).max(1.));
            return;
        }
        ui.painter().rect_filled(r, 0, BG);
        self.header(ui, area(0., 0., r.width(), 70.));
        let Some(data) = self.data.take() else {
            centered(
                ui.painter(),
                r.center(),
                if self.failed {
                    "No compatible snapshot. Open Burnrate 0.2.10 first, then reload."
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
    let show_dashboard = std::env::args().any(|arg| arg == "--show");
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            // eframe sets the Dock image at runtime, overriding the bundle icon.
            .with_icon(tray::load_window_icon().unwrap_or_default())
            .with_title(TITLE)
            .with_visible(show_dashboard)
            .with_active(show_dashboard)
            .with_transparent(true)
            .with_inner_size([1260., 830.])
            .with_min_inner_size([960., 650.]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Burnrate Preview",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(ThemePreference::Dark);
            fonts(&cc.egui_ctx);
            let mut app = Preview::default();
            tray::set_dock_icon_if_unbundled();
            app.dropdown.install(&cc.egui_ctx);
            app.dropdown.hidden = !show_dashboard && app.dropdown.installed();
            cc.egui_ctx
                .send_viewport_cmd(ViewportCommand::Visible(!app.dropdown.hidden));
            if std::env::args().any(|a| a == "--quick") {
                app.dropdown.toggle(&cc.egui_ctx, None);
            }
            app.reload(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}
