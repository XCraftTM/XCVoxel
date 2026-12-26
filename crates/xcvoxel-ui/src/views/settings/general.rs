//! Appearance, games and storage.

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, div, px};
use xcvoxel_core::{Motion, ThemeManifest, UiDensity};

use crate::backend;
use crate::components::{
    Disableable as _, HoverUnless as _, MenuItem, button, card, card_row, hint, pressable,
    section_title, segmented, setting_row, small_icon, switch, u,
};
use crate::dialogs::pick_folder;
use crate::format;
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::theme_bridge::XcPalette;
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

const PARALLEL_DOWNLOADS: [u8; 4] = [8, 16, 32, 64];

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

    v_flex()
        .gap(u(28.0))
        .child(
            v_flex()
                .gap(u(12.0))
                .child(section_title(state.t("settings.theme"), p))
                .child(theme_cards(state, cx)),
        )
        .child(
            card(p)
                .child(setting_row(state.t("settings.size"), None, size, p))
                .child(setting_row(
                    state.t("settings.motion"),
                    Some(state.t("settings.motion_hint")),
                    motion,
                    p,
                ))
                .child(setting_row(state.t("settings.language"), None, language, p)),
        )
        .into_any_element()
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
    let t = XcPalette::from_manifest(theme);
    let selected = theme.id == state.config.theme_id;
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

    pressable(SharedString::from(format!("theme-{id}")), name.clone(), p)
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
                .gap(u(8.0))
                .justify_between()
                .child(div().min_w_0().truncate().child(name))
                .when(selected, |el| {
                    el.child(small_icon(IconName::Check).text_color(p.accent_aqua))
                }),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.state.config.theme_id = id.clone();
            this.apply_appearance(window, cx);
        }))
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
    v_flex().gap(u(28.0)).child(shell.game_options.clone()).children(graphics).into_any_element()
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
        .into_any_element()
}
