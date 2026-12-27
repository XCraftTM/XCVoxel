use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{Anchor, App, Hsla, Pixels, Rgba, WindowAppearance, px};
use xcvoxel_core::{RgbaColor, ThemeManifest, UiDensity};

use crate::assets::{MONO_FONT, UI_FONT};

/// Root font size at normal interface size. Every length in the UI derives from it.
const BASE_FONT_SIZE: f32 = 16.0;

/// Resolved GPUI colors for an XCVoxel `.toml` theme manifest.
#[derive(Debug, Clone, Copy)]
pub struct XcPalette {
    pub bg_void: Hsla,
    pub bg_base: Hsla,
    pub bg_surface: Hsla,
    pub bg_elevated: Hsla,
    pub bg_input: Hsla,
    pub border_subtle: Hsla,
    pub border_default: Hsla,
    pub border_strong: Hsla,
    pub accent_aqua: Hsla,
    pub accent_aqua_hover: Hsla,
    pub accent_aqua_soft: Hsla,
    pub status_play: Hsla,
    pub status_play_hover: Hsla,
    pub status_warn: Hsla,
    pub status_danger: Hsla,
    pub status_info: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_on_accent: Hsla,
    pub text_on_play: Hsla,
    pub text_on_danger: Hsla,
    pub text_on_warn: Hsla,
    pub text_on_info: Hsla,
    pub radius_sm: Pixels,
    pub radius_md: Pixels,
    pub radius_lg: Pixels,
}

impl XcPalette {
    pub fn from_manifest(manifest: &ThemeManifest) -> Self {
        let c = &manifest.colors;
        Self {
            bg_void: parse_hsla(&c.bg_void),
            bg_base: parse_hsla(&c.bg_base),
            bg_surface: parse_hsla(&c.bg_surface),
            bg_elevated: parse_hsla(&c.bg_elevated),
            bg_input: parse_hsla(&c.bg_input),
            border_subtle: parse_hsla(&c.border_subtle),
            border_default: parse_hsla(&c.border_default),
            border_strong: parse_hsla(&c.border_strong),
            accent_aqua: parse_hsla(&c.accent_aqua),
            accent_aqua_hover: parse_hsla(&c.accent_aqua_hover),
            accent_aqua_soft: parse_hsla(&c.accent_aqua_soft),
            status_play: parse_hsla(&c.status_play),
            status_play_hover: parse_hsla(&c.status_play_hover),
            status_warn: parse_hsla(&c.status_warn),
            status_danger: parse_hsla(&c.status_danger),
            status_info: parse_hsla(&c.status_info),
            text_primary: parse_hsla(&c.text_primary),
            text_secondary: parse_hsla(&c.text_secondary),
            text_muted: parse_hsla(&c.text_muted),
            text_on_accent: parse_hsla(&c.text_on_accent),
            text_on_play: foreground_for(&c.status_play),
            text_on_danger: foreground_for(&c.status_danger),
            text_on_warn: foreground_for(&c.status_warn),
            text_on_info: foreground_for(&c.status_info),
            radius_sm: px(manifest.shape.radius_sm),
            radius_md: px(manifest.shape.radius_md),
            radius_lg: px(manifest.shape.radius_lg),
        }
    }
}

pub fn parse_hsla(hex: &str) -> Hsla {
    let rgba = RgbaColor::parse_hex(hex).unwrap_or(RgbaColor { r: 0, g: 0xE5, b: 0xFF, a: 0xFF });
    rgba_to_hsla(rgba)
}

fn rgba_to_hsla(rgba: RgbaColor) -> Hsla {
    let [r, g, b, a] = rgba.to_f32_rgba();
    Hsla::from(Rgba { r, g, b, a })
}

/// High-contrast foreground ink for text or icons placed on top of a colored fill.
pub fn foreground_for(hex: &str) -> Hsla {
    let bg = RgbaColor::parse_hex(hex).unwrap_or(RgbaColor { r: 0, g: 0xE5, b: 0xFF, a: 0xFF });
    rgba_to_hsla(bg.best_foreground())
}

/// Format an opaque GPUI color as uppercase `#RRGGBB`.
pub fn hsla_to_hex(color: Hsla) -> String {
    let Rgba { r, g, b, .. } = Rgba::from(color);
    let [r, g, b] = [r, g, b].map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8);
    RgbaColor { r, g, b, a: 0xFF }.to_rgb_hex()
}

