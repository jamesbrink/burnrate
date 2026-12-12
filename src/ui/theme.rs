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
            bg_root: Color32::from_rgb(20, 21, 25),
            bg_sidebar: Color32::from_rgb(26, 28, 33),
            bg_card: Color32::from_rgb(33, 36, 43),
            bg_card_hover: Color32::from_rgb(40, 44, 53),
            bg_elevated: Color32::from_rgb(43, 47, 56),
            bg_segment: Color32::from_rgb(28, 30, 36),
            bg_segment_active: Color32::from_rgb(52, 57, 68),
            track: Color32::from_rgb(52, 57, 68),
            border: Color32::from_rgb(50, 55, 66),
            border_subtle: Color32::from_rgb(42, 46, 55),
            border_strong: Color32::from_rgb(74, 81, 96),
            fg: Color32::from_rgb(242, 244, 248),
            fg_soft: Color32::from_rgb(163, 171, 185),
            fg_faint: Color32::from_rgb(112, 121, 136),
            accent: Color32::from_rgb(10, 132, 255),
            accent_fg: Color32::WHITE,
            accent_soft: Color32::from_rgba_unmultiplied(10, 132, 255, 42),
            ember: Color32::from_rgb(249, 115, 58),
            ok: Color32::from_rgb(52, 211, 153),
            ok_bg: Color32::from_rgba_unmultiplied(52, 211, 153, 28),
            warn: Color32::from_rgb(251, 191, 36),
            warn_bg: Color32::from_rgba_unmultiplied(251, 191, 36, 30),
            crit: Color32::from_rgb(248, 113, 113),
            crit_bg: Color32::from_rgba_unmultiplied(248, 113, 113, 30),
            info: Color32::from_rgb(96, 165, 250),
            info_bg: Color32::from_rgba_unmultiplied(96, 165, 250, 28),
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
            track: Color32::from_rgb(229, 233, 239),
            border: Color32::from_rgb(223, 227, 234),
            border_subtle: Color32::from_rgb(234, 237, 242),
            border_strong: Color32::from_rgb(196, 203, 214),
            fg: Color32::from_rgb(17, 24, 39),
            fg_soft: Color32::from_rgb(76, 86, 102),
            fg_faint: Color32::from_rgb(100, 110, 126),
            accent: Color32::from_rgb(0, 122, 255),
            accent_fg: Color32::WHITE,
            accent_soft: Color32::from_rgba_unmultiplied(0, 122, 255, 26),
            ember: Color32::from_rgb(232, 93, 42),
            ok: Color32::from_rgb(18, 138, 79),
            ok_bg: Color32::from_rgba_unmultiplied(22, 163, 74, 22),
            warn: Color32::from_rgb(180, 105, 0),
            warn_bg: Color32::from_rgba_unmultiplied(234, 154, 12, 26),
            crit: Color32::from_rgb(214, 48, 49),
            crit_bg: Color32::from_rgba_unmultiplied(220, 38, 38, 22),
            info: Color32::from_rgb(0, 112, 243),
            info_bg: Color32::from_rgba_unmultiplied(0, 122, 255, 22),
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
    let sys_theme = match pref {
        ThemePreference::System => SystemTheme::SystemDefault,
        ThemePreference::Light => SystemTheme::Light,
        ThemePreference::Dark => SystemTheme::Dark,
    };
    ctx.send_viewport_cmd(ViewportCommand::SetTheme(sys_theme));
}

pub(crate) fn apply_theme(ctx: &egui::Context, palette: Palette) {
    let mut visuals = if palette.is_dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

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

    visuals.widgets.noninteractive.bg_fill = palette.bg_card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = palette.bg_card;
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

    let mut style = (*ctx.global_style()).clone();
    style.visuals = visuals;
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

    ctx.set_global_style(style);
}
