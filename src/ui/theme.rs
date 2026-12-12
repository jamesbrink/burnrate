//! Custom Burnrate design system for egui (Obsidian Ember Dark + Clean Slate Light).

use egui::{Color32, CornerRadius, FontId, Margin, Stroke, TextStyle, Visuals};

use crate::models::{ProviderKind, SnapshotStatus, ThemePreference};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Palette {
    pub is_dark: bool,
    pub bg_root: Color32,
    pub bg_sidebar: Color32,
    pub bg_card: Color32,
    pub bg_card_hover: Color32,
    pub bg_elevated: Color32,
    pub track: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub fg: Color32,
    pub fg_soft: Color32,
    pub fg_faint: Color32,
    pub accent: Color32,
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
}

impl Palette {
    pub(crate) fn dark() -> Self {
        Self {
            is_dark: true,
            bg_root: Color32::from_rgb(17, 19, 23),
            bg_sidebar: Color32::from_rgb(22, 24, 30),
            bg_card: Color32::from_rgb(29, 32, 39),
            bg_card_hover: Color32::from_rgb(35, 39, 48),
            bg_elevated: Color32::from_rgb(38, 42, 52),
            track: Color32::from_rgb(47, 52, 62),
            border: Color32::from_rgb(52, 57, 68),
            border_strong: Color32::from_rgb(76, 84, 99),
            fg: Color32::from_rgb(236, 239, 244),
            fg_soft: Color32::from_rgb(164, 173, 186),
            fg_faint: Color32::from_rgb(112, 121, 136),
            accent: Color32::from_rgb(74, 168, 204),
            accent_soft: Color32::from_rgba_unmultiplied(74, 168, 204, 34),
            ember: Color32::from_rgb(240, 123, 63),
            ok: Color32::from_rgb(65, 209, 150),
            ok_bg: Color32::from_rgba_unmultiplied(65, 209, 150, 28),
            warn: Color32::from_rgb(245, 181, 61),
            warn_bg: Color32::from_rgba_unmultiplied(245, 181, 61, 32),
            crit: Color32::from_rgb(255, 107, 102),
            crit_bg: Color32::from_rgba_unmultiplied(255, 107, 102, 30),
            info: Color32::from_rgb(104, 169, 255),
            info_bg: Color32::from_rgba_unmultiplied(104, 169, 255, 28),
        }
    }

    pub(crate) fn light() -> Self {
        Self {
            is_dark: false,
            bg_root: Color32::from_rgb(241, 243, 247),
            bg_sidebar: Color32::from_rgb(233, 236, 242),
            bg_card: Color32::from_rgb(255, 255, 255),
            bg_card_hover: Color32::from_rgb(248, 250, 252),
            bg_elevated: Color32::from_rgb(245, 247, 250),
            track: Color32::from_rgb(225, 230, 237),
            border: Color32::from_rgb(213, 220, 229),
            border_strong: Color32::from_rgb(176, 187, 201),
            fg: Color32::from_rgb(27, 33, 41),
            fg_soft: Color32::from_rgb(89, 100, 114),
            fg_faint: Color32::from_rgb(134, 145, 159),
            accent: Color32::from_rgb(38, 118, 150),
            accent_soft: Color32::from_rgba_unmultiplied(38, 118, 150, 26),
            ember: Color32::from_rgb(217, 94, 38),
            ok: Color32::from_rgb(22, 134, 78),
            ok_bg: Color32::from_rgba_unmultiplied(22, 134, 78, 22),
            warn: Color32::from_rgb(168, 104, 0),
            warn_bg: Color32::from_rgba_unmultiplied(212, 140, 16, 26),
            crit: Color32::from_rgb(196, 54, 47),
            crit_bg: Color32::from_rgba_unmultiplied(196, 54, 47, 22),
            info: Color32::from_rgb(37, 99, 235),
            info_bg: Color32::from_rgba_unmultiplied(37, 99, 235, 22),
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
        ProviderKind::Antigravity => Color32::from_rgb(76, 141, 246),
        ProviderKind::Copilot => Color32::from_rgb(124, 112, 245),
        ProviderKind::Nous => Color32::from_rgb(168, 106, 240),
        ProviderKind::OpenRouter => Color32::from_rgb(138, 99, 246),
        ProviderKind::Runpod => Color32::from_rgb(192, 82, 235),
        ProviderKind::Aws => Color32::from_rgb(245, 158, 11),
        ProviderKind::DeepSeek => Color32::from_rgb(77, 134, 247),
        ProviderKind::AnthropicApi => Color32::from_rgb(224, 132, 92),
        ProviderKind::OpenAiApi => Color32::from_rgb(28, 174, 146),
        ProviderKind::GeminiCli => Color32::from_rgb(66, 165, 245),
        ProviderKind::Pi => Color32::from_rgb(239, 108, 77),
        ProviderKind::Omp => Color32::from_rgb(232, 86, 122),
        ProviderKind::OpenCode => Color32::from_rgb(92, 198, 128),
        ProviderKind::Cline => Color32::from_rgb(86, 182, 194),
        ProviderKind::RooCode => Color32::from_rgb(244, 143, 66),
        ProviderKind::OpenClaw => Color32::from_rgb(229, 98, 92),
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
        Color32::from_rgb(20, 22, 28)
    } else {
        Color32::from_rgb(248, 250, 252)
    };
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.menu_corner_radius = CornerRadius::same(8);

    visuals.selection.bg_fill = palette.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0, palette.accent);

    visuals.widgets.noninteractive.bg_fill = palette.bg_card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = palette.bg_elevated;
    visuals.widgets.inactive.weak_bg_fill = palette.bg_elevated;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);

    visuals.widgets.hovered.bg_fill = palette.bg_card_hover;
    visuals.widgets.hovered.weak_bg_fill = palette.bg_card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);

    visuals.widgets.active.bg_fill = palette.accent_soft;
    visuals.widgets.active.weak_bg_fill = palette.accent_soft;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.fg);
    visuals.widgets.active.corner_radius = CornerRadius::same(7);

    let mut style = (*ctx.global_style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 7.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.window_margin = Margin::same(14);
    style.spacing.indent = 16.0;
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(20.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.5));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(11.5));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(12.0));

    ctx.set_global_style(style);
}
