use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, TitleBar};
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
        self.state.status_text = format!("Theme: {}", manifest.name);
        cx.notify();
    }

    fn current_view_title(&self) -> &str {
        match self.state.active_tab {
            NavTab::Play => self.state.t("nav.play"),
            NavTab::Discover => self.state.t("nav.discover"),
            NavTab::Skins => self.state.t("nav.skins"),
            NavTab::Stores => self.state.t("nav.stores"),
            NavTab::Downloads => self.state.t("nav.downloads"),
            NavTab::Settings => self.state.t("nav.settings"),
        }
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;
        let can_back = !self.state.nav_back.is_empty();
        let can_fwd = !self.state.nav_forward.is_empty();
        let view_title = SharedString::from(self.current_view_title().to_string());
        let sign_in_label = SharedString::from(self.state.t("account.sign_in").to_string());

        TitleBar::new().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .pr(px(8.0))
                .gap(px(12.0))
                // Left: flat voxel mark + app name + native back/forward + breadcrumb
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
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child("XCVoxel"),
                        )
                        .child(div().w(px(1.0)).h(px(14.0)).mx(px(4.0)).bg(p.border_subtle))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .id("nav-back")
                                        .size(px(24.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(if can_back {
                                            p.text_secondary
                                        } else {
                                            p.border_strong
                                        })
                                        .when(can_back, |el| {
                                            el.cursor_pointer()
                                                .hover(move |s| {
                                                    s.bg(p.bg_surface).text_color(p.text_primary)
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.state.go_back();
                                                    cx.notify();
                                                }))
                                        })
                                        .child(Icon::new(IconName::ArrowLeft).size(px(14.0))),
                                )
                                .child(
                                    div()
                                        .id("nav-forward")
                                        .size(px(24.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(if can_fwd {
                                            p.text_secondary
                                        } else {
                                            p.border_strong
                                        })
                                        .when(can_fwd, |el| {
                                            el.cursor_pointer()
                                                .hover(move |s| {
                                                    s.bg(p.bg_surface).text_color(p.text_primary)
                                                })
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.state.go_forward();
                                                    cx.notify();
                                                }))
                                        })
                                        .child(Icon::new(IconName::ArrowRight).size(px(14.0))),
                                ),
                        )
                        .child(
                            div()
                                .pl(px(4.0))
                                .text_size(px(12.0))
                                .text_color(p.text_secondary)
                                .child(view_title),
                        ),
                )
                // Right: account trigger (native compact button)
                .child(
                    div()
                        .id("titlebar-account")
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(4.0))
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
        let mono = cx.theme().mono_font_family.clone();

        let top_items = [
            (NavTab::Play, IconName::House, "play"),
            (NavTab::Discover, IconName::Compass, "discover"),
            (NavTab::Skins, IconName::User, "skins"),
            (NavTab::Stores, IconName::Layers, "stores"),
            (NavTab::Downloads, IconName::Download, "downloads"),
        ];

        let pinned: Vec<_> =
            self.state.instances.iter().filter(|i| i.pinned).take(6).cloned().collect();

        div()
            .w(px(56.0))
            .h_full()
            .bg(p.bg_void)
            .border_r_1()
            .border_color(p.border_subtle)
            .py(px(8.0))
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
                    .child(div().w(px(24.0)).h(px(1.0)).my(px(4.0)).bg(p.border_subtle))
                    // Quick "+" create instance button right in rail (Modrinth App signature)
                    .child(
                        div()
                            .id("rail-quick-new")
                            .size(px(36.0))
                            .rounded(px(6.0))
                            .bg(p.bg_surface)
                            .border_1()
                            .border_color(p.border_default)
                            .hover(move |s| {
                                s.bg(p.bg_elevated)
                                    .border_color(p.accent_aqua)
                                    .text_color(p.accent_aqua)
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(p.text_secondary)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.create_quick_instance();
                                this.state.navigate(NavTab::Play);
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Plus).size(px(16.0))),
                    )
                    .when(!pinned.is_empty(), |el| {
                        el.child(div().w(px(24.0)).h(px(1.0)).my(px(4.0)).bg(p.border_subtle))
                            .children(pinned.into_iter().map(|inst| {
                                let selected = self.state.selected_instance_id.as_deref()
                                    == Some(&inst.id)
                                    && self.state.active_tab == NavTab::Play;
                                let initials: String = inst
                                    .name
                                    .split_whitespace()
                                    .filter_map(|w| w.chars().next())
                                    .take(2)
                                    .collect();
                                let inst_id = inst.id.clone();
                                let mono_inner = mono.clone();
                                div()
                                    .id(SharedString::from(format!("rail-pin-{}", inst.id)))
                                    .size(px(36.0))
                                    .rounded(px(6.0))
                                    .bg(if selected { p.bg_elevated } else { p.bg_surface })
                                    .border_1()
                                    .border_color(if selected {
                                        p.accent_aqua
                                    } else {
                                        p.border_subtle
                                    })
                                    .hover(move |s| {
                                        s.bg(p.bg_elevated)
                                            .border_color(p.border_strong)
                                            .text_color(p.text_primary)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(mono_inner)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if selected {
                                        p.accent_aqua
                                    } else {
                                        p.text_secondary
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state.selected_instance_id = Some(inst_id.clone());
                                        this.state.navigate(NavTab::Play);
                                        cx.notify();
                                    }))
                                    .child(initials.to_uppercase())
                            }))
                    }),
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
            .h(px(38.0))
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
                        .h(px(18.0))
                        .rounded_r(px(2.0))
                        .bg(p.accent_aqua),
                )
            })
            .child(
                div()
                    .size(px(36.0))
                    .rounded(px(6.0))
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
                    .text_color(if active { p.accent_aqua } else { p.text_muted })
                    .child(Icon::new(icon).size(px(17.0))),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;
        let mono = cx.theme().mono_font_family.clone();
        let active_stores = self.state.stores.iter().filter(|s| s.enabled).count();
        let total_stores = self.state.stores.len();

        div()
            .w_full()
            .h(px(26.0))
            .px(px(12.0))
            .bg(p.bg_void)
            .border_t_1()
            .border_color(p.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.0))
            .text_color(p.text_muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_color(p.text_secondary)
                            .child(div().size(px(6.0)).rounded_full().bg(p.status_play))
                            .child(self.state.status_text.clone()),
                    )
                    .child(div().w(px(1.0)).h(px(12.0)).bg(p.border_subtle))
                    .child(
                        div()
                            .font_family(mono.clone())
                            .child(format!("{} instances", self.state.instances.len())),
                    )
                    .child(div().w(px(1.0)).h(px(12.0)).bg(p.border_subtle))
                    .child(
                        div()
                            .font_family(mono.clone())
                            .child(format!("{active_stores}/{total_stores} stores")),
                    )
                    .when(self.state.paths.is_portable(), |el| {
                        el.child(div().w(px(1.0)).h(px(12.0)).bg(p.border_subtle))
                            .child(div().text_color(p.accent_aqua).child("Portable"))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .font_family(mono)
                    .child(format!(
                        "{} MB  ·  {}",
                        self.state.config.default_max_memory_mb,
                        self.state.config.default_graphics_backend.display_name()
                    ))
                    .child(div().w(px(1.0)).h(px(12.0)).bg(p.border_subtle))
                    .child("XCVoxel 0.1.0"),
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
                "No skins in local library",
                "Sign in with a Minecraft account to manage skins, arm models, and capes",
            )
            .into_any_element(),
            NavTab::Stores => views::stores::render_stores(self, cx).into_any_element(),
            NavTab::Downloads => views::placeholder::render_placeholder(
                self,
                IconName::Download,
                self.state.t("nav.downloads"),
                "Transfer queue is idle",
                "Minecraft assets, Java runtimes, and mod downloads appear here while running",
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
            .child(self.render_status_bar(cx))
    }
}
