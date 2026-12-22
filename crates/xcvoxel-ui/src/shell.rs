use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::InputState;
use gpui_kit::component::{Icon, TitleBar};
use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, FontWeight, SharedString, Window, div, px};
use xcvoxel_auth::AccountKind;
use xcvoxel_launch::{LaunchStage, LogStream};

use crate::runtime::{BgEvent, LauncherRuntime};
use crate::state::{
    ActiveDownloadState, InstanceRunState, LauncherState, NavTab, SettingsSection, SidebarMode,
};
use crate::theme_bridge::apply_theme;
use crate::views;

/// Root native GPUI desktop shell for XCVoxel.
pub struct XcVoxelShell {
    pub state: LauncherState,
    pub runtime: LauncherRuntime,
    pub offline_username_input: Entity<InputState>,
    pub msa_client_id_input: Entity<InputState>,
    pub new_instance_name_input: Entity<InputState>,
}

impl XcVoxelShell {
    pub fn new(
        state: LauncherState,
        runtime: LauncherRuntime,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_client_id = state.config.custom_msa_client_id.clone().unwrap_or_default();
        let offline_username_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("Offline player name (e.g. Player)"));
        let msa_client_id_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional Azure Application (Client) ID")
                .default_value(initial_client_id)
        });
        let new_instance_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Instance name (optional)"));

        // Kick off non-blocking startup discovery (Mojang Piston Meta + local JVMs).
        runtime.fetch_mojang_manifest();
        runtime.scan_java_installations();

        // Background event pump: wakes UI cleanly whenever Tokio emits progress/logs/auth updates.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(40)).await;
                let still_alive = this
                    .update(cx, |shell, cx| {
                        let events = shell.runtime.drain_events();
                        if !events.is_empty() {
                            for ev in events {
                                shell.handle_bg_event(ev);
                            }
                            cx.notify();
                        }
                    })
                    .is_ok();
                if !still_alive {
                    break;
                }
            }
        })
        .detach();

        Self {
            state,
            runtime,
            offline_username_input,
            msa_client_id_input,
            new_instance_name_input,
        }
    }

    pub fn select_theme(&mut self, theme_id: &str, cx: &mut Context<Self>) {
        self.state.config.theme_id = theme_id.to_string();
        let manifest = self.state.themes.get(theme_id).clone();
        self.state.palette = apply_theme(&manifest, cx);
        self.state.save_config();
        cx.notify();
    }

    pub fn start_instance_launch(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        let Some(inst) = self.state.instances.iter().find(|i| i.id == instance_id).cloned() else {
            return;
        };

        if self.state.active_account().is_none() {
            self.state.status_text = "Add a Microsoft or Offline account before launching".into();
            self.state.settings_section = SettingsSection::Accounts;
            self.state.navigate(NavTab::Settings);
            cx.notify();
            return;
        }

        let mut run = InstanceRunState::new(LaunchStage::ResolvingMetadata);
        run.push_log(
            LogStream::Launcher,
            format!("Preparing {} (Minecraft {} · {})...", inst.name, inst.mc_version, inst.loader),
        );
        self.state.instance_runs.insert(inst.id.clone(), run);
        self.state.status_text = format!("Preparing {}...", inst.name);
        self.runtime.launch_instance(inst, self.state.config.clone());
        cx.notify();
    }

    pub fn add_offline_account_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.offline_username_input.read(cx).value().to_string();
        match self.runtime.account_manager().add_offline_account(&raw) {
            Ok(acc) => {
                self.state.auth_error = None;
                self.state.refresh_accounts(self.runtime.account_manager());
                self.state.status_text = format!("Added offline account {}", acc.username);
                self.offline_username_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                });
            }
            Err(err) => {
                self.state.auth_error = Some(err.to_string());
            }
        }
        cx.notify();
    }

    pub fn save_custom_msa_client_id_from_input(&mut self, cx: &mut Context<Self>) {
        let raw = self.msa_client_id_input.read(cx).value().to_string();
        self.state.set_custom_msa_client_id(&raw);
        cx.notify();
    }

    pub fn start_microsoft_login(&mut self, cx: &mut Context<Self>) {
        self.save_custom_msa_client_id_from_input(cx);
        self.state.auth_in_progress = true;
        self.state.auth_error = None;
        self.state.device_code_prompt = None;
        self.runtime
            .start_microsoft_device_code_login(self.state.config.custom_msa_client_id.clone());
        cx.notify();
    }

    pub fn create_instance_from_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_instance_name_input.read(cx).value().to_string();
        let version = self.state.create_selected_version.clone();
        let group = self.state.create_selected_group.clone();
        self.state.create_vanilla_instance(&name, &version, &group);
        self.new_instance_name_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    fn handle_bg_event(&mut self, event: BgEvent) {
        match event {
            BgEvent::ManifestLoaded(Ok(manifest)) => {
                self.state.create_selected_version = manifest.latest.release.clone();
                self.state.mojang_manifest = Some(manifest);
                self.state.manifest_loading = false;
                self.state.manifest_error = None;
            }
            BgEvent::ManifestLoaded(Err(err)) => {
                self.state.manifest_loading = false;
                self.state.manifest_error = Some(err);
            }
            BgEvent::JavaScanned(installs) => {
                self.state.java_installations = installs;
            }
            BgEvent::JavaProvisionProgress { major, progress } => {
                self.state.active_download = Some(ActiveDownloadState {
                    title: format!("Installing Java {major} runtime"),
                    completed_files: progress.completed_files,
                    total_files: progress.total_files,
                    downloaded_bytes: progress.downloaded_bytes,
                    total_bytes: progress.total_bytes,
                    current_label: progress.current_label,
                });
            }
            BgEvent::JavaProvisioned { major, result } => {
                self.state.installing_java_major = None;
                self.state.active_download = None;
                match result {
                    Ok(inst) => {
                        self.state
                            .push_recent_download(format!("Java {} ({})", inst.major, inst.vendor));
                        self.state.status_text = format!("Installed Java {}", inst.version_string);
                    }
                    Err(err) => {
                        self.state.status_text = format!("Java {major} install failed: {err}");
                    }
                }
            }
            BgEvent::DeviceCodeStarted(Ok(prompt)) => {
                self.state.auth_error = None;
                self.state.device_code_prompt = Some(prompt);
            }
            BgEvent::DeviceCodeStarted(Err(err)) => {
                self.state.auth_in_progress = false;
                self.state.device_code_prompt = None;
                self.state.auth_error = Some(err);
            }
            BgEvent::MsaLoginCompleted(Ok(account)) => {
                self.state.auth_in_progress = false;
                self.state.device_code_prompt = None;
                self.state.auth_error = None;
                self.state.refresh_accounts(self.runtime.account_manager());
                self.state.status_text = format!("Signed in as {}", account.username);
            }
            BgEvent::MsaLoginCompleted(Err(err)) => {
                self.state.auth_in_progress = false;
                self.state.device_code_prompt = None;
                self.state.auth_error = Some(err);
            }
            BgEvent::InstanceStage { instance_id, stage } => {
                let run = self
                    .state
                    .instance_runs
                    .entry(instance_id.clone())
                    .or_insert_with(|| InstanceRunState::new(stage));
                run.stage = stage;
                run.push_log(LogStream::Launcher, format!("Stage: {}", stage.label()));
                self.state.status_text = stage.label().to_string();
                if matches!(stage, LaunchStage::Running | LaunchStage::Exited) {
                    self.state.active_download = None;
                }
            }
            BgEvent::InstanceDownloadProgress { instance_id, progress } => {
                let name = self
                    .state
                    .instances
                    .iter()
                    .find(|i| i.id == instance_id)
                    .map(|i| i.name.clone())
                    .unwrap_or_else(|| "Minecraft".to_string());
                self.state.status_text =
                    format!("{name}: {}/{} files", progress.completed_files, progress.total_files);
                self.state.active_download = Some(ActiveDownloadState {
                    title: format!("Preparing {name}"),
                    completed_files: progress.completed_files,
                    total_files: progress.total_files,
                    downloaded_bytes: progress.downloaded_bytes,
                    total_bytes: progress.total_bytes,
                    current_label: progress.current_label,
                });
            }
            BgEvent::InstanceStarted { instance_id, pid, command_preview } => {
                self.state.active_download = None;
                if let Some(name) = self
                    .state
                    .instances
                    .iter()
                    .find(|i| i.id == instance_id)
                    .map(|i| i.name.clone())
                {
                    self.state.push_recent_download(format!("Prepared {name}"));
                    self.state.status_text = format!("Running {name}");
                }
                let run = self
                    .state
                    .instance_runs
                    .entry(instance_id)
                    .or_insert_with(|| InstanceRunState::new(LaunchStage::Running));
                run.stage = LaunchStage::Running;
                run.pid = pid;
                run.push_log(LogStream::Launcher, format!("Process started (PID: {:?})", pid));
                run.push_log(LogStream::Launcher, command_preview);
            }
            BgEvent::InstanceLogLine { instance_id, stream, line } => {
                let run = self
                    .state
                    .instance_runs
                    .entry(instance_id)
                    .or_insert_with(|| InstanceRunState::new(LaunchStage::Running));
                run.push_log(stream, line);
            }
            BgEvent::InstanceExited {
                instance_id,
                exit_code,
                started_at,
                ended_at,
                duration_secs,
                crash_hint,
            } => {
                self.state.active_download = None;
                let _ = self.state.db.record_play_session(
                    &instance_id,
                    started_at,
                    ended_at,
                    exit_code,
                );
                self.state.refresh_instances();

                let run = self
                    .state
                    .instance_runs
                    .entry(instance_id.clone())
                    .or_insert_with(|| InstanceRunState::new(LaunchStage::Exited));
                run.stage = LaunchStage::Exited;
                run.exit_code = exit_code;
                run.crash_hint = crash_hint.clone();
                run.push_log(
                    LogStream::Launcher,
                    format!("Minecraft exited with code {:?} after {}s.", exit_code, duration_secs),
                );
                if let Some(hint) = &crash_hint {
                    self.state.viewing_logs_instance_id = Some(instance_id);
                    self.state.status_text = hint.title.clone();
                } else {
                    self.state.status_text = format!("Exited ({:?})", exit_code);
                }
            }
            BgEvent::InstanceLaunchFailed { instance_id, error } => {
                self.state.active_download = None;
                let run = self
                    .state
                    .instance_runs
                    .entry(instance_id.clone())
                    .or_insert_with(|| InstanceRunState::new(LaunchStage::Exited));
                run.stage = LaunchStage::Exited;
                run.error = Some(error.clone());
                run.push_log(LogStream::Stderr, format!("Launch failed: {error}"));
                self.state.viewing_logs_instance_id = Some(instance_id);
                self.state.status_text = format!("Launch failed: {error}");
            }
        }
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;
        let can_back = !self.state.nav_back.is_empty();
        let can_fwd = !self.state.nav_forward.is_empty();

        let active_acc = self.state.active_account();
        let account_label = match active_acc {
            Some(acc) => match acc.kind {
                AccountKind::Microsoft => SharedString::from(acc.username.clone()),
                AccountKind::Offline => SharedString::from(format!("{} (Offline)", acc.username)),
                AccountKind::AuthlibInjector { .. } => SharedString::from(acc.username.clone()),
            },
            None => SharedString::from(self.state.t("account.sign_in").to_string()),
        };
        let signed_in = active_acc.is_some();

        TitleBar::new().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .pr(px(8.0))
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
                        .text_color(if signed_in { p.text_primary } else { p.text_secondary })
                        .hover(move |s| s.bg(p.bg_surface).text_color(p.text_primary))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.settings_section = SettingsSection::Accounts;
                            this.state.navigate(NavTab::Settings);
                            cx.notify();
                        }))
                        .when(signed_in, |el| {
                            el.child(div().size(px(6.0)).rounded_full().bg(p.status_play))
                        })
                        .child(Icon::new(IconName::User).size(px(14.0)))
                        .child(account_label),
                ),
        )
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.state.palette;
        let has_active_dl = self.state.active_download.is_some();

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
                    .children(top_items.into_iter().map(|(tab, icon, key)| {
                        let show_dot = tab == NavTab::Downloads && has_active_dl;
                        self.render_rail_button(tab, icon, key, show_dot, cx)
                    }))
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
                                this.state.viewing_logs_instance_id = None;
                                this.state.sidebar_mode = SidebarMode::CreateInstance;
                                this.state.navigate(NavTab::Play);
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Plus).size(px(17.0))),
                    ),
            )
            .child(self.render_rail_button(
                NavTab::Settings,
                IconName::Settings,
                "settings",
                false,
                cx,
            ))
    }

    fn render_rail_button(
        &self,
        tab: NavTab,
        icon: IconName,
        key: &str,
        show_badge_dot: bool,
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
                    .relative()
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
                    .child(Icon::new(icon).size(px(17.0)))
                    .when(show_badge_dot, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(5.0))
                                .right(px(5.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(p.accent_aqua),
                        )
                    }),
            )
    }

    /// Quiet single-line Prism-style status footer.
    fn render_status_bar(&self) -> impl IntoElement {
        let p = self.state.palette;

        let left_text = if let Some(dl) = &self.state.active_download {
            format!("{} · {}/{} files", dl.title, dl.completed_files, dl.total_files)
        } else if let Some(inst) = self.state.selected_instance() {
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
            NavTab::Downloads => views::downloads::render_downloads(self, cx).into_any_element(),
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
