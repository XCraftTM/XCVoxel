use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, TitleBar};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, Window, div, px};

use crate::state::{LauncherState, NavTab};
use crate::theme_bridge::apply_theme;
use crate::views;

/// Root native GPUI desktop shell for XCVoxel.
pub struct XcVoxelShell {
    pub state: LauncherState,
}

impl XcVoxelShell {
    pub fn new(state: LauncherState) -> Self {
        Self { state }
    }

    pub fn select_theme(&mut self, theme_id: &str, cx: &mut Context<Self>) {
        self.state.config.theme_id = theme_id.to_string();
        let manifest = self.state.themes.get(theme_id).clone();
        self.state.palette = apply_theme(&manifest, cx);
        self.state.save_config();
        cx.notify();
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;
        let mono = cx.theme().mono_font_family.clone();
        let search_label = SharedString::from(self.state.t("search.placeholder").to_string());
        let status_label = SharedString::from(self.state.t("status.idle").to_string());
        let sign_in_label = SharedString::from(self.state.t("account.sign_in").to_string());
        let portable_label = SharedString::from(self.state.t("status.portable").to_string());

        TitleBar::new().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .pr(px(8.0))
                .gap(px(16.0))
                // Left: flat geometric voxel mark + wordmark
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .size(px(16.0))
                                .rounded(px(4.0))
                                .bg(p.accent_aqua)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().size(px(6.0)).rounded(px(1.5)).bg(p.bg_void)),
                        )
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child("XCVoxel"),
                        )
                        .when(self.state.paths.is_portable(), |el| {
                            el.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .font_family(mono.clone())
                                    .text_size(px(11.0))
                                    .text_color(p.text_secondary)
                                    .child(portable_label),
                            )
                        }),
                )
                // Center: recessed search trigger with monospace keycaps
                .child(
                    div()
                        .id("titlebar-search")
                        .flex()
                        .items_center()
                        .justify_between()
                        .w(px(320.0))
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(p.radius_md))
                        .bg(p.bg_surface)
                        .border_1()
                        .border_color(p.border_subtle)
                        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_default))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.active_tab = NavTab::Discover;
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(13.0))
                                .text_color(p.text_muted)
                                .child(Icon::new(IconName::Search).size(px(14.0)))
                                .child(search_label),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(keycap("Ctrl", mono.clone(), p))
                                .child(keycap("K", mono, p)),
                        ),
                )
                // Right: quiet status readout + sign-in link (no glowing pills)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.0))
                                .text_color(p.text_secondary)
                                .child(div().size(px(6.0)).rounded_full().bg(p.status_play))
                                .child(status_label),
                        )
                        .child(div().w(px(1.0)).h(px(14.0)).bg(p.border_subtle))
                        .child(
                            div()
                                .id("titlebar-account")
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .h(px(26.0))
                                .rounded(px(p.radius_sm))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .hover(move |s| s.bg(p.bg_surface).text_color(p.text_primary))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.active_tab = NavTab::Settings;
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::User).size(px(14.0)))
                                .child(sign_in_label),
                        ),
                ),
        )
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;
        let mono = cx.theme().mono_font_family.clone();

        let top_items = [
            (NavTab::Play, IconName::House, "nav.play"),
            (NavTab::Discover, IconName::Compass, "nav.discover"),
            (NavTab::Skins, IconName::User, "nav.skins"),
            (NavTab::Stores, IconName::Layers, "nav.stores"),
            (NavTab::Downloads, IconName::Download, "nav.downloads"),
        ];

        let pinned: Vec<_> =
            self.state.instances.iter().filter(|i| i.pinned).take(5).cloned().collect();

        div()
            .w(px(64.0))
            .h_full()
            .bg(p.bg_void)
            .border_r_1()
            .border_color(p.border_subtle)
            .py(px(12.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .w_full()
                    .children(top_items.into_iter().map(|(tab, icon, label_key)| {
                        self.render_rail_button(tab, icon, label_key, cx)
                    }))
                    .when(!pinned.is_empty(), |el| {
                        el.child(div().w(px(24.0)).h(px(1.0)).my(px(8.0)).bg(p.border_subtle))
                            .children(pinned.into_iter().map(|inst| {
                                let initials: String = inst
                                    .name
                                    .split_whitespace()
                                    .filter_map(|w| w.chars().next())
                                    .take(2)
                                    .collect();
                                let name_for_banner = inst.name.clone();
                                let mono_inner = mono.clone();
                                div()
                                    .id(SharedString::from(format!("rail-pin-{}", inst.id)))
                                    .size(px(36.0))
                                    .rounded(px(p.radius_md))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .hover(move |s| {
                                        s.bg(p.bg_elevated)
                                            .border_color(p.border_default)
                                            .text_color(p.text_primary)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(mono_inner)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_secondary)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state.active_tab = NavTab::Play;
                                        this.state.status_banner =
                                            Some(format!("Selected {name_for_banner}"));
                                        cx.notify();
                                    }))
                                    .child(initials.to_uppercase())
                            }))
                    }),
            )
            .child(div().flex().flex_col().items_center().gap(px(4.0)).w_full().child(
                self.render_rail_button(NavTab::Settings, IconName::Settings, "nav.settings", cx),
            ))
    }

    fn render_rail_button(
        &self,
        tab: NavTab,
        icon: IconName,
        label_key: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.state.palette;
        let active = self.state.active_tab == tab;
        let id = SharedString::from(format!("rail-{label_key}"));

        div()
            .id(id)
            .relative()
            .w_full()
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.active_tab = tab;
                cx.notify();
            }))
            .when(active, |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .w(px(2.0))
                        .h(px(18.0))
                        .rounded_r(px(2.0))
                        .bg(p.accent_aqua),
                )
            })
            .child(
                div()
                    .size(px(36.0))
                    .rounded(px(p.radius_md))
                    .bg(if active { p.bg_elevated } else { gpui_kit::transparent_black() })
                    .border_1()
                    .border_color(if active {
                        p.border_default
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .hover(move |s| {
                        s.bg(if active { p.bg_elevated } else { p.bg_surface })
                            .text_color(p.text_primary)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(if active { p.text_primary } else { p.text_muted })
                    .child(Icon::new(icon).size(px(18.0))),
            )
    }
}

fn keycap(
    label: &'static str,
    mono: SharedString,
    p: crate::theme_bridge::XcPalette,
) -> impl IntoElement {
    div()
        .px(px(5.0))
        .h(px(18.0))
        .rounded(px(4.0))
        .bg(p.bg_input)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .items_center()
        .justify_center()
        .font_family(mono)
        .text_size(px(11.0))
        .text_color(p.text_secondary)
        .child(label)
}

impl Render for XcVoxelShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;

        let active_page = match self.state.active_tab {
            NavTab::Play => views::play::render_play(self, cx).into_any_element(),
            NavTab::Discover => views::discover::render_discover(self, cx).into_any_element(),
            NavTab::Skins => views::placeholder::render_placeholder(
                self,
                IconName::User,
                self.state.t("nav.skins"),
                "No skins saved yet",
                "Sign in with a Minecraft account to manage skins, arm models, and capes from your local library",
            )
            .into_any_element(),
            NavTab::Stores => views::stores::render_stores(self, cx).into_any_element(),
            NavTab::Downloads => views::placeholder::render_placeholder(
                self,
                IconName::Download,
                self.state.t("nav.downloads"),
                "No active transfers",
                "Game assets, Java runtimes, and mod downloads appear here with live progress and checksum status",
            )
            .into_any_element(),
            NavTab::Settings => views::settings::render_settings(self, cx).into_any_element(),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(p.bg_base)
            .text_color(p.text_primary)
            .child(self.render_title_bar(cx))
            .child(
                div().flex().flex_1().min_h_0().child(self.render_rail(cx)).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .bg(p.bg_base)
                        .when_some(self.state.status_banner.clone(), |el, msg| {
                            el.child(
                                div()
                                    .px(px(24.0))
                                    .h(px(36.0))
                                    .bg(p.bg_surface)
                                    .border_b_1()
                                    .border_color(p.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .size(px(6.0))
                                                    .rounded_full()
                                                    .bg(p.accent_aqua),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .text_color(p.text_primary)
                                                    .child(msg),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("dismiss-banner")
                                            .text_size(px(12.0))
                                            .text_color(p.text_muted)
                                            .hover(move |s| s.text_color(p.text_primary))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.state.status_banner = None;
                                                cx.notify();
                                            }))
                                            .child("Dismiss"),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .id("main-scroll-area")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(active_page),
                        ),
                ),
            )
    }
}