/// Apply an XCVoxel theme and interface size to `gpui-component`'s global `Theme`.
pub fn apply_theme(manifest: &ThemeManifest, density: UiDensity, cx: &mut App) -> XcPalette {
    let (mode, appearance) = match manifest.is_dark() {
        true => (ThemeMode::Dark, WindowAppearance::Dark),
        false => (ThemeMode::Light, WindowAppearance::Light),
    };
    let mode_changed =
        Theme::global(cx).mode != mode || Theme::global(cx).font_family.as_ref() != UI_FONT;
    if mode_changed {
        // What the system draws has to fit, such as the buttons of the window on macOS.
        cx.set_window_appearance(Some(appearance));
        Theme::change(mode, None, cx);
    }

    let p = XcPalette::from_manifest(manifest);
    Theme::update(cx, |theme| {
        theme.font_family = UI_FONT.into();
        theme.mono_font_family = MONO_FONT.into();
        theme.font_size = px(BASE_FONT_SIZE * density.scale_factor());
        theme.mono_font_size = px(13.0 * density.scale_factor());
        theme.radius = p.radius_sm;
        theme.radius_lg = p.radius_md;
        // The Play button sits at the top right, so messages appear at the bottom.
        theme.notification.placement = Anchor::BottomRight;

        let colors = &mut theme.colors;
        colors.background = p.bg_base;
        colors.foreground = p.text_primary;
        colors.muted = p.bg_elevated;
        colors.muted_foreground = p.text_muted;
        colors.border = p.border_default;
        colors.input = p.border_strong;
        colors.ring = p.accent_aqua;
        colors.caret = p.accent_aqua;
        colors.selection = p.accent_aqua.alpha(0.28);
        colors.window_border = p.border_default;

        colors.accent = p.bg_input;
        colors.accent_foreground = p.text_primary;

        colors.primary = p.accent_aqua;
        colors.primary_hover = p.accent_aqua_hover;
        colors.primary_active = p.accent_aqua.opacity(0.85);
        colors.primary_foreground = p.text_on_accent;

        colors.secondary = p.bg_elevated;
        colors.secondary_hover = p.bg_input;
        colors.secondary_active = p.bg_input;
        colors.secondary_foreground = p.text_primary;

        colors.button = p.bg_elevated;
        colors.button_hover = p.bg_input;
        colors.button_active = p.bg_input;
        colors.button_foreground = p.text_primary;
        colors.button_secondary = p.bg_elevated;
        colors.button_secondary_hover = p.bg_input;
        colors.button_secondary_active = p.bg_input;
        colors.button_secondary_foreground = p.text_primary;

        colors.button_primary = p.accent_aqua;
        colors.button_primary_hover = p.accent_aqua_hover;
        colors.button_primary_active = p.accent_aqua.opacity(0.85);
        colors.button_primary_foreground = p.text_on_accent;

        colors.button_success = p.status_play;
        colors.button_success_hover = p.status_play_hover;
        colors.button_success_active = p.status_play.opacity(0.85);
        colors.button_success_foreground = p.text_on_play;

        colors.button_danger = p.status_danger.alpha(0.18);
        colors.button_danger_hover = p.status_danger.alpha(0.30);
        colors.button_danger_active = p.status_danger.alpha(0.36);
        colors.button_danger_foreground = p.status_danger;

        colors.danger = p.status_danger;
        colors.danger_hover = p.status_danger;
        colors.danger_active = p.status_danger;
        colors.danger_foreground = p.text_on_danger;
        colors.warning = p.status_warn;
        colors.warning_foreground = p.text_on_warn;
        colors.info = p.status_info;
        colors.info_foreground = p.text_on_info;
        colors.success = p.status_play;
        colors.success_foreground = p.text_on_play;

        colors.popover = p.bg_elevated;
        colors.popover_foreground = p.text_primary;
        colors.overlay = p.bg_void.alpha(0.72);

        colors.title_bar = p.bg_void;
        colors.title_bar_border = p.bg_void;

        colors.list = p.bg_surface;
        colors.list_hover = p.bg_elevated;
        colors.list_active = p.accent_aqua_soft;
        colors.list_active_border = p.accent_aqua;

        colors.tab_bar = p.bg_base;
        colors.tab_bar_segmented = p.bg_void.alpha(0.6);
        colors.tab = p.bg_base.alpha(0.0);
        colors.tab_active = p.bg_input;
        colors.tab_foreground = p.text_secondary;
        colors.tab_active_foreground = p.text_primary;

        colors.switch = p.bg_input;
        colors.switch_thumb = if manifest.is_dark() { p.text_primary } else { p.bg_surface };
        colors.slider_bar = p.accent_aqua;
        colors.slider_thumb = if manifest.is_dark() { p.text_primary } else { p.bg_surface };
        colors.progress_bar = p.accent_aqua;
        colors.skeleton = p.bg_elevated;

        colors.scrollbar = p.bg_base.alpha(0.0);
        colors.scrollbar_thumb = p.border_strong;
        colors.scrollbar_thumb_hover = p.text_muted;

        colors.link = p.accent_aqua;
        colors.link_hover = p.accent_aqua_hover;
        colors.link_active = p.accent_aqua;
    });

    p
}
