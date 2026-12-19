//! Modern macOS-native design system for egui (Light & Dark modes + System sync).

use egui::{
    Color32, CornerRadius, FontId, Margin, Shadow, Stroke, SystemTheme, TextStyle, ViewportCommand,
    Visuals,
};

use crate::models::{ProviderKind, SnapshotStatus, ThemePreference};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Palette {
    pub is_dark: bool,
    pub bg_root: Color32,
    pub bg_sidebar: Color32,
    pub bg_card: Color32,
    pub bg_card_hover: Color32,
    pub bg_elevated: Color32,
    pub bg_segment: Color32,
    pub bg_segment_active: Color32,
    pub track: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub border_strong: Color32,
    pub fg: Color32,
    pub fg_soft: Color32,
    pub fg_faint: Color32,
    pub accent: Color32,
    pub accent_btn: Color32,
    pub accent_fg: Color32,
    pub accent_soft: Color32,
    pub ember: Color32,
    pub ok: Color32,
    pub ok_bg: Color32,
    pub warn: Color32,
    pub warn_bg: Color32,
    pub crit: Color32,
    pub crit_bg: Color32,
    pub info: Color32,
    pub info_bg: Color32,
    pub card_shadow: Shadow,
}

impl Palette {
    pub(crate) fn dark() -> Self {
        Self {
            is_dark: true,
            bg_root: Color32::from_rgb(19, 20, 24),
            bg_sidebar: Color32::from_rgb(25, 27, 32),
            bg_card: Color32::from_rgb(32, 35, 42),
            bg_card_hover: Color32::from_rgb(39, 43, 52),
            bg_elevated: Color32::from_rgb(42, 46, 55),
            bg_segment: Color32::from_rgb(27, 29, 35),
            bg_segment_active: Color32::from_rgb(52, 57, 68),
            track: Color32::from_rgb(52, 57, 68),
            border: Color32::from_rgb(52, 57, 69),
            border_subtle: Color32::from_rgb(42, 46, 56),
            border_strong: Color32::from_rgb(76, 84, 99),
            fg: Color32::from_rgb(245, 247, 250),
            fg_soft: Color32::from_rgb(194, 202, 216),
            fg_faint: Color32::from_rgb(164, 173, 188),
            accent: Color32::from_rgb(136, 196, 255),
            accent_btn: Color32::from_rgb(8, 94, 202),
            accent_fg: Color32::WHITE,
            accent_soft: Color32::from_rgba_unmultiplied(96, 172, 255, 26),
            ember: Color32::from_rgb(255, 168, 118),
            ok: Color32::from_rgb(84, 226, 174),
            ok_bg: Color32::from_rgba_unmultiplied(52, 211, 153, 24),
            warn: Color32::from_rgb(255, 208, 86),
            warn_bg: Color32::from_rgba_unmultiplied(251, 196, 56, 26),
            crit: Color32::from_rgb(255, 174, 178),
            crit_bg: Color32::from_rgba_unmultiplied(255, 96, 104, 24),
            info: Color32::from_rgb(98, 214, 240),
            info_bg: Color32::from_rgba_unmultiplied(80, 200, 232, 24),
            card_shadow: Shadow {
                offset: [0, 2],
                blur: 10,
                spread: 0,
                color: Color32::from_black_alpha(64),
            },
        }
    }

    pub(crate) fn light() -> Self {
        Self {
            is_dark: false,
            bg_root: Color32::from_rgb(245, 246, 248),
            bg_sidebar: Color32::from_rgb(236, 238, 243),
            bg_card: Color32::from_rgb(255, 255, 255),
            bg_card_hover: Color32::from_rgb(249, 250, 252),
            bg_elevated: Color32::from_rgb(242, 244, 247),
            bg_segment: Color32::from_rgb(229, 232, 238),
            bg_segment_active: Color32::from_rgb(255, 255, 255),
            track: Color32::from_rgb(214, 220, 230),
            border: Color32::from_rgb(223, 227, 234),
            border_subtle: Color32::from_rgb(234, 237, 242),
            border_strong: Color32::from_rgb(196, 203, 214),
            fg: Color32::from_rgb(15, 23, 42),
            fg_soft: Color32::from_rgb(54, 63, 78),
            fg_faint: Color32::from_rgb(76, 85, 100),
            accent: Color32::from_rgb(0, 78, 184),
            accent_btn: Color32::from_rgb(0, 82, 190),
            accent_fg: Color32::WHITE,
            accent_soft: Color32::from_rgba_unmultiplied(0, 102, 224, 16),
            ember: Color32::from_rgb(164, 44, 8),
            ok: Color32::from_rgb(6, 102, 54),
            ok_bg: Color32::from_rgba_unmultiplied(16, 148, 82, 16),
            warn: Color32::from_rgb(122, 66, 0),
            warn_bg: Color32::from_rgba_unmultiplied(220, 140, 10, 18),
            crit: Color32::from_rgb(168, 18, 26),
            crit_bg: Color32::from_rgba_unmultiplied(214, 38, 42, 16),
            info: Color32::from_rgb(0, 96, 126),
            info_bg: Color32::from_rgba_unmultiplied(0, 128, 164, 16),
            card_shadow: Shadow {
                offset: [0, 1],
                blur: 6,
                spread: 0,
                color: Color32::from_rgba_unmultiplied(15, 23, 42, 14),
            },
        }
    }

