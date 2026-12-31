//! Appearance, games and storage.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerState};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, Context, Entity, FontWeight, Hsla, SharedString, div, px};
use xcvoxel_app::InstanceStorage;
use xcvoxel_core::{
    ACCENT_PRESETS, Motion, ProxyKind, SURFACE_PRESETS, ScreenshotUploadKind, SurfaceStyle,
    ThemeManifest, ThemeOverrides, ThemeRegistry, TrayMode, UiDensity,
};

use crate::backend;
use crate::components::{
    Disableable as _, HoverUnless as _, Menu, MenuItem, Pressable, button, card, card_row, choice,
    hint, more_button, pressable, section_title, segmented, setting_row, small_icon, storage_bar,
    storage_legend, storage_segments, switch, u,
};
use crate::dialogs::{self, pick_folder};
use crate::format;
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::theme_bridge::{XcPalette, foreground_for, parse_hsla};
use crate::views::game_options::GameSection;
use crate::views::instance_actions::open_folder;
use crate::views::instance_settings::GRAPHICS_OPTIONS;

const SIZES: [(UiDensity, &str); 3] = [
    (UiDensity::Compact, "settings.size_compact"),
    (UiDensity::Default, "settings.size_default"),
    (UiDensity::Touch, "settings.size_touch"),
];

const MOTIONS: [(Motion, &str); 3] = [
    (Motion::Full, "settings.motion_full"),
    (Motion::Less, "settings.motion_less"),
    (Motion::None, "settings.motion_none"),
];

const TRAY_MODES: [(TrayMode, &str); 4] = [
    (TrayMode::Default, "settings.tray_default"),
    (TrayMode::AlwaysMinimize, "settings.tray_always"),
    (TrayMode::OnlyWhilePlaying, "settings.tray_playing"),
    (TrayMode::Disabled, "settings.tray_disabled"),
];

const SURFACE_STYLES: [(SurfaceStyle, &str); 3] = [
    (SurfaceStyle::Theme, "settings.surface_theme"),
    (SurfaceStyle::Tint, "settings.surface_tint"),
    (SurfaceStyle::Custom, "settings.surface_custom"),
];

const ACCENT_KEYS: [&str; 8] = [
    "color.aqua",
    "color.blue",
    "color.violet",
    "color.pink",
    "color.coral",
    "color.orange",
    "color.gold",
    "color.mint",
];

const SURFACE_KEYS: [&str; 8] = [
    "color.midnight",
    "color.obsidian",
    "color.graphite",
    "color.espresso",
    "color.forest",
    "color.plum",
    "color.burgundy",
    "color.daylight",
];

const PARALLEL_DOWNLOADS: [u8; 4] = [8, 16, 32, 64];

const PROXY_KINDS: [(ProxyKind, &str); 4] = [
    (ProxyKind::System, "proxy.system"),
    (ProxyKind::None, "proxy.none"),
    (ProxyKind::Http, "proxy.http"),
    (ProxyKind::Socks5, "proxy.socks5"),
];

const UPLOAD_KINDS: [(ScreenshotUploadKind, &str); 4] = [
    (ScreenshotUploadKind::None, "upload.kind_none"),
    (ScreenshotUploadKind::CustomHttp, "upload.kind_custom"),
    (ScreenshotUploadKind::ImgBb, "upload.kind_imgbb"),
    (ScreenshotUploadKind::Imgur, "upload.kind_imgur"),
];

