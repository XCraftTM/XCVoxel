use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::config::{SurfaceStyle, ThemeOverrides};
use crate::error::{CoreError, CoreResult};
use crate::paths::{toml_files, write_file_atomic};

const BUNDLED_MIDNIGHT_AQUA: &str = include_str!("../../../themes/midnight-aqua.toml");
const BUNDLED_ABYSS_OLED: &str = include_str!("../../../themes/abyss-oled.toml");
const BUNDLED_GRAPHITE_AQUA: &str = include_str!("../../../themes/graphite-aqua.toml");

const BUNDLED_IDS: [&str; 3] = ["midnight-aqua", "abyss-oled", "graphite-aqua"];

/// Curated accent colors (`#RRGGBB`).
pub const ACCENT_PRESETS: [&str; 8] =
    ["#00D8F0", "#4DA3FF", "#A78BFA", "#F472B6", "#FF7582", "#FF9A45", "#F0C64D", "#2EE0B8"];

/// Curated background colors (`#RRGGBB`), spanning dark and light surfaces.
pub const SURFACE_PRESETS: [&str; 8] =
    ["#111B29", "#070C13", "#1A1C20", "#1E1714", "#101E18", "#1B1426", "#221219", "#F2F5F9"];

const DARK_INK: RgbaColor = RgbaColor { r: 0x04, g: 0x14, b: 0x1A, a: 0xFF };
const LIGHT_INK: RgbaColor = RgbaColor { r: 0xF4, g: 0xF8, b: 0xFC, a: 0xFF };