    pub(crate) fn status_colors(self, status: SnapshotStatus) -> (Color32, Color32) {
        match status {
            SnapshotStatus::Healthy => (self.ok, self.ok_bg),
            SnapshotStatus::Warning | SnapshotStatus::Stale => (self.warn, self.warn_bg),
            SnapshotStatus::Exhausted | SnapshotStatus::Error => (self.crit, self.crit_bg),
            SnapshotStatus::ManualPending => (self.info, self.info_bg),
            SnapshotStatus::NotConfigured => (self.fg_soft, self.bg_elevated),
        }
    }
}

pub(crate) fn provider_accent(provider: ProviderKind) -> Color32 {
    match provider {
        ProviderKind::ClaudeCode => Color32::from_rgb(217, 119, 87),
        ProviderKind::Codex => Color32::from_rgb(16, 163, 127),
        ProviderKind::Antigravity => Color32::from_rgb(59, 130, 246),
        ProviderKind::Copilot => Color32::from_rgb(109, 98, 238),
        ProviderKind::Nous => Color32::from_rgb(154, 92, 232),
        ProviderKind::OpenRouter => Color32::from_rgb(124, 86, 238),
        ProviderKind::Runpod => Color32::from_rgb(186, 74, 228),
        ProviderKind::Aws => Color32::from_rgb(236, 146, 14),
        ProviderKind::DeepSeek => Color32::from_rgb(64, 126, 245),
        ProviderKind::AnthropicApi => Color32::from_rgb(220, 124, 84),
        ProviderKind::OpenAiApi => Color32::from_rgb(20, 168, 138),
        ProviderKind::GeminiCli => Color32::from_rgb(56, 152, 240),
        ProviderKind::Pi => Color32::from_rgb(235, 98, 68),
        ProviderKind::Omp => Color32::from_rgb(225, 76, 114),
        ProviderKind::OpenCode => Color32::from_rgb(46, 178, 108),
        ProviderKind::Cline => Color32::from_rgb(56, 168, 182),
        ProviderKind::RooCode => Color32::from_rgb(234, 130, 52),
        ProviderKind::OpenClaw => Color32::from_rgb(220, 84, 78),
    }
}

/// Slightly deeper brand tint in Light mode so monochrome provider logos stay
/// crisp and high-contrast on light surfaces.
pub(crate) fn provider_accent_for_theme(provider: ProviderKind, is_dark: bool) -> Color32 {
    let c = provider_accent(provider);
    if is_dark {
        c
    } else {
        Color32::from_rgb(
            (f32::from(c.r()) * 0.78).round() as u8,
            (f32::from(c.g()) * 0.78).round() as u8,
            (f32::from(c.b()) * 0.78).round() as u8,
        )
    }
}

pub(crate) fn resolve_palette(ctx: &egui::Context, pref: ThemePreference) -> Palette {
    let dark = match pref {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => ctx
            .system_theme()
            .map(|t| t == egui::Theme::Dark)
            .unwrap_or(true),
    };
    if dark {
        Palette::dark()
    } else {
        Palette::light()
    }
}

/// Sync native macOS/OS window chrome (titlebar light/dark appearance) with the user's choice.
pub(crate) fn sync_window_theme(ctx: &egui::Context, pref: ThemePreference) {
    ctx.send_viewport_cmd(ViewportCommand::SetTheme(system_theme(pref)));
}

/// Sync native macOS/OS window chrome on a specific child viewport (e.g. native dialogs).
pub(crate) fn sync_viewport_theme(
    ctx: &egui::Context,
    viewport_id: egui::ViewportId,
    pref: ThemePreference,
) {
    ctx.send_viewport_cmd_to(viewport_id, ViewportCommand::SetTheme(system_theme(pref)));
}

fn system_theme(pref: ThemePreference) -> SystemTheme {
    match pref {
        ThemePreference::System => SystemTheme::SystemDefault,
        ThemePreference::Light => SystemTheme::Light,
        ThemePreference::Dark => SystemTheme::Dark,
    }
}