pub fn appearance(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;

    let size = segmented(
        "size",
        SIZES.map(|(_, key)| state.t(key)),
        SIZES.iter().position(|(size, _)| *size == state.config.density),
        p,
        cx.listener(|this, ix: &usize, window, cx| {
            this.state.config.density = SIZES[*ix].0;
            this.apply_appearance(window, cx);
        }),
    );

    let motion = segmented(
        "motion",
        MOTIONS.map(|(_, key)| state.t(key)),
        MOTIONS.iter().position(|(motion, _)| *motion == state.config.motion),
        p,
        cx.listener(|this, ix: &usize, _, cx| {
            this.state.config.motion = MOTIONS[*ix].0;
            this.state.save_config();
            motion::set(this.state.config.motion, cx);
            cx.notify();
        }),
    );

    let locales: Vec<(String, SharedString)> =
        state.locales.list().iter().map(|l| (l.code.clone(), l.name.clone().into())).collect();
    let current = state.config.locale.clone();
    let current_name = locales
        .iter()
        .find(|(code, _)| *code == current)
        .map_or_else(|| current.clone().into(), |(_, name)| name.clone());
    let entity = cx.entity();
    let language = button("language").label(current_name).dropdown_caret(true).dropdown_menu(
        move |mut menu, _, _| {
            for (code, name) in locales.clone() {
                let entity = entity.clone();
                menu = menu.item(MenuItem::new(name).checked(code == current).on_click(
                    move |_, window, cx| {
                        entity.update(cx, |shell, cx| shell.set_locale(&code, window, cx));
                    },
                ));
            }
            menu
        },
    );

    let shell_entity = cx.entity();
    let tray_control = choice(
        "tray-mode",
        TRAY_MODES.map(|(_, key)| state.t(key)).to_vec(),
        TRAY_MODES.iter().position(|(mode, _)| *mode == state.config.tray_mode),
        "",
        move |ix, _, cx| {
            let mode = TRAY_MODES[ix].0;
            shell_entity.update(cx, |shell, cx| shell.set_tray_mode(mode, cx));
        },
    );

    let infinite_scroll = switch("infinite-scroll")
        .checked(state.config.discover.infinite_scroll)
        .on_click(cx.listener(|this, on: &bool, _, cx| {
            this.state.config.discover.infinite_scroll = *on;
            this.state.save_config();
            cx.notify();
        }));

    let themes_dir = state.paths().themes_dir();
    let open_themes = button("open-themes")
        .small()
        .ghost()
        .icon(small_icon(IconName::FolderOpen))
        .label(state.t("settings.themes_folder"))
        .on_click(move |_, _, cx| open_folder(&themes_dir, cx));

    v_flex()
        .gap(u(28.0))
        .child(
            v_flex()
                .gap(u(12.0))
                .child(
                    h_flex()
                        .justify_between()
                        .child(section_title(state.t("settings.theme"), p))
                        .child(open_themes),
                )
                .child(theme_cards(state, cx)),
        )
        .child(colors_section(shell, cx))
        .child(
            card(p)
                .child(setting_row(state.t("settings.size"), None, size, p))
                .child(setting_row(
                    state.t("settings.motion"),
                    Some(state.t("settings.motion_hint")),
                    motion,
                    p,
                ))
                .child(setting_row(state.t("settings.language"), None, language, p))
                .child(setting_row(
                    state.t("settings.infinite_scroll"),
                    Some(state.t("settings.infinite_scroll_hint")),
                    infinite_scroll,
                    p,
                ))
                .child(setting_row(
                    state.t("settings.tray"),
                    Some(state.t("settings.tray_hint")),
                    tray_control,
                    p,
                )),
        )
        .into_any_element()
}

/// Accent and surface color customization controls.
fn colors_section(
    shell: &XcVoxelShell,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let state = &shell.state;
    let p = state.palette;
    let customized = state.config.theme_colors.is_customized();

    let surface_mode = segmented(
        "surface-style",
        SURFACE_STYLES.map(|(_, key)| state.t(key)),
        SURFACE_STYLES
            .iter()
            .position(|(style, _)| *style == state.config.theme_colors.surface_style),
        p,
        cx.listener(|this, ix: &usize, window, cx| {
            this.set_surface_style(SURFACE_STYLES[*ix].0, window, cx);
        }),
    );

    let reset = customized.then(|| {
        button("reset-colors")
            .small()
            .ghost()
            .icon(small_icon(IconName::RotateCcw))
            .label(state.t("settings.colors_reset"))
            .on_click(cx.listener(|this, _, window, cx| this.reset_theme_colors(window, cx)))
    });

    let save_theme = customized.then(|| {
        let shell_entity = cx.entity();
        let prompt_title = state.t("settings.save_theme_title");
        let prompt_hint = state.t("settings.save_theme_hint");
        let prompt_placeholder = state.t("settings.save_theme_placeholder");
        let save_label = state.t("action.save");
        button("save-theme")
            .small()
            .icon(small_icon(IconName::Plus))
            .label(state.t("settings.save_theme"))
            .on_click(move |_, window, cx| {
                let shell = shell_entity.clone();
                let for_submit = shell_entity.clone();
                let prompt = dialogs::prompt::Prompt {
                    title: prompt_title.clone(),
                    explanation: Some(prompt_hint.clone()),
                    placeholder: prompt_placeholder.clone(),
                    confirm: save_label.clone(),
                    ..Default::default()
                };
                dialogs::prompt::open(
                    &shell,
                    prompt,
                    move |name, window, cx| {
                        for_submit.update(cx, |shell, cx| shell.save_custom_theme(name, window, cx))
                    },
                    window,
                    cx,
                );
            })
    });

    let custom_surface_row = (state.config.theme_colors.surface_style == SurfaceStyle::Custom)
        .then(|| {
            setting_row(
                state.t("settings.surface_color"),
                Some(state.t("settings.surface_color_hint")),
                surface_swatches(shell, cx),
                p,
            )
        });

    v_flex()
        .gap(u(12.0))
        .child(
            h_flex()
                .justify_between()
                .gap(u(12.0))
                .child(section_title(state.t("settings.colors"), p))
                .child(h_flex().gap(u(8.0)).children(reset).children(save_theme)),
        )
        .child(
            card(p)
                .child(setting_row(
                    state.t("settings.accent_color"),
                    Some(state.t("settings.accent_color_hint")),
                    accent_swatches(shell, cx),
                    p,
                ))
                .child(setting_row(
                    state.t("settings.surface_style"),
                    Some(state.t("settings.surface_style_hint")),
                    surface_mode,
                    p,
                ))
                .children(custom_surface_row),
        )
}

