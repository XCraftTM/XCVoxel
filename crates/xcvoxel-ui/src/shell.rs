use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, TitleBar};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, Window, div, px};

use crate::state::{LauncherState, NavTab, SettingsSection};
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
        let can_back = !self.state.nav_back.is_empty();
        let can_fwd = !self.state.nav_forward.is_empty();
        let sign_in_label = SharedString::from(self.state.t("account.sign_in").to_string());

        TitleBar::new().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .pr(px(8.0))
                // Left: flat voxel mark + XCVoxel + quiet back/forward
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .size(px(15.0))
                                .rounded(px(4.0))
                                .bg(p.accent_aqua)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().size(px(5.0)).rounded(px(1.5)).bg(p.bg_void)),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child("XCVoxel"),
                        )
                        .when(can_back || can_fwd, |el| {
                            el.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .pl(px(4.0))
                                    .child(
                                        div()
                                            .id("nav-back")
                                            .size(px(22.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(if can_back {
                                                p.text_secondary
                                            } else {
                                                p.border_strong
                                            })
                                            .when(can_back, |b| {
                                                b.cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(p.bg_surface)
                                                            .text_color(p.text_primary)
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.state.go_back();
                                                        cx.notify();
                                                    }))
                                            })
                                            .child(Icon::new(IconName::ArrowLeft).size(px(13.0))),
                                    )
                                    .child(
                                        div()
                                            .id("nav-forward")
                                            .size(px(22.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(if can_fwd {
                                                p.text_secondary
                                            } else {
                                                p.border_strong
                                            })
                                            .when(can_fwd, |b| {
                                                b.cursor_pointer()
                                                    .hover(move |s| {
                                                        s.bg(p.bg_surface)
                                                            .text_color(p.text_primary)
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.state.go_forward();
                                                        cx.notify();
                                                    }))
                                            })
                                            .child(Icon::new(IconName::ArrowRight).size(px(13.0))),
                                    ),
                            )
                        }),
                )
                // Right: quiet account button
                .child(
                    div()
                        .id("titlebar-account")
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .hover(move |s| s.bg(p.bg_surface).text_color(p.text_primary))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.settings_section = SettingsSection::Accounts;
                            this.state.navigate(NavTab::Settings);
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::User).size(px(14.0)))
                        .child(sign_in_label),
                ),
        )
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;

        let top_items = [
            (NavTab::Play, IconName::House, "play"),
            (NavTab::Discover, IconName::Compass, "discover"),
            (NavTab::Skins, IconName::User, "skins"),
            (NavTab::Stores, IconName::Layers, "stores"),
            (NavTab::Downloads, IconName::Download, "downloads"),
        ];

        div()
            .w(px(52.0))
            .h_full()
            .bg(p.bg_void)
            .border_r_1()
            .border_color(p.border_subtle)
            .py(px(10.0))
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
                    .children(
                        top_items
                            .into_iter()
                            .map(|(tab, icon, key)| self.render_rail_button(tab, icon, key, cx)),
                    )
                    .child(div().w(px(20.0)).h(px(1.0)).my(px(6.0)).bg(p.border_subtle))
                    .child(
                        div()
                            .id("rail-quick-new")
                            .size(px(34.0))
                            .rounded(px(6.0))
                            .hover(move |s| s.bg(p.bg_surface).text_color(p.accent_aqua))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(p.text_muted)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.create_quick_instance();
                                this.state.navigate(NavTab::Play);
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Plus).size(px(17.0))),
                    ),
            )
            .child(self.render_rail_button(NavTab::Settings, IconName::Settings, "settings", cx))
    }

    fn render_rail_button(
        &self,
        tab: NavTab,
        icon: IconName,
        key: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = self.state.palette;
        let active = self.state.active_tab == tab;
        let id = SharedString::from(format!("rail-{key}"));

        div()
            .id(id)
            .relative()
            .w_full()
            .h(px(36.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.navigate(tab);
                cx.notify();
            }))
            .when(active, |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .w(px(2.0))
                        .h(px(16.0))
                        .rounded_r(px(2.0))
                        .bg(p.accent_aqua),
                )
            })
            .child(
                div()
                    .size(px(34.0))
                    .rounded(px(6.0))
                    .bg(if active { p.bg_elevated } else { gpui_kit::transparent_black() })
                    .hover(move |s| {
                        s.bg(if active { p.bg_elevated } else { p.bg_surface })
                            .text_color(p.text_primary)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(if active { p.accent_aqua } else { p.text_muted })
                    .child(Icon::new(icon).size(px(17.0))),
            )
    }

    /// Quiet single-line Prism-style status footer: selected instance on left, total playtime on right.
    fn render_status_bar(&self) -> impl IntoElement {
        let p = self.state.palette;

        let left_text = if let Some(inst) = self.state.selected_instance() {
            format!(
                "Minecraft {} · {}, total played for {}",
                inst.mc_version,
                inst.loader.display_name(),
                format_duration(inst.playtime_secs)
            )
        } else if self.state.status_text != "Ready" {
            self.state.status_text.clone()
        } else {
            "No instance selected".to_string()
        };

        let total_secs: i64 = self.state.instances.iter().map(|i| i.playtime_secs).sum();
        let right_text = if total_secs > 0 {
            format!("Total playtime: {}", format_duration(total_secs))
        } else {
            format!("{} instances", self.state.instances.len())
        };

        div()
            .w_full()
            .h(px(24.0))
            .px(px(12.0))
            .bg(p.bg_void)
            .border_t_1()
            .border_color(p.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.0))
            .text_color(p.text_muted)
            .child(left_text)
            .child(right_text)
    }
}

fn format_duration(secs: i64) -> String {
    let mins = (secs.max(0)) / 60;
    let days = mins / (60 * 24);
    let hours = (mins % (60 * 24)) / 60;
    let rem_mins = mins % 60;
    if days > 0 {
        format!("{days}d {hours}h {rem_mins}m")
    } else if hours > 0 {
        format!("{hours}h {rem_mins}m")
    } else {
        format!("{rem_mins}m")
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
                "No skins saved yet",
                "Sign in with a Minecraft account to manage skins, arm models, and capes",
            )
            .into_any_element(),
            NavTab::Stores => views::stores::render_stores(self, cx).into_any_element(),
            NavTab::Downloads => views::placeholder::render_placeholder(
                self,
                IconName::Download,
                self.state.t("nav.downloads"),
                "No active downloads",
                "Assets, Java runtimes, and mods appear here while installing",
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
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_rail(cx))
                    .child(div().flex().flex_1().min_w_0().min_h_0().child(active_page)),
            )
            .child(self.render_status_bar())
    }
}