/// Load a font file. Files under `/System/Library/Fonts/` live on macOS's sealed,
/// read-only system volume and cannot change while mapped, so they are mapped
/// into memory as clean shared pages instead of being copied onto the heap
/// (about 12 MB of dirty memory for SF and Helvetica Neue).
fn load_system_font_data(path: &str) -> Option<egui::FontData> {
    #[cfg(target_os = "macos")]
    if path.starts_with("/System/Library/Fonts/")
        && let Some(bytes) = map_read_only(path)
    {
        return Some(egui::FontData::from_static(bytes));
    }
    std::fs::read(path).ok().map(egui::FontData::from_owned)
}

#[cfg(target_os = "macos")]
fn map_read_only(path: &str) -> Option<&'static [u8]> {
    use std::os::fd::AsRawFd;

    let file = std::fs::File::open(path).ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if len == 0 {
        return None;
    }
    // SAFETY: a private, read-only mapping of a file on the sealed system volume.
    // The mapping is intentionally never unmapped, so the slice is valid for the
    // rest of the process; the file descriptor may be closed after mmap.
    unsafe {
        let ptr = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_PRIVATE,
            file.as_raw_fd(),
            0,
        );
        if ptr == libc::MAP_FAILED {
            return None;
        }
        Some(std::slice::from_raw_parts(ptr.cast::<u8>(), len))
    }
}

/// Loads the OS's native UI font (`SF Pro` on macOS, `Inter` / `DejaVu Sans` on
/// Linux) into `egui::FontDefinitions` so Burnrate reads like a native desktop app.
/// Falls back cleanly to egui's bundled font if no system font file is readable.
pub(crate) fn install_system_fonts(ctx: &egui::Context) {
    #[cfg(target_os = "macos")]
    const CANDIDATES: &[&str] = &[
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/SFNSText.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ];
    #[cfg(target_os = "linux")]
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
        "/usr/share/fonts/opentype/inter/Inter-Regular.otf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
    ];
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    const CANDIDATES: &[&str] = &[];

    let mut fonts = egui::FontDefinitions::default();
    for path in CANDIDATES {
        if let Some(data) = load_system_font_data(path) {
            fonts
                .font_data
                .insert("system_ui".to_owned(), std::sync::Arc::new(data));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "system_ui".to_owned());
            break;
        }
    }
    let mut bold = fonts.families[&egui::FontFamily::Proportional].clone();
    if let Some(mut medium) = load_system_font_data("/System/Library/Fonts/HelveticaNeue.ttc") {
        medium.index = 1;
        fonts.font_data.insert("headline".into(), medium.into());
        bold.insert(0, "headline".into());
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("strong".into()), bold);
    ctx.set_fonts(fonts);
}