/// RGBA color decoded from `#RRGGBB` or `#RRGGBBAA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl RgbaColor {
    pub fn parse_hex(value: &str) -> CoreResult<Self> {
        let hex = value.trim().strip_prefix('#').unwrap_or(value.trim());
        let parse_byte = |slice: &str| {
            u8::from_str_radix(slice, 16)
                .map_err(|_| CoreError::InvalidHexColor { value: value.to_string() })
        };

        match hex.len() {
            _ if !hex.is_ascii() => Err(CoreError::InvalidHexColor { value: value.to_string() }),
            6 => Ok(Self {
                r: parse_byte(&hex[0..2])?,
                g: parse_byte(&hex[2..4])?,
                b: parse_byte(&hex[4..6])?,
                a: 0xFF,
            }),
            8 => Ok(Self {
                r: parse_byte(&hex[0..2])?,
                g: parse_byte(&hex[2..4])?,
                b: parse_byte(&hex[4..6])?,
                a: parse_byte(&hex[6..8])?,
            }),
            _ => Err(CoreError::InvalidHexColor { value: value.to_string() }),
        }
    }

    pub fn to_f32_rgba(self) -> [f32; 4] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
            f32::from(self.a) / 255.0,
        ]
    }

    pub fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Format as `#RRGGBB` when opaque or `#RRGGBBAA` when translucent.
    pub fn to_hex(self) -> String {
        if self.a == 0xFF {
            self.to_rgb_hex()
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// Format as opaque `#RRGGBB`.
    pub fn to_rgb_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Relative luminance per WCAG 2.1, from 0.0 (black) to 1.0 (white).
    pub fn relative_luminance(self) -> f32 {
        let channel = |value: u8| {
            let value = f32::from(value) / 255.0;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG contrast ratio between two opaque colors, from 1.0 to 21.0.
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let (a, b) = (self.relative_luminance(), other.relative_luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// High-contrast foreground (dark or light ink) for text or icons drawn on top of `self`.
    pub fn best_foreground(self) -> Self {
        let bg = self.with_alpha(0xFF);
        if DARK_INK.contrast_ratio(bg) >= LIGHT_INK.contrast_ratio(bg) {
            DARK_INK
        } else {
            LIGHT_INK
        }
    }

    /// Convert RGB channels to `(hue 0..360, saturation 0..1, lightness 0..1)`.
    pub fn to_hsl(self) -> (f32, f32, f32) {
        let (r, g, b) =
            (f32::from(self.r) / 255.0, f32::from(self.g) / 255.0, f32::from(self.b) / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let l = (max + min) * 0.5;
        let d = max - min;
        if d <= 1e-6 {
            return (0.0, 0.0, l);
        }
        let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
        let mut h = if (max - r).abs() <= 1e-6 {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if (max - g).abs() <= 1e-6 {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        h *= 60.0;
        (h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
    }

    /// Construct a color from `(hue 0..360, saturation 0..1, lightness 0..1)` and alpha.
    pub fn from_hsl(h: f32, s: f32, l: f32, a: u8) -> Self {
        let h = h.rem_euclid(360.0) / 360.0;
        let s = s.clamp(0.0, 1.0);
        let l = l.clamp(0.0, 1.0);
        let to_byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        if s <= 1e-6 {
            let v = to_byte(l);
            return Self { r: v, g: v, b: v, a };
        }
        let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
        let p = 2.0 * l - q;
        let hue_to_rgb = |mut t: f32| {
            if t < 0.0 {
                t += 1.0;
            }
            if t > 1.0 {
                t -= 1.0;
            }
            if t < 1.0 / 6.0 {
                p + (q - p) * 6.0 * t
            } else if t < 0.5 {
                q
            } else if t < 2.0 / 3.0 {
                p + (q - p) * (2.0 / 3.0 - t) * 6.0
            } else {
                p
            }
        };
        Self {
            r: to_byte(hue_to_rgb(h + 1.0 / 3.0)),
            g: to_byte(hue_to_rgb(h)),
            b: to_byte(hue_to_rgb(h - 1.0 / 3.0)),
            a,
        }
    }

    /// Nudge lightness away from `background` until WCAG contrast reaches `min_ratio`.
    fn ensure_contrast(self, background: Self, min_ratio: f32) -> Self {
        let bg = background.with_alpha(0xFF);
        let mut color = self.with_alpha(0xFF);
        if color.contrast_ratio(bg) >= min_ratio {
            return self;
        }
        let (h, s, mut l) = color.to_hsl();
        let step = if bg.relative_luminance() < 0.22 { 0.02 } else { -0.02 };
        for _ in 0..50 {
            l = (l + step).clamp(0.0, 1.0);
            color = Self::from_hsl(h, s, l, self.a);
            if color.contrast_ratio(bg) >= min_ratio || l <= 0.0 || l >= 1.0 {
                break;
            }
        }
        color
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeManifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_dark_base")]
    pub base: String,
    pub colors: ThemeColors,
    #[serde(default)]
    pub shape: ThemeShape,
}

fn default_dark_base() -> String {
    "dark".to_string()
}

impl ThemeManifest {
    pub fn is_dark(&self) -> bool {
        !self.base.eq_ignore_ascii_case("light")
    }

    pub fn parse_toml(raw: &str, source_name: &Path) -> CoreResult<Self> {
        let manifest: Self = toml::from_str(raw).map_err(CoreError::toml(source_name))?;
        manifest.colors.validate()?;
        Ok(manifest)
    }

    /// Save this theme manifest atomically as a `.toml` file.
    pub fn save(&self, path: &Path) -> CoreResult<()> {
        self.colors.validate()?;
        let encoded = toml::to_string_pretty(self)?;
        write_file_atomic(path, encoded.as_bytes())
    }

    /// Return a copy of this theme with the user's color overrides applied.
    ///
    /// Derived surfaces, borders, hover shades, and foreground inks are adjusted to preserve
    /// hierarchy and WCAG readability across dark and light backgrounds.
    pub fn with_overrides(&self, overrides: &ThemeOverrides) -> Self {
        if !overrides.is_customized() {
            return self.clone();
        }
        let mut out = self.clone();
        let custom_accent = overrides
            .accent
            .as_deref()
            .and_then(|hex| RgbaColor::parse_hex(hex).ok())
            .map(|c| c.with_alpha(0xFF));
        let mut accent = custom_accent.unwrap_or_else(|| {
            RgbaColor::parse_hex(&out.colors.accent_aqua)
                .unwrap_or(RgbaColor { r: 0, g: 0xD8, b: 0xF0, a: 0xFF })
                .with_alpha(0xFF)
        });

        let was_dark = out.is_dark();
        match overrides.surface_style {
            SurfaceStyle::Theme => {}
            SurfaceStyle::Tint => tint_surfaces(&mut out.colors, accent),
            SurfaceStyle::Custom => {
                if let Some(surface) = overrides
                    .surface
                    .as_deref()
                    .and_then(|hex| RgbaColor::parse_hex(hex).ok())
                    .map(|c| c.with_alpha(0xFF))
                {
                    let is_dark = build_custom_surfaces(&mut out.colors, surface);
                    out.base = if is_dark { "dark" } else { "light" }.to_string();
                    if !is_dark {
                        apply_light_status_colors(&mut out.colors);
                        if custom_accent.is_none() && was_dark {
                            // Deepen the inherited dark-theme accent so it stays vivid on light
                            // cards and surfaces.
                            let bg =
                                RgbaColor::parse_hex(&out.colors.bg_surface).unwrap_or(LIGHT_INK);
                            accent = accent.ensure_contrast(bg, 3.6);
                        }
                    } else if !was_dark {
                        apply_dark_status_colors(&mut out.colors);
                    }
                }
            }
        }

        let is_dark = out.is_dark();
        if custom_accent.is_some() || is_dark != was_dark {
            apply_accent(&mut out.colors, accent, is_dark);
        }

        out
    }
}

fn parse_color(hex: &str) -> RgbaColor {
    RgbaColor::parse_hex(hex).unwrap_or(RgbaColor { r: 0, g: 0, b: 0, a: 0xFF })
}

fn apply_accent(colors: &mut ThemeColors, accent: RgbaColor, is_dark: bool) {
    let (h, s, l) = accent.to_hsl();
    let hover_l = if is_dark {
        if l < 0.72 { (l + 0.10).min(0.88) } else { (l - 0.10).max(0.12) }
    } else if l > 0.30 {
        (l - 0.08).max(0.12)
    } else {
        (l + 0.10).min(0.85)
    };
    let hover = RgbaColor::from_hsl(h, s, hover_l, 0xFF);
    let soft = accent.with_alpha(if is_dark { 0x24 } else { 0x20 });
    let secondary = RgbaColor::from_hsl(h + 18.0, (s * 0.92).min(1.0), l.clamp(0.32, 0.68), 0xFF);

    colors.accent_aqua = accent.to_rgb_hex();
    colors.accent_aqua_hover = hover.to_rgb_hex();
    colors.accent_aqua_soft = soft.to_hex();
    colors.accent_blue = secondary.to_rgb_hex();
    colors.text_on_accent = accent.best_foreground().to_rgb_hex();
}

/// Shift the theme's surfaces, borders and text toward `accent`'s hue while keeping its
/// lightness steps (and pure OLED black) intact.
fn tint_surfaces(colors: &mut ThemeColors, accent: RgbaColor) {
    let (accent_h, accent_s, _) = accent.to_hsl();
    let neutral = accent_s < 0.05;

    let tint_bg = |hex: &str| -> RgbaColor {
        let c = parse_color(hex);
        let (_, orig_s, orig_l) = c.to_hsl();
        if orig_l <= 0.005 {
            // Preserve true black for OLED frames.
            return c;
        }
        let s = if neutral {
            (orig_s * 0.15).min(0.05)
        } else if orig_s < 0.15 {
            // Neutral themes like Graphite get a subtle tint when the user opts in.
            (accent_s * 0.22).clamp(0.10, 0.22)
        } else {
            orig_s.min(accent_s * 0.65).clamp(0.18, 0.42)
        };
        RgbaColor::from_hsl(accent_h, s, orig_l, c.a)
    };

    let bg_void = tint_bg(&colors.bg_void);
    let bg_base = tint_bg(&colors.bg_base);
    let bg_surface = tint_bg(&colors.bg_surface);
    let bg_elevated = tint_bg(&colors.bg_elevated);
    let bg_input = tint_bg(&colors.bg_input);

    colors.bg_void = bg_void.to_rgb_hex();
    colors.bg_base = bg_base.to_rgb_hex();
    colors.bg_surface = bg_surface.to_rgb_hex();
    colors.bg_elevated = bg_elevated.to_rgb_hex();
    colors.bg_input = bg_input.to_rgb_hex();

    for border in [&mut colors.border_subtle, &mut colors.border_default, &mut colors.border_strong]
    {
        let c = parse_color(border);
        let (_, orig_s, orig_l) = c.to_hsl();
        let s = if neutral { 0.0 } else { orig_s.clamp(0.24, 0.45) };
        *border = RgbaColor::from_hsl(accent_h, s, orig_l, c.a).to_hex();
    }

    let surfaces = [bg_void, bg_base, bg_surface, bg_elevated];
    for (text, min_ratio) in [
        (&mut colors.text_primary, 7.0),
        (&mut colors.text_secondary, 4.5),
        (&mut colors.text_muted, 4.5),
    ] {
        let c = parse_color(text);
        let (_, orig_s, orig_l) = c.to_hsl();
        let s = if neutral { 0.0 } else { (orig_s * 0.75).min(0.26) };
        let mut tinted = RgbaColor::from_hsl(accent_h, s, orig_l, 0xFF);
        for bg in surfaces {
            tinted = tinted.ensure_contrast(bg, min_ratio);
        }
        *text = tinted.to_rgb_hex();
    }
}

/// Build a full 5-step surface ladder, borders and readable text from a single base color.
/// Returns `true` when the generated palette is dark, `false` when light.
fn build_custom_surfaces(colors: &mut ThemeColors, base: RgbaColor) -> bool {
    let (h, s, l) = base.to_hsl();
    let is_dark = base.relative_luminance() < 0.22;

    if is_dark {
        let s_bg = s.min(0.50);
        let (l_void, l_base, l_surface, l_elevated, l_input) = if l <= 0.03 {
            (0.0, 0.045, 0.095, 0.145, 0.195)
        } else {
            let l_base = l.clamp(0.04, 0.22);
            (
                (l_base - 0.042).max(0.0),
                l_base,
                (l_base + 0.048).min(0.32),
                (l_base + 0.095).min(0.37),
                (l_base + 0.142).min(0.42),
            )
        };
        let bg_void = RgbaColor::from_hsl(h, if l_void == 0.0 { 0.0 } else { s_bg }, l_void, 0xFF);
        let bg_base = RgbaColor::from_hsl(h, s_bg, l_base, 0xFF);
        let bg_surface = RgbaColor::from_hsl(h, (s_bg * 0.95).min(0.48), l_surface, 0xFF);
        let bg_elevated = RgbaColor::from_hsl(h, (s_bg * 0.92).min(0.46), l_elevated, 0xFF);
        let bg_input = RgbaColor::from_hsl(h, (s_bg * 0.90).min(0.45), l_input, 0xFF);

        colors.bg_void = bg_void.to_rgb_hex();
        colors.bg_base = bg_base.to_rgb_hex();
        colors.bg_surface = bg_surface.to_rgb_hex();
        colors.bg_elevated = bg_elevated.to_rgb_hex();
        colors.bg_input = bg_input.to_rgb_hex();

        let s_border = (s_bg * 0.70).min(0.35);
        colors.border_subtle = RgbaColor::from_hsl(h, s_border, 0.78, 0x16).to_hex();
        colors.border_default = RgbaColor::from_hsl(h, s_border, 0.78, 0x26).to_hex();
        colors.border_strong = RgbaColor::from_hsl(h, s_border, 0.78, 0x47).to_hex();

        let surfaces = [bg_void, bg_base, bg_surface, bg_elevated];
        let s_text = (s_bg * 0.30).min(0.18);
        let make_text = |l: f32, min_ratio: f32| {
            let mut c = RgbaColor::from_hsl(h, s_text, l, 0xFF);
            for bg in surfaces {
                c = c.ensure_contrast(bg, min_ratio);
            }
            c.to_rgb_hex()
        };
        colors.text_primary = make_text(0.94, 7.0);
        colors.text_secondary = make_text(0.74, 4.5);
        colors.text_muted = make_text(0.62, 4.5);
    } else {
        let s_bg = s.min(0.32);
        let l_base = l.clamp(0.84, 0.96);
        let l_void = (l_base - 0.06).clamp(0.76, 0.90);
        let l_surface = (l_base + 0.04).min(0.995);
        let l_elevated = (l_base - 0.035).clamp(0.78, 0.93);
        let l_input = (l_base - 0.07).clamp(0.73, 0.89);

        let bg_void = RgbaColor::from_hsl(h, s_bg, l_void, 0xFF);
        let bg_base = RgbaColor::from_hsl(h, s_bg, l_base, 0xFF);
        let bg_surface = RgbaColor::from_hsl(h, (s_bg * 0.45).min(0.14), l_surface, 0xFF);
        let bg_elevated = RgbaColor::from_hsl(h, s_bg, l_elevated, 0xFF);
        let bg_input = RgbaColor::from_hsl(h, s_bg, l_input, 0xFF);

        colors.bg_void = bg_void.to_rgb_hex();
        colors.bg_base = bg_base.to_rgb_hex();
        colors.bg_surface = bg_surface.to_rgb_hex();
        colors.bg_elevated = bg_elevated.to_rgb_hex();
        colors.bg_input = bg_input.to_rgb_hex();

        let s_border = (s_bg * 0.60).min(0.24);
        colors.border_subtle = RgbaColor::from_hsl(h, s_border, 0.20, 0x16).to_hex();
        colors.border_default = RgbaColor::from_hsl(h, s_border, 0.20, 0x28).to_hex();
        colors.border_strong = RgbaColor::from_hsl(h, s_border, 0.20, 0x47).to_hex();

        let surfaces = [bg_void, bg_base, bg_surface, bg_elevated];
        let s_text = (s_bg * 0.45).min(0.20);
        let make_text = |l: f32, min_ratio: f32| {
            let mut c = RgbaColor::from_hsl(h, s_text, l, 0xFF);
            for bg in surfaces {
                c = c.ensure_contrast(bg, min_ratio);
            }
            c.to_rgb_hex()
        };
        colors.text_primary = make_text(0.13, 7.0);
        colors.text_secondary = make_text(0.32, 4.5);
        colors.text_muted = make_text(0.42, 4.5);
    }

    is_dark
}

fn apply_light_status_colors(colors: &mut ThemeColors) {
    colors.status_play = "#16A34A".to_string();
    colors.status_play_hover = "#15803D".to_string();
    colors.status_warn = "#B45309".to_string();
    colors.status_danger = "#DC2626".to_string();
    colors.status_info = "#0284C7".to_string();
}

fn apply_dark_status_colors(colors: &mut ThemeColors) {
    colors.status_play = "#2EE67A".to_string();
    colors.status_play_hover = "#62F09C".to_string();
    colors.status_warn = "#F0B44C".to_string();
    colors.status_danger = "#F2647E".to_string();
    colors.status_info = "#5AB4EE".to_string();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeColors {
    pub bg_void: String,
    pub bg_base: String,
    pub bg_surface: String,
    pub bg_elevated: String,
    pub bg_input: String,
    pub border_subtle: String,
    pub border_default: String,
    pub border_strong: String,
    pub accent_aqua: String,
    pub accent_aqua_hover: String,
    pub accent_aqua_soft: String,
    pub accent_blue: String,
    pub status_play: String,
    pub status_play_hover: String,
    pub status_warn: String,
    pub status_danger: String,
    pub status_info: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub text_muted: String,
    pub text_on_accent: String,
}

impl ThemeColors {
    pub fn validate(&self) -> CoreResult<()> {
        for hex in [
            &self.bg_void,
            &self.bg_base,
            &self.bg_surface,
            &self.bg_elevated,
            &self.bg_input,
            &self.border_subtle,
            &self.border_default,
            &self.border_strong,
            &self.accent_aqua,
            &self.accent_aqua_hover,
            &self.accent_aqua_soft,
            &self.accent_blue,
            &self.status_play,
            &self.status_play_hover,
            &self.status_warn,
            &self.status_danger,
            &self.status_info,
            &self.text_primary,
            &self.text_secondary,
            &self.text_muted,
            &self.text_on_accent,
        ] {
            RgbaColor::parse_hex(hex)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeShape {
    pub radius_sm: f32,
    pub radius_md: f32,
    pub radius_lg: f32,
}

impl Default for ThemeShape {
    fn default() -> Self {
        Self { radius_sm: 6.0, radius_md: 10.0, radius_lg: 14.0 }
    }
}

/// Collection of bundled and user-installed `.toml` themes.
#[derive(Debug, Clone)]
pub struct ThemeRegistry {
    themes: Vec<ThemeManifest>,
    /// File paths for themes loaded from the user's `themes/` directory.
    user_files: BTreeMap<String, PathBuf>,
}

impl ThemeRegistry {
    /// Load bundled XC themes plus any valid user `.toml` themes from `user_themes_dir`.
    /// Bundled themes, then the files of plugins, then the user's own. Later ones win.
    pub fn load(user_themes_dir: Option<&Path>, plugin_files: &[PathBuf]) -> Self {
        let mut themes = Vec::new();
        let mut user_files = BTreeMap::new();
        for (name, raw) in [
            ("bundled/midnight-aqua.toml", BUNDLED_MIDNIGHT_AQUA),
            ("bundled/abyss-oled.toml", BUNDLED_ABYSS_OLED),
            ("bundled/graphite-aqua.toml", BUNDLED_GRAPHITE_AQUA),
        ] {
            match ThemeManifest::parse_toml(raw, Path::new(name)) {
                Ok(theme) => themes.push(theme),
                Err(err) => warn!(theme = name, %err, "failed to parse bundled theme"),
            }
        }

        let files = plugin_files
            .iter()
            .cloned()
            .map(|p| (false, p))
            .chain(toml_files(user_themes_dir).into_iter().map(|p| (true, p)));

        for (is_user, path) in files {
            match fs::read_to_string(&path)
                .map_err(|source| CoreError::Io { path: path.clone(), source })
                .and_then(|raw| ThemeManifest::parse_toml(&raw, &path))
            {
                Ok(theme) => {
                    if is_user && !BUNDLED_IDS.contains(&theme.id.as_str()) {
                        user_files.insert(theme.id.clone(), path);
                    }
                    match themes.iter_mut().find(|t| t.id == theme.id) {
                        Some(existing) => *existing = theme,
                        None => themes.push(theme),
                    }
                }
                Err(err) => warn!(?path, %err, "skipping invalid theme file"),
            }
        }

        Self { themes, user_files }
    }

    pub fn list(&self) -> &[ThemeManifest] {
        &self.themes
    }

    pub fn get(&self, id: &str) -> &ThemeManifest {
        self.themes
            .iter()
            .find(|t| t.id == id)
            .or_else(|| self.themes.first())
            .expect("bundled themes must contain at least midnight-aqua")
    }

    /// Whether `id` is a user-created `.toml` theme in `themes/` (and not a bundled theme).
    pub fn is_user(&self, id: &str) -> bool {
        self.user_files.contains_key(id)
    }

    /// File path of a user-created theme, if `id` came from `themes/`.
    pub fn user_path(&self, id: &str) -> Option<&Path> {
        self.user_files.get(id).map(PathBuf::as_path)
    }

    /// Whether `id` is one of the bundled XC themes.
    pub fn is_bundled(id: &str) -> bool {
        BUNDLED_IDS.contains(&id)
    }

    /// Pick a unique, file-safe slug ID for a new user theme named `name`.
    pub fn free_id(&self, name: &str) -> String {
        let mut slug = String::new();
        let mut dash = false;
        for ch in name.trim().chars() {
            if ch.is_ascii_alphanumeric() {
                slug.push(ch.to_ascii_lowercase());
                dash = false;
            } else if !slug.is_empty() && !dash {
                slug.push('-');
                dash = true;
            }
        }
        let base = slug.trim_matches('-');
        let base = if base.is_empty() { "custom-theme" } else { base };
        let taken = |candidate: &str| {
            BUNDLED_IDS.contains(&candidate) || self.themes.iter().any(|t| t.id == candidate)
        };
        if !taken(base) {
            return base.to_string();
        }
        for n in 2.. {
            let candidate = format!("{base}-{n}");
            if !taken(&candidate) {
                return candidate;
            }
        }
        unreachable!()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn bundled_themes_parse_and_validate() {
        let registry = ThemeRegistry::load(None, &[]);
        assert_eq!(registry.list().len(), 3);
        let default_theme = registry.get("midnight-aqua");
        assert_eq!(default_theme.name, "XC Midnight Aqua");
        assert!(default_theme.is_dark());
        assert_eq!(
            RgbaColor::parse_hex(&default_theme.colors.accent_aqua).unwrap(),
            RgbaColor { r: 0x00, g: 0xD8, b: 0xF0, a: 0xFF }
        );
    }

    #[test]
    fn bundled_themes_are_readable() {
        let color = |hex: &str| RgbaColor::parse_hex(hex).expect("valid color");
        for theme in ThemeRegistry::load(None, &[]).list() {
            let c = &theme.colors;
            for text in [&c.text_primary, &c.text_secondary, &c.text_muted] {
                for background in [&c.bg_void, &c.bg_base, &c.bg_surface, &c.bg_elevated] {
                    let ratio = color(text).contrast_ratio(color(background));
                    assert!(ratio >= 4.5, "{}: {text} on {background} is {ratio:.2}", theme.id);
                }
            }
            for fill in [&c.accent_aqua, &c.status_play, &c.status_warn, &c.status_danger] {
                let ratio = color(&c.text_on_accent).contrast_ratio(color(fill));
                assert!(ratio >= 4.5, "{}: label on {fill} is {ratio:.2}", theme.id);
            }
        }
    }

    #[test]
    fn hex_parser_handles_alpha_and_rejects_bad_values() {
        assert_eq!(
            RgbaColor::parse_hex("#00E5FF1C").unwrap(),
            RgbaColor { r: 0x00, g: 0xE5, b: 0xFF, a: 0x1C }
        );
        assert!(RgbaColor::parse_hex("#12345").is_err());
        assert!(RgbaColor::parse_hex("#aäb12").is_err());
        assert!(RgbaColor::parse_hex("#GGGGGG").is_err());
    }

    #[test]
    fn accent_presets_and_tinted_surfaces_stay_readable() {
        let registry = ThemeRegistry::load(None, &[]);
        let color = |hex: &str| RgbaColor::parse_hex(hex).expect("valid color");
        for base in registry.list() {
            for accent in ACCENT_PRESETS {
                for surface_style in [SurfaceStyle::Theme, SurfaceStyle::Tint] {
                    let overrides = ThemeOverrides {
                        accent: Some(accent.to_string()),
                        surface_style,
                        surface: None,
                    };
                    let theme = base.with_overrides(&overrides);
                    theme.colors.validate().expect("valid derived theme");
                    let c = &theme.colors;
                    for text in [&c.text_primary, &c.text_secondary, &c.text_muted] {
                        for bg in [&c.bg_void, &c.bg_base, &c.bg_surface, &c.bg_elevated] {
                            let ratio = color(text).contrast_ratio(color(bg));
                            assert!(
                                ratio >= 4.5,
                                "{} + {accent} ({surface_style:?}): {text} on {bg} is {ratio:.2}",
                                base.id
                            );
                        }
                    }
                    let on_accent = color(&c.text_on_accent).contrast_ratio(color(&c.accent_aqua));
                    assert!(
                        on_accent >= 4.5,
                        "{} + {accent}: label on accent is {on_accent:.2}",
                        base.id
                    );
                }
            }
        }
        // Abyss OLED keeps pure black window frame even when tinted.
        let oled = registry.get("abyss-oled").with_overrides(&ThemeOverrides {
            accent: Some("#A78BFA".into()),
            surface_style: SurfaceStyle::Tint,
            surface: None,
        });
        assert_eq!(oled.colors.bg_void, "#000000");
    }

    #[test]
    fn custom_surfaces_keep_contrast_on_dark_and_light_presets() {
        let registry = ThemeRegistry::load(None, &[]);
        let base = registry.get("midnight-aqua");
        let color = |hex: &str| RgbaColor::parse_hex(hex).expect("valid color");

        for surface in SURFACE_PRESETS {
            let theme = base.with_overrides(&ThemeOverrides {
                accent: None,
                surface_style: SurfaceStyle::Custom,
                surface: Some(surface.to_string()),
            });
            theme.colors.validate().expect("valid custom theme");
            let c = &theme.colors;
            for text in [&c.text_primary, &c.text_secondary, &c.text_muted] {
                for bg in [&c.bg_void, &c.bg_base, &c.bg_surface, &c.bg_elevated] {
                    let ratio = color(text).contrast_ratio(color(bg));
                    assert!(ratio >= 4.5, "surface {surface}: {text} on {bg} is {ratio:.2}");
                }
            }
        }

        let light = base.with_overrides(&ThemeOverrides {
            accent: None,
            surface_style: SurfaceStyle::Custom,
            surface: Some("#F2F5F9".to_string()),
        });
        assert!(!light.is_dark());
        // Deep dark accent gets light ink; bright accent gets dark ink.
        let dark_accent = base.with_overrides(&ThemeOverrides {
            accent: Some("#4F46E5".to_string()),
            surface_style: SurfaceStyle::Theme,
            surface: None,
        });
        assert_eq!(dark_accent.colors.text_on_accent, LIGHT_INK.to_rgb_hex());
    }

    #[test]
    fn user_themes_save_load_and_get_unique_ids() {
        let tmp = TempDir::new().expect("temp dir");
        let registry = ThemeRegistry::load(Some(tmp.path()), &[]);
        assert_eq!(registry.free_id("Midnight Violet!"), "midnight-violet");
        assert_eq!(registry.free_id("Midnight Aqua"), "midnight-aqua-2");

        let mut custom = registry.get("midnight-aqua").with_overrides(&ThemeOverrides {
            accent: Some("#A78BFA".into()),
            surface_style: SurfaceStyle::Tint,
            surface: None,
        });
        custom.id = registry.free_id("Midnight Violet");
        custom.name = "Midnight Violet".into();
        let file = tmp.path().join(format!("{}.toml", custom.id));
        custom.save(&file).expect("save theme");

        let reloaded = ThemeRegistry::load(Some(tmp.path()), &[]);
        assert!(reloaded.is_user("midnight-violet"));
        assert!(!reloaded.is_user("midnight-aqua"));
        assert_eq!(reloaded.get("midnight-violet").colors.accent_aqua, "#A78BFA");
        assert_eq!(reloaded.free_id("Midnight Violet"), "midnight-violet-2");
    }
}