/// Swatches and custom color picker for the primary accent color.
pub fn accent_swatches(
    shell: &XcVoxelShell,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let state = &shell.state;
    let p = state.palette;
    let base_accent = &state.themes.get(&state.config.theme_id).colors.accent_aqua;
    let active_accent = state.config.theme_colors.accent.as_deref().unwrap_or(base_accent);

    let mut choices: Vec<(String, SharedString, Option<String>)> = Vec::new();
    let base_in_presets = ACCENT_PRESETS.iter().any(|hex| hex.eq_ignore_ascii_case(base_accent));
    if !base_in_presets {
        choices.push((base_accent.clone(), state.t("settings.theme_default"), None));
    }
    for (hex, key) in ACCENT_PRESETS.into_iter().zip(ACCENT_KEYS) {
        let value = (!hex.eq_ignore_ascii_case(base_accent)).then(|| hex.to_string());
        choices.push((hex.to_string(), state.t(key), value));
    }

    let is_custom = !choices.iter().any(|(hex, _, _)| hex.eq_ignore_ascii_case(active_accent));
    let featured: Vec<Hsla> = choices.iter().map(|(hex, _, _)| parse_hsla(hex)).collect();

    let swatches = choices.into_iter().enumerate().map(|(ix, (hex, label, value))| {
        let selected = active_accent.eq_ignore_ascii_case(&hex);
        color_swatch(
            ("accent-swatch", ix),
            &hex,
            label,
            selected,
            p,
            cx.listener(move |this, _, window, cx| {
                this.set_accent_color(value.clone(), window, cx);
            }),
        )
    });

    h_flex().flex_wrap().items_center().gap(u(6.0)).children(swatches).child(custom_color_button(
        &shell.accent_picker,
        state.t("settings.custom_color"),
        is_custom.then_some(active_accent),
        featured,
        p,
    ))
}

/// Swatches and custom color picker for the custom background base color.
fn surface_swatches(
    shell: &XcVoxelShell,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let state = &shell.state;
    let p = state.palette;
    let active_surface = state
        .config
        .theme_colors
        .surface
        .as_deref()
        .unwrap_or(&state.themes.get(&state.config.theme_id).colors.bg_base);
    let is_custom = !SURFACE_PRESETS.iter().any(|hex| hex.eq_ignore_ascii_case(active_surface));
    let featured: Vec<Hsla> = SURFACE_PRESETS.iter().map(|hex| parse_hsla(hex)).collect();

    let swatches =
        SURFACE_PRESETS.into_iter().zip(SURFACE_KEYS).enumerate().map(|(ix, (hex, key))| {
            let selected = active_surface.eq_ignore_ascii_case(hex);
            let value = hex.to_string();
            color_swatch(
                ("surface-swatch", ix),
                hex,
                state.t(key),
                selected,
                p,
                cx.listener(move |this, _, window, cx| {
                    this.set_surface_color(value.clone(), window, cx);
                }),
            )
        });

    h_flex().flex_wrap().items_center().gap(u(6.0)).children(swatches).child(custom_color_button(
        &shell.surface_picker,
        state.t("settings.custom_color"),
        is_custom.then_some(active_surface),
        featured,
        p,
    ))
}

