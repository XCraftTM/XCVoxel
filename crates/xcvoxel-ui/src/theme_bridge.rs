use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Rgba, px};
use xcvoxel_core::{RgbaColor, ThemeManifest};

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
    pub accent_blue: Hsla,
    pub status_play: Hsla,
    pub status_play_hover: Hsla,
    pub status_warn: Hsla,
    pub status_danger: Hsla,
    pub status_info: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_on_accent: Hsla,
    pub radius_sm: f32,
    pub radius_md: f32,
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
            accent_blue: parse_hsla(&c.accent_blue),
            status_play: parse_hsla(&c.status_play),
            status_play_hover: parse_hsla(&c.status_play_hover),
            status_warn: parse_hsla(&c.status_warn),
            status_danger: parse_hsla(&c.status_danger),
            status_info: parse_hsla(&c.status_info),
            text_primary: parse_hsla(&c.text_primary),
            text_secondary: parse_hsla(&c.text_secondary),
            text_muted: parse_hsla(&c.text_muted),
            text_on_accent: parse_hsla(&c.text_on_accent),
            radius_sm: manifest.shape.radius_sm,
            radius_md: manifest.shape.radius_md,
        }
    }
}

pub fn parse_hsla(hex: &str) -> Hsla {
    let rgba = RgbaColor::parse_hex(hex).unwrap_or(RgbaColor { r: 0, g: 0xE5, b: 0xFF, a: 0xFF });
    let [r, g, b, a] = rgba.to_f32_rgba();
    Hsla::from(Rgba { r, g, b, a })
}

/// Apply an XCVoxel `.toml` theme manifest to `gpui-component`'s global `Theme`.
pub fn apply_theme(manifest: &ThemeManifest, cx: &mut App) -> XcPalette {
    let mode = if manifest.is_dark() { ThemeMode::Dark } else { ThemeMode::Light };
    Theme::change(mode, None, cx);

    let palette = XcPalette::from_manifest(manifest);
    Theme::update(cx, |theme| {
        theme.radius = px(palette.radius_sm);
        theme.radius_lg = px(palette.radius_md);

        let colors = &mut theme.colors;
        colors.background = palette.bg_base;
        colors.foreground = palette.text_primary;
        colors.muted = palette.bg_surface;
        colors.muted_foreground = palette.text_secondary;
        colors.border = palette.border_default;
        colors.input = palette.border_default;
        colors.ring = palette.accent_aqua;
        colors.caret = palette.accent_aqua;
        colors.selection = palette.accent_aqua_soft;

        colors.accent = palette.accent_aqua_soft;
        colors.accent_foreground = palette.accent_aqua;

        colors.primary = palette.accent_aqua;
        colors.primary_hover = palette.accent_aqua_hover;
        colors.primary_active = palette.accent_blue;
        colors.primary_foreground = palette.text_on_accent;

        colors.secondary = palette.bg_elevated;
        colors.secondary_hover = palette.bg_input;
        colors.secondary_active = palette.border_strong;
        colors.secondary_foreground = palette.text_primary;

        colors.button = palette.bg_elevated;
        colors.button_hover = palette.bg_input;
        colors.button_active = palette.border_strong;
        colors.button_foreground = palette.text_primary;

        colors.button_primary = palette.accent_aqua;
        colors.button_primary_hover = palette.accent_aqua_hover;
        colors.button_primary_active = palette.accent_blue;
        colors.button_primary_foreground = palette.text_on_accent;

        colors.button_success = palette.status_play;
        colors.button_success_hover = palette.status_play_hover;
        colors.button_success_active = palette.status_play;
        colors.button_success_foreground = palette.text_on_accent;

        colors.danger = palette.status_danger;
        colors.danger_hover = palette.status_danger;
        colors.danger_active = palette.status_danger;
        colors.danger_foreground = palette.text_on_accent;

        colors.warning = palette.status_warn;
        colors.warning_foreground = palette.text_on_accent;

        colors.info = palette.status_info;
        colors.info_foreground = palette.text_on_accent;

        colors.popover = palette.bg_elevated;
        colors.popover_foreground = palette.text_primary;

        colors.sidebar = palette.bg_void;
        colors.sidebar_border = palette.border_subtle;
        colors.sidebar_foreground = palette.text_secondary;
        colors.sidebar_accent = palette.accent_aqua_soft;
        colors.sidebar_accent_foreground = palette.accent_aqua;
        colors.sidebar_primary = palette.accent_aqua;
        colors.sidebar_primary_foreground = palette.text_on_accent;

        colors.title_bar = palette.bg_void;
        colors.title_bar_border = palette.border_subtle;

        colors.list = palette.bg_surface;
        colors.list_hover = palette.bg_elevated;
        colors.list_active = palette.accent_aqua_soft;
        colors.list_active_border = palette.accent_aqua;

        colors.scrollbar = palette.bg_base;
        colors.scrollbar_thumb = palette.border_strong;
        colors.scrollbar_thumb_hover = palette.accent_aqua;

        colors.link = palette.accent_aqua;
        colors.link_hover = palette.accent_aqua_hover;
        colors.link_active = palette.accent_blue;
    });

    palette
}
