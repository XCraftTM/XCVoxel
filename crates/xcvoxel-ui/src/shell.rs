use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, TitleBar};
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, Window, div, linear_color_stop, linear_gradient, px};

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
        let search_hint = SharedString::from(self.state.t("search.placeholder").to_string());
        let status_text = SharedString::from(self.state.t("status.idle").to_string());

        TitleBar::new().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .pr_2()
                .gap_3()
                // Left brand mark
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .size(px(20.0))
                                .rounded(px(5.0))
                                .bg(linear_gradient(
                                    135.0,
                                    linear_color_stop(p.accent_aqua, 0.0),
                                    linear_color_stop(p.accent_blue, 1.0),
                                ))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.0))
                                .font_weight(gpui_kit::FontWeight::EXTRA_BOLD)
                                .text_color(p.text_on_accent)
                                .child("XC"),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child("XCVoxel"),
                        )
                        .when(self.state.paths.is_portable(), |el| {
                            el.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(p.accent_aqua_soft)
                                    .text_size(px(10.0))
                                    .text_color(p.accent_aqua)
                                    .child("PORTABLE"),
                            )
                        }),
                )
                // Center command search trigger
                .child(
                    div()
                        .id("titlebar-search")
                        .flex()
                        .items_center()
                        .gap_2()
                        .w(px(320.0))
                        .px(px(10.0))
                        .py(px(3.5))
                        .rounded(px(6.0))
                        .bg(p.bg_surface)
                        .border_1()
                        .border_color(p.border_subtle)
                        .hover(move |s| s.border_color(p.border_strong))
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.active_tab = NavTab::Discover;
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Search).size(px(12.0)))
                        .child(search_hint),
                )
                // Right pills: task status + account placeholder
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .px(px(8.0))
                                .py(px(2.5))
                                .rounded(px(999.0))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_subtle)
                                .text_size(px(11.0))
                                .text_color(p.text_secondary)
                                .child(div().size(px(6.0)).rounded_full().bg(p.status_play))
                                .child(status_text),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .px(px(8.0))
                                .py(px(2.5))
                                .rounded(px(999.0))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_subtle)
                                .text_size(px(11.0))
                                .text_color(p.text_primary)
                                .child(
                                    Icon::new(IconName::User)
                                        .size(px(12.0))
                                        .text_color(p.accent_aqua),
                                )
                                .child("Account (Phase 1)"),
                        ),
                ),
        )
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;
        let rail_w = px(64.0 * self.state.density_scale().clamp(0.95, 1.15));

        let top_items = [
            (NavTab::Play, IconName::House, "nav.play"),
            (NavTab::Discover, IconName::Compass, "nav.discover"),
            (NavTab::Skins, IconName::User, "nav.skins"),
            (NavTab::Stores, IconName::Layers, "nav.stores"),
            (NavTab::Downloads, IconName::Download, "nav.downloads"),
        ];

        let pinned: Vec<_> =
            self.state.instances.iter().filter(|i| i.pinned).take(4).cloned().collect();

        div()
            .w(rail_w)
            .h_full()
            .bg(p.bg_void)
            .border_r_1()
            .border_color(p.border_subtle)
            .py_3()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .w_full()
                    .children(top_items.into_iter().map(|(tab, icon, label_key)| {
                        self.render_rail_button(tab, icon, label_key, cx)
                    }))
                    .when(!pinned.is_empty(), |el| {
                        el.child(div().w(px(28.0)).h(px(1.0)).my_2().bg(p.border_subtle)).children(
                            pinned.into_iter().map(|inst| {
                                let initials: String = inst
                                    .name
                                    .split_whitespace()
                                    .filter_map(|w| w.chars().next())
                                    .take(2)
                                    .collect();
                                let name_for_banner = inst.name.clone();
                                div()
                                    .id(SharedString::from(format!("rail-pin-{}", inst.id)))
                                    .size(px(36.0))
                                    .rounded(px(p.radius_sm))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_default)
                                    .hover(move |s| s.bg(p.bg_elevated).border_color(p.accent_aqua))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.0))
                                    .font_weight(gpui_kit::FontWeight::BOLD)
                                    .text_color(p.accent_aqua)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state.active_tab = NavTab::Play;
                                        this.state.status_banner = Some(format!(
                                            "Selected pinned instance \"{name_for_banner}\""
                                        ));
                                        cx.notify();
                                    }))
                                    .child(initials.to_uppercase())
                            }),
                        )
                    }),
            )
            .child(self.render_rail_button(
                NavTab::Settings,
                IconName::Settings,
                "nav.settings",
                cx,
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
            .h(px(44.0))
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
                        .w(px(3.0))
                        .h(px(22.0))
                        .rounded_r(px(3.0))
                        .bg(p.accent_aqua),
                )
            })
            .child(
                div()
                    .size(px(40.0))
                    .rounded(px(p.radius_md))
                    .bg(if active { p.accent_aqua_soft } else { gpui_kit::transparent_black() })
                    .hover(move |s| s.bg(if active { p.accent_aqua_soft } else { p.bg_surface }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(if active { p.accent_aqua } else { p.text_secondary })
                    .child(Icon::new(icon).size(px(19.0))),
            )
    }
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
                "Manage local Minecraft skins, Classic/Slim models, capes, and Mojang profile sync.",
                "Scheduled for Phase 5 (Skins & Capes)",
            )
            .into_any_element(),
            NavTab::Stores => views::stores::render_stores(self, cx).into_any_element(),
            NavTab::Downloads => views::placeholder::render_placeholder(
                self,
                IconName::Download,
                self.state.t("nav.downloads"),
                "Parallel HTTP/2 download queue, per-host rate limits, CAS blob cache metrics, and CurseForge browser-assist queue.",
                "Scheduled for Phase 1 & Phase 3 (xcvoxel-net)",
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
                                    .px_5()
                                    .py_2()
                                    .bg(p.bg_elevated)
                                    .border_b_1()
                                    .border_color(p.border_default)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(p.accent_aqua)
                                            .child(msg),
                                    )
                                    .child(
                                        div()
                                            .id("dismiss-banner")
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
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