fn color_swatch(
    id: (&'static str, usize),
    hex: &str,
    label: SharedString,
    selected: bool,
    p: XcPalette,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> Pressable {
    let fill = parse_hsla(hex);
    let check_ink = foreground_for(hex);
    let tooltip = label.clone();
    pressable(id, label, p)
        .aria_selected(selected)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(28.0))
        .rounded_full()
        .border_2()
        .when(selected, |el| el.border_color(p.accent_aqua))
        .hover_unless(selected, move |s| s.border_color(p.border_strong))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(u(20.0))
                .rounded_full()
                .bg(fill)
                .border_1()
                .border_color(p.border_strong)
                .when(selected, |el| {
                    el.child(Icon::new(IconName::Check).size(u(12.0)).text_color(check_ink))
                }),
        )
        .on_click(on_click)
}

fn custom_color_button(
    picker: &Entity<ColorPickerState>,
    label: SharedString,
    active_hex: Option<&str>,
    featured: Vec<Hsla>,
    p: XcPalette,
) -> impl IntoElement {
    let icon_color = active_hex.map_or(p.text_secondary, foreground_for);
    let control = ColorPicker::new(picker)
        .small()
        .anchor(Anchor::TopRight)
        .cursor_pointer()
        .accessibility_label(label.clone())
        .icon(Icon::new(IconName::Pipette).size(u(13.0)).text_color(icon_color))
        .featured_colors(featured);

    let inner = h_flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(20.0))
        .rounded_full()
        .border_1()
        .map(|el| match active_hex {
            Some(hex) => el.bg(parse_hsla(hex)).border_color(p.border_strong),
            None => el.bg(p.bg_elevated).border_color(p.border_default),
        })
        .child(control);

    let tooltip_text = match active_hex {
        Some(hex) => SharedString::from(format!("{label} ({hex})")),
        None => label,
    };

    h_flex()
        .id(("custom-color", picker.entity_id()))
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(28.0))
        .rounded_full()
        .border_2()
        .when(active_hex.is_some(), |el| el.border_color(p.accent_aqua))
        .hover_unless(active_hex.is_some(), move |s| s.border_color(p.border_strong))
        .tooltip(move |window, cx| Tooltip::new(tooltip_text.clone()).build(window, cx))
        .child(inner)
}

/// All themes to choose from.
pub fn theme_cards(
    state: &LauncherState,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let cards: Vec<_> =
        state.themes.list().iter().map(|theme| theme_card(state, theme, cx)).collect();
    div().grid().grid_cols(3).gap(u(14.0)).children(cards)
}

