//! Embedded high-DPI (`64×64`) official brand logos for all 18 providers,
//! lazily uploaded once per `egui::Context` and cached for zero-overhead rendering.

use std::collections::HashMap;

use egui::{
    Align2, Color32, CornerRadius, FontId, Image, Rect, Stroke, TextureHandle, TextureOptions, Ui,
    Vec2,
};

use crate::models::ProviderKind;

use super::theme::provider_accent_for_theme;

#[derive(Clone, Default)]
struct ProviderTextureCache {
    textures: HashMap<ProviderKind, TextureHandle>,
}

pub(crate) fn png_bytes(provider: ProviderKind) -> &'static [u8] {
    match provider {
        ProviderKind::ClaudeCode => include_bytes!("../../icons/providers/claude-code.png"),
        ProviderKind::Codex => include_bytes!("../../icons/providers/codex.png"),
        ProviderKind::Antigravity => include_bytes!("../../icons/providers/antigravity.png"),
        ProviderKind::Copilot => include_bytes!("../../icons/providers/copilot.png"),
        ProviderKind::Nous => include_bytes!("../../icons/providers/nous.png"),
        ProviderKind::OpenRouter => include_bytes!("../../icons/providers/openrouter.png"),
        ProviderKind::Runpod => include_bytes!("../../icons/providers/runpod.png"),
        ProviderKind::Aws => include_bytes!("../../icons/providers/aws.png"),
        ProviderKind::DeepSeek => include_bytes!("../../icons/providers/deepseek.png"),
        ProviderKind::AnthropicApi => include_bytes!("../../icons/providers/anthropic-api.png"),
        ProviderKind::OpenAiApi => include_bytes!("../../icons/providers/openai-api.png"),
        ProviderKind::GeminiCli => include_bytes!("../../icons/providers/gemini-cli.png"),
        ProviderKind::Pi => include_bytes!("../../icons/providers/pi.png"),
        ProviderKind::Omp => include_bytes!("../../icons/providers/omp.png"),
        ProviderKind::OpenCode => include_bytes!("../../icons/providers/opencode.png"),
        ProviderKind::Cline => include_bytes!("../../icons/providers/cline.png"),
        ProviderKind::RooCode => include_bytes!("../../icons/providers/roo-code.png"),
        ProviderKind::OpenClaw => include_bytes!("../../icons/providers/openclaw.png"),
    }
}

/// Full-color official marks are painted untinted; monochrome white-on-alpha
/// marks are tinted with each provider's theme-adjusted brand accent.
pub(crate) fn is_full_color(provider: ProviderKind) -> bool {
    matches!(
        provider,
        ProviderKind::ClaudeCode
            | ProviderKind::Antigravity
            | ProviderKind::DeepSeek
            | ProviderKind::GeminiCli
            | ProviderKind::OpenClaw
    )
}

fn cache_id() -> egui::Id {
    egui::Id::unique("burnrate_provider_icon_cache")
}

fn texture_for(ctx: &egui::Context, provider: ProviderKind) -> Option<TextureHandle> {
    let cache_id = cache_id();
    if let Some(existing) = ctx.data(|d| {
        d.get_temp::<ProviderTextureCache>(cache_id)
            .and_then(|c| c.textures.get(&provider).cloned())
    }) {
        return Some(existing);
    }

    let decoded = image::load_from_memory(png_bytes(provider))
        .ok()?
        .into_rgba8();
    let (w, h) = decoded.dimensions();
    let color_image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &decoded);
    let handle = ctx.load_texture(
        format!("provider_logo_{}", provider.as_str()),
        color_image,
        TextureOptions::LINEAR,
    );

    ctx.data_mut(|d| {
        let cache = d.get_temp_mut_or_default::<ProviderTextureCache>(cache_id);
        cache.textures.insert(provider, handle.clone());
    });
    Some(handle)
}

/// Paints a sleek rounded tile containing the provider's real brand logo at `rect`.
pub(crate) fn paint_provider_badge(
    ui: &mut Ui,
    provider: ProviderKind,
    rect: Rect,
    corner_radius: CornerRadius,
) {
    let is_dark = ui.visuals().dark_mode;
    let accent = provider_accent_for_theme(provider, is_dark);

    let (bg, border) = if is_full_color(provider) {
        if is_dark {
            (
                Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                Color32::from_rgba_unmultiplied(255, 255, 255, 28),
            )
        } else {
            (
                Color32::from_rgb(245, 247, 250),
                Color32::from_rgb(220, 225, 234),
            )
        }
    } else if is_dark {
        (
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 28),
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 72),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 20),
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 64),
        )
    };

    let painter = ui.painter();
    painter.rect_filled(rect, corner_radius, bg);
    painter.rect_stroke(
        rect,
        corner_radius,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );

    if let Some(tex) = texture_for(ui.ctx(), provider) {
        let icon_dim = (rect.width() * 0.66).round().max(12.0);
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_dim));
        let tint = if is_full_color(provider) {
            Color32::WHITE
        } else {
            accent
        };
        Image::new((tex.id(), Vec2::splat(icon_dim)))
            .tint(tint)
            .paint_at(ui, icon_rect);
    } else {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            provider.short_badge(),
            FontId::proportional((rect.width() * 0.34).max(8.5)),
            accent,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_18_provider_logos_decode_to_64x64_rgba() {
        for &provider in ProviderKind::ALL {
            let decoded = image::load_from_memory(png_bytes(provider))
                .unwrap_or_else(|e| panic!("failed to decode logo for {provider:?}: {e}"))
                .into_rgba8();
            assert_eq!(
                decoded.dimensions(),
                (64, 64),
                "expected 64x64 PNG for {provider:?}"
            );
            assert!(
                decoded.pixels().any(|p| p.0[3] > 0),
                "logo PNG for {provider:?} is completely transparent"
            );
        }
    }
}