pub(crate) fn apply_theme(ctx: &egui::Context, palette: Palette) {
    let mut visuals = if palette.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    visuals.override_text_color = Some(palette.fg);
    visuals.panel_fill = palette.bg_root;
    visuals.window_fill = palette.bg_card;
    visuals.faint_bg_color = palette.bg_elevated;
    visuals.extreme_bg_color = if palette.is_dark {
        Color32::from_rgb(24, 26, 32)
    } else {
        Color32::from_rgb(255, 255, 255)
    };
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.window_corner_radius = CornerRadius::same(14);
    visuals.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(if palette.is_dark { 110 } else { 36 }),
    };
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.popup_shadow = visuals.window_shadow;

    visuals.selection.bg_fill = palette.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0, palette.accent);

    visuals.slider_trailing_fill = true;

    visuals.widgets.noninteractive.bg_fill = palette.bg_card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = palette.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = palette.bg_elevated;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = palette.bg_card_hover;
    visuals.widgets.hovered.weak_bg_fill = palette.bg_card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = palette.accent_soft;
    visuals.widgets.active.weak_bg_fill = palette.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    visuals.widgets.open.bg_fill = palette.bg_elevated;
    visuals.widgets.open.weak_bg_fill = palette.bg_elevated;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, palette.border_strong);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.open.corner_radius = CornerRadius::same(8);

    let mut style = (*ctx.global_style()).clone();
    style.visuals = visuals;
    // Prevent I-beam text-selection cursor on ordinary non-editable UI labels.
    style.interaction.selectable_labels = false;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(11.0, 5.5);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.indent = 16.0;
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 6.0;
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(21.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(12.5));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(11.0));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(12.0));

    let target_theme = if palette.is_dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(target_theme);
    ctx.set_style_of(target_theme, style);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_font_files_are_skipped() {
        assert!(load_system_font_data("/System/Library/Fonts/does-not-exist.ttf").is_none());
        assert!(load_system_font_data("/nonexistent/font.ttf").is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn system_fonts_are_mapped_not_copied() {
        let path = "/System/Library/Fonts/Helvetica.ttc";
        if !std::path::Path::new(path).exists() {
            return;
        }
        let mapped = map_read_only(path).expect("system font maps read-only");
        assert_eq!(mapped, std::fs::read(path).unwrap().as_slice());
        assert!(load_system_font_data(path).is_some());
    }

    fn srgb_to_linear(channel: u8) -> f64 {
        let c = f64::from(channel) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn relative_luminance(c: Color32) -> f64 {
        0.2126 * srgb_to_linear(c.r())
            + 0.7152 * srgb_to_linear(c.g())
            + 0.0722 * srgb_to_linear(c.b())
    }

    /// Alpha-composites `fg` (using `egui`'s premultiplied RGBA bytes) over an opaque `bg`.
    fn composite_over(fg: Color32, bg: Color32) -> Color32 {
        let [fr, fg_c, fb, fa] = fg.to_srgba_unmultiplied();
        let alpha = f64::from(fa) / 255.0;
        let inv = 1.0 - alpha;
        let r = (f64::from(fr) * alpha + f64::from(bg.r()) * inv).round() as u8;
        let g = (f64::from(fg_c) * alpha + f64::from(bg.g()) * inv).round() as u8;
        let b = (f64::from(fb) * alpha + f64::from(bg.b()) * inv).round() as u8;
        Color32::from_rgb(r, g, b)
    }

    fn contrast_ratio(fg: Color32, bg: Color32) -> f64 {
        let l1 = relative_luminance(fg);
        let l2 = relative_luminance(bg);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    fn assert_min_contrast(mode: &str, name: &str, fg: Color32, bg: Color32, min_ratio: f64) {
        let ratio = contrast_ratio(fg, bg);
        assert!(
            ratio >= min_ratio,
            "[{mode}] {name} contrast ratio {ratio:.2}:1 is below required {min_ratio:.1}:1 (fg={fg:?}, bg={bg:?})"
        );
    }

    #[test]
    fn dark_and_light_palettes_meet_wcag_aa_contrast() {
        for (mode, p) in [("dark", Palette::dark()), ("light", Palette::light())] {
            let surfaces = [
                ("bg_root", p.bg_root),
                ("bg_sidebar", p.bg_sidebar),
                ("bg_card", p.bg_card),
                ("bg_elevated", p.bg_elevated),
            ];
            let semantic_min = if p.is_dark { 7.0 } else { 5.8 };

            for (sname, surface) in surfaces {
                assert_min_contrast(mode, &format!("fg on {sname}"), p.fg, surface, 10.0);
                assert_min_contrast(
                    mode,
                    &format!("fg_soft on {sname}"),
                    p.fg_soft,
                    surface,
                    7.0,
                );
                assert_min_contrast(
                    mode,
                    &format!("fg_faint on {sname}"),
                    p.fg_faint,
                    surface,
                    5.2,
                );
                for (tname, fg) in [
                    ("accent", p.accent),
                    ("ember", p.ember),
                    ("ok", p.ok),
                    ("warn", p.warn),
                    ("crit", p.crit),
                    ("info", p.info),
                ] {
                    assert_min_contrast(
                        mode,
                        &format!("{tname} on {sname}"),
                        fg,
                        surface,
                        semantic_min,
                    );
                }
            }

            // Primary button text on accent_btn background (strict >= 5.5:1)
            assert_min_contrast(
                mode,
                "accent_fg on accent_btn",
                p.accent_fg,
                p.accent_btn,
                5.5,
            );

            // Alpha-blended pill backgrounds over bg_card and bg_root (WCAG AAA 7.0:1 in dark, >= 6.0:1 in light)
            let pill_min = if p.is_dark { 7.0 } else { 6.0 };
            for (sname, base) in [("bg_card", p.bg_card), ("bg_root", p.bg_root)] {
                assert_min_contrast(
                    mode,
                    &format!("ok on ok_bg/{sname}"),
                    p.ok,
                    composite_over(p.ok_bg, base),
                    pill_min,
                );
                assert_min_contrast(
                    mode,
                    &format!("warn on warn_bg/{sname}"),
                    p.warn,
                    composite_over(p.warn_bg, base),
                    pill_min,
                );
                assert_min_contrast(
                    mode,
                    &format!("crit on crit_bg/{sname}"),
                    p.crit,
                    composite_over(p.crit_bg, base),
                    pill_min,
                );
                assert_min_contrast(
                    mode,
                    &format!("info on info_bg/{sname}"),
                    p.info,
                    composite_over(p.info_bg, base),
                    pill_min,
                );
                assert_min_contrast(
                    mode,
                    &format!("accent on accent_soft/{sname}"),
                    p.accent,
                    composite_over(p.accent_soft, base),
                    pill_min,
                );
            }
        }
    }
}