/// Miniature of the launcher in the theme's own colors.
fn theme_card(
    state: &LauncherState,
    theme: &ThemeManifest,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    let preview_manifest = if ThemeRegistry::is_bundled(&theme.id)
        && ThemeRegistry::is_bundled(&state.config.theme_id)
    {
        let preview_overrides = ThemeOverrides {
            accent: state.config.theme_colors.accent.clone(),
            surface_style: match state.config.theme_colors.surface_style {
                SurfaceStyle::Tint => SurfaceStyle::Tint,
                _ => SurfaceStyle::Theme,
            },
            surface: None,
        };
        theme.with_overrides(&preview_overrides)
    } else {
        theme.clone()
    };
    let t = XcPalette::from_manifest(&preview_manifest);
    let selected = theme.id == state.config.theme_id;
    let is_user = state.themes.is_user(&theme.id);
    let id = theme.id.clone();
    let name = SharedString::from(theme.name.clone());
    let block = |width: f32, height: f32, color| {
        div().flex_none().w(u(width)).h(u(height)).rounded(u(3.0)).bg(color)
    };

    // Content is not clipped to rounded corners, so the frame's corners are rounded to match.
    let corner = p.radius_md - px(2.0);
    let preview = h_flex()
        .h(u(104.0))
        .w_full()
        .items_start()
        .rounded_t(corner)
        .overflow_hidden()
        .bg(t.bg_void)
        .child(
            v_flex()
                .flex_none()
                .w(u(26.0))
                .pt(u(20.0))
                .gap(u(6.0))
                .items_center()
                .child(block(12.0, 12.0, t.accent_aqua))
                .child(block(12.0, 12.0, t.bg_elevated))
                .child(block(12.0, 12.0, t.bg_elevated)),
        )
        .child(
            v_flex()
                .flex_1()
                .h(u(90.0))
                .mt(u(14.0))
                .p(u(9.0))
                .gap(u(7.0))
                .rounded_tl(u(7.0))
                .bg(t.bg_base)
                .child(
                    h_flex()
                        .w_full()
                        .h(u(30.0))
                        .px(u(7.0))
                        .rounded(u(4.0))
                        .justify_between()
                        .bg(t.bg_surface)
                        .child(block(44.0, 6.0, t.text_secondary))
                        .child(block(22.0, 11.0, t.status_play)),
                )
                .child(
                    h_flex()
                        .gap(u(6.0))
                        .child(block(32.0, 24.0, t.bg_input))
                        .child(block(32.0, 24.0, t.bg_elevated))
                        .child(block(32.0, 24.0, t.bg_elevated)),
                ),
        );

    let user_menu = is_user.then(|| {
        let shell = cx.entity();
        let theme_id = id.clone();
        let delete_label = state.t("action.delete");
        let confirm_title = state.tf("settings.delete_theme_title", &[("name", &theme.name)]);
        let confirm_body = state.t("settings.delete_theme_body");
        let cancel_label = state.t("action.cancel");
        Menu::new(move |menu, _, _| {
            let (shell, theme_id) = (shell.clone(), theme_id.clone());
            let (title, body, ok, cancel) = (
                confirm_title.clone(),
                confirm_body.clone(),
                delete_label.clone(),
                cancel_label.clone(),
            );
            menu.item(
                MenuItem::new(delete_label.clone())
                    .icon(small_icon(IconName::Trash))
                    .danger(p)
                    .on_click(move |_, window, cx| {
                        let (shell, theme_id) = (shell.clone(), theme_id.clone());
                        dialogs::confirm(
                            title.clone(),
                            body.clone(),
                            ok.clone(),
                            cancel.clone(),
                            move |window, cx| {
                                shell.update(cx, |shell, cx| {
                                    shell.delete_user_theme(&theme_id, window, cx);
                                });
                            },
                            window,
                            cx,
                        );
                    }),
            )
        })
    });

    let more = user_menu.as_ref().map(|menu| {
        menu.behind(
            more_button(SharedString::from(format!("theme-more-{id}")), state).small(),
            Anchor::TopRight,
        )
    });

    let card = pressable(SharedString::from(format!("theme-{id}")), name.clone(), p)
        .aria_selected(selected)
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(p.radius_md)
        .overflow_hidden()
        .bg(p.bg_surface)
        .border_2()
        .when(selected, |el| el.border_color(p.accent_aqua))
        .hover_unless(selected, move |s| s.border_color(p.border_strong))
        .child(preview)
        .child(
            h_flex()
                .h(u(42.0))
                .px(u(12.0))
                .gap(u(6.0))
                .justify_between()
                .child(div().min_w_0().truncate().child(name))
                .child(
                    h_flex()
                        .flex_none()
                        .gap(u(4.0))
                        .when(selected, |el| {
                            el.child(small_icon(IconName::Check).text_color(p.accent_aqua))
                        })
                        .children(more),
                ),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.select_theme(&id, window, cx);
        }));

    match user_menu {
        Some(menu) => menu.on(card).into_any_element(),
        None => card.into_any_element(),
    }
}

/// One part of the options that apply to all games.
pub fn game_options(
    shell: &XcVoxelShell,
    section: GameSection,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let state = &shell.state;
    shell.game_options.update(cx, |view, _| view.show(section));
    let current = state.config.default_graphics_backend;
    let graphics = (section == GameSection::Game).then(|| {
        let control = segmented(
            "default-graphics",
            GRAPHICS_OPTIONS.map(|(_, key)| state.t(key)),
            GRAPHICS_OPTIONS.iter().position(|(backend, _)| *backend == current),
            state.palette,
            cx.listener(|this, ix: &usize, _, cx| {
                this.state.config.default_graphics_backend = GRAPHICS_OPTIONS[*ix].0;
                this.state.save_config();
                cx.notify();
            }),
        );
        let explanation = Some(state.t("instance.settings_graphics_hint"));
        card(state.palette).child(setting_row(
            state.t("settings.graphics"),
            explanation,
            control,
            state.palette,
        ))
    });
    let proxy = (section == GameSection::Advanced).then(|| proxy_section(shell, cx));
    v_flex()
        .gap(u(28.0))
        .child(shell.game_options.clone())
        .children(graphics)
        .children(proxy)
        .into_any_element()
}

fn proxy_section(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement + use<> {
    let state = &shell.state;
    let p = state.palette;
    let kind = shell.proxy_kind;
    let is_manual = matches!(kind, ProxyKind::Http | ProxyKind::Socks5);

    let mode_control = segmented(
        "proxy-kind",
        PROXY_KINDS.map(|(_, key)| state.t(key)),
        PROXY_KINDS.iter().position(|(k, _)| *k == kind),
        p,
        cx.listener(|this, ix: &usize, _, cx| {
            this.set_proxy_kind(PROXY_KINDS[*ix].0, cx);
        }),
    );

    let host_port_row = is_manual.then(|| {
        setting_row(
            state.t("proxy.host"),
            None,
            h_flex()
                .gap(u(8.0))
                .child(div().w(u(220.0)).child(Input::new(&shell.proxy_host)))
                .child(
                    div()
                        .w(u(96.0))
                        .child(Input::new(&shell.proxy_port).aria_label(state.t("proxy.port"))),
                ),
            p,
        )
    });

    let user_row = is_manual.then(|| {
        setting_row(
            state.t("proxy.username"),
            Some(state.t("proxy.username_hint")),
            div().w(u(240.0)).child(Input::new(&shell.proxy_user)),
            p,
        )
    });

    let pass_row = is_manual.then(|| {
        let hint_key =
            if state.proxy_has_password { "proxy.password_saved" } else { "proxy.password_hint" };
        let clear = state.proxy_has_password.then(|| {
            button("clear-proxy-pass")
                .small()
                .ghost()
                .label(state.t("proxy.password_clear"))
                .on_click(cx.listener(|this, _, window, cx| this.clear_proxy_password(window, cx)))
        });
        setting_row(
            state.t("proxy.password"),
            Some(state.t(hint_key)),
            h_flex()
                .gap(u(8.0))
                .child(div().w(u(220.0)).child(Input::new(&shell.proxy_pass).mask_toggle()))
                .children(clear),
            p,
        )
    });

    let apply_mc_row = (kind != ProxyKind::None).then(|| {
        setting_row(
            state.t("proxy.apply_minecraft"),
            Some(state.t("proxy.apply_minecraft_hint")),
            switch("proxy-minecraft")
                .accessibility_label(state.t("proxy.apply_minecraft"))
                .checked(state.config.proxy.apply_to_minecraft)
                .on_click(cx.listener(|this, on: &bool, _, cx| {
                    this.set_proxy_apply_to_minecraft(*on, cx);
                })),
            p,
        )
    });

    let actions_row = is_manual.then(|| {
        let test_label =
            if state.proxy_testing { state.t("proxy.testing") } else { state.t("proxy.test") };
        card_row(p)
            .justify_end()
            .gap(u(8.0))
            .child(
                button("test-proxy")
                    .label(test_label)
                    .disabled(state.proxy_testing)
                    .on_click(cx.listener(|this, _, _, cx| this.test_proxy(cx))),
            )
            .child(
                button("save-proxy")
                    .primary()
                    .label(state.t("action.save"))
                    .on_click(cx.listener(|this, _, window, cx| this.save_proxy(window, cx))),
            )
    });

    v_flex().gap(u(12.0)).child(section_title(state.t("proxy.title"), p)).child(
        card(p)
            .child(setting_row(
                state.t("proxy.mode"),
                Some(state.t("proxy.mode_hint")),
                mode_control,
                p,
            ))
            .children(host_port_row)
            .children(user_row)
            .children(pass_row)
            .children(apply_mc_row)
            .children(actions_row),
    )
}

pub fn storage(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let root = state.paths().root().to_path_buf();
    let explanation = state.t(if state.paths().is_portable() {
        "settings.data_portable"
    } else {
        "settings.data_installed"
    });

    let parallel = segmented(
        "parallel",
        PARALLEL_DOWNLOADS.map(|n| n.to_string().into()),
        PARALLEL_DOWNLOADS.iter().position(|n| *n == state.config.max_concurrent_downloads),
        p,
        cx.listener(|this, ix: &usize, _, cx| {
            this.state.config.max_concurrent_downloads = PARALLEL_DOWNLOADS[*ix];
            this.state.save_config();
            cx.notify();
        }),
    );

    let delete = |id: &'static str, bytes: Option<u64>| match bytes {
        None => Err(hint(state.t("settings.counting"), p)),
        Some(0) => Err(hint(state.t("settings.nothing_there"), p)),
        Some(bytes) => {
            let label = state.tf("settings.delete_size", &[("size", &format::bytes(bytes))]);
            Ok(button(id).label(label))
        }
    };
    let cache = delete("clear-cache", state.removable.map(|removable| removable.cache))
        .map(|button| button.on_click(cx.listener(|this, _, _, cx| this.clear_cache(cx))));
    let unused = delete("delete-unused", state.removable.map(|removable| removable.unused_files))
        .map(|button| {
            button
                .disabled(shell.is_busy(cx))
                .on_click(cx.listener(|this, _, _, cx| this.delete_unused_files(cx)))
        });
    let [cache, unused] = [cache, unused].map(|control| match control {
        Ok(button) => button.into_any_element(),
        Err(hint) => hint.into_any_element(),
    });

    let watched = state
        .config
        .download_folder
        .clone()
        .or_else(|| backend::launcher(cx).download_folder())
        .map(|folder| folder.display().to_string())
        .unwrap_or_default();
    let shell_entity = cx.entity();
    let pick_downloads =
        button("pick-downloads").label(state.t("action.change")).on_click(move |_, window, cx| {
            let shell = shell_entity.clone();
            pick_folder(window, cx, move |folder, _, cx| {
                shell.update(cx, |shell, cx| {
                    shell.state.config.download_folder = Some(folder);
                    shell.state.save_config();
                    cx.notify();
                });
            });
        });

    v_flex()
        .gap(u(20.0))
        .child(
            card(p).child(
                card_row(p)
                    .gap(u(24.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(u(2.0))
                            .child(state.t("settings.data_folder"))
                            .child(hint(explanation, p))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(u(13.0))
                                    .text_color(p.text_secondary)
                                    .child(root.display().to_string()),
                            ),
                    )
                    .child(
                        button("open-data")
                            .icon(Icon::new(IconName::FolderOpen))
                            .label(state.t("action.open"))
                            .on_click(move |_, _, cx| open_folder(&root, cx)),
                    ),
            ),
        )
        .child(
            card(p)
                .child(setting_row(
                    state.t("settings.hardlinks"),
                    Some(state.t("settings.hardlinks_hint")),
                    switch("hardlinks")
                        .accessibility_label(state.t("settings.hardlinks"))
                        .checked(state.config.use_hardlinks)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.state.config.use_hardlinks = *checked;
                            this.state.save_config();
                            cx.notify();
                        })),
                    p,
                ))
                .child(setting_row(
                    state.t("settings.cache"),
                    Some(state.t("settings.cache_hint")),
                    cache,
                    p,
                ))
                .child(setting_row(
                    state.t("settings.unused"),
                    Some(state.t("settings.unused_hint")),
                    unused,
                    p,
                ))
                .child(setting_row(
                    state.t("settings.parallel"),
                    Some(state.t("settings.parallel_hint")),
                    parallel,
                    p,
                )),
        )
        .child(
            card(p).child(
                card_row(p)
                    .gap(u(24.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(u(2.0))
                            .child(state.t("settings.download_folder"))
                            .child(hint(state.t("settings.download_folder_hint"), p))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(u(13.0))
                                    .text_color(p.text_secondary)
                                    .child(watched),
                            ),
                    )
                    .child(pick_downloads),
            ),
        )
        .child(screenshot_upload_section(shell, cx))
        .child(instances_storage_section(state, cx))
        .into_any_element()
}

fn screenshot_upload_section(
    shell: &XcVoxelShell,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let state = &shell.state;
    let p = state.palette;
    let kind = state.config.screenshot_upload.kind;
    let is_custom = kind == ScreenshotUploadKind::CustomHttp;
    let needs_config = kind != ScreenshotUploadKind::None;

    let mode = segmented(
        "upload-kind",
        UPLOAD_KINDS.map(|(_, key)| state.t(key)),
        UPLOAD_KINDS.iter().position(|(k, _)| *k == kind),
        p,
        cx.listener(|this, ix: &usize, _, cx| {
            this.set_upload_kind(UPLOAD_KINDS[*ix].0, cx);
        }),
    );

    let endpoint_row = is_custom.then(|| {
        setting_row(
            state.t("upload.endpoint"),
            Some(state.t("upload.endpoint_hint")),
            div().w(u(320.0)).child(Input::new(&shell.upload_endpoint)),
            p,
        )
    });
    let field_row = is_custom.then(|| {
        setting_row(
            state.t("upload.field_name"),
            Some(state.t("upload.field_name_hint")),
            div().w(u(200.0)).child(Input::new(&shell.upload_field)),
            p,
        )
    });
    let json_path_row = is_custom.then(|| {
        setting_row(
            state.t("upload.json_path"),
            Some(state.t("upload.json_path_hint")),
            div().w(u(240.0)).child(Input::new(&shell.upload_json_path)),
            p,
        )
    });
    let header_row = is_custom.then(|| {
        setting_row(
            state.t("upload.auth_header"),
            Some(state.t("upload.auth_header_hint")),
            div().w(u(240.0)).child(Input::new(&shell.upload_header)),
            p,
        )
    });

    let secret_row = needs_config.then(|| {
        let label_key = match kind {
            ScreenshotUploadKind::ImgBb => "upload.imgbb_key",
            ScreenshotUploadKind::Imgur => "upload.imgur_key",
            _ => "upload.secret",
        };
        let hint_key = if state.upload_has_secret {
            "upload.secret_saved"
        } else {
            match kind {
                ScreenshotUploadKind::ImgBb => "upload.imgbb_hint",
                ScreenshotUploadKind::Imgur => "upload.imgur_hint",
                _ => "upload.secret_hint",
            }
        };
        let clear = state.upload_has_secret.then(|| {
            button("clear-upload-secret")
                .small()
                .ghost()
                .label(state.t("proxy.password_clear"))
                .on_click(cx.listener(|this, _, window, cx| this.clear_upload_secret(window, cx)))
        });
        setting_row(
            state.t(label_key),
            Some(state.t(hint_key)),
            h_flex()
                .gap(u(8.0))
                .child(div().w(u(240.0)).child(Input::new(&shell.upload_secret).mask_toggle()))
                .children(clear),
            p,
        )
    });

    let save_row = needs_config.then(|| {
        card_row(p).justify_end().child(
            button("save-upload").primary().label(state.t("action.save")).on_click(
                cx.listener(|this, _, window, cx| this.save_screenshot_upload(window, cx)),
            ),
        )
    });

    v_flex().gap(u(10.0)).child(section_title(state.t("upload.title"), p)).child(
        card(p)
            .child(setting_row(
                state.t("upload.service"),
                Some(state.t("upload.service_hint")),
                mode,
                p,
            ))
            .children(endpoint_row)
            .children(field_row)
            .children(json_path_row)
            .children(header_row)
            .children(secret_row)
            .children(save_row),
    )
}

fn instances_storage_section(
    state: &LauncherState,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    let body: AnyElement = match &state.instance_storage {
        None => card(p)
            .child(card_row(p).child(hint(state.t("settings.counting"), p)))
            .into_any_element(),
        Some(list) if list.is_empty() => card(p)
            .child(card_row(p).child(hint(state.t("storage.instances_empty"), p)))
            .into_any_element(),
        Some(list) => {
            let aggregate = list.iter().fold(
                InstanceStorage {
                    instance_id: String::new(),
                    name: String::new(),
                    total: 0,
                    mods: 0,
                    worlds: 0,
                    packs: 0,
                    screenshots: 0,
                    other: 0,
                },
                |mut acc, entry| {
                    acc.total += entry.total;
                    acc.mods += entry.mods;
                    acc.worlds += entry.worlds;
                    acc.packs += entry.packs;
                    acc.screenshots += entry.screenshots;
                    acc.other += entry.other;
                    acc
                },
            );
            let total_segments = storage_segments(&aggregate, state);
            let summary = state.tf(
                "storage.instances_total",
                &[("size", &format::bytes(aggregate.total)), ("n", &list.len().to_string())],
            );
            let header = v_flex()
                .w_full()
                .px(u(18.0))
                .py(u(14.0))
                .gap(u(10.0))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(hint(summary, p))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(format::bytes(aggregate.total)),
                        ),
                )
                .child(storage_bar("all-inst-storage", &total_segments, 10.0, p))
                .when(!total_segments.is_empty(), |el| {
                    el.child(storage_legend(&total_segments, p))
                });
            let rows = list.iter().enumerate().map(|(ix, entry)| {
                let id = entry.instance_id.clone();
                let segments = storage_segments(entry, state);
                let detail: Vec<String> = segments
                    .iter()
                    .map(|seg| format!("{}: {}", seg.label, format::bytes(seg.bytes)))
                    .collect();
                let detail = if detail.is_empty() {
                    state.t("settings.nothing_there")
                } else {
                    detail.join(" · ").into()
                };
                let size_text = format::bytes(entry.total);
                card_row(p)
                    .id(("inst-storage", ix))
                    .gap(u(16.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(u(5.0))
                            .child(div().truncate().child(entry.name.clone()))
                            .child(storage_bar(format!("inst-row-{ix}"), &segments, 6.0, p))
                            .child(hint(detail, p).truncate()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(u(13.0))
                            .text_color(p.text_secondary)
                            .child(size_text),
                    )
                    .child(
                        button(("open-inst-storage", ix))
                            .small()
                            .ghost()
                            .label(state.t("action.open"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_instance_default(&id, cx);
                            })),
                    )
            });
            card(p).child(header).children(rows).into_any_element()
        }
    };
    v_flex().gap(u(10.0)).child(section_title(state.t("storage.instances"), p)).child(body)
}
