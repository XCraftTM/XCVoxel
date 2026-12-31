//! Change Minecraft or the mod loader of an instance.

use std::ops::Range;

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, ScrollStrategy, SharedString, Subscription, Task,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use xcvoxel_core::{LoaderKind, McVersion};
use xcvoxel_meta::{LoaderVersion, loader_versions, preferred_version};

use super::{form_body, form_footer};
use crate::backend;
use crate::components::{
    Disableable as _, HoverUnless as _, ListScroll as _, badge, button, hint, notice_box, pick_box,
    pressable, small_icon, switch, u,
};
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::views::version_picker::{VersionPicked, VersionPicker};

const LIST_HEIGHT: f32 = 260.0;
const ROW_HEIGHT: f32 = 36.0;

struct ChangeVersion {
    shell: Entity<XcVoxelShell>,
    id: String,
    picker: Entity<VersionPicker>,
    has_worlds: bool,
    _subscription: Subscription,
}

pub fn open(shell: &Entity<XcVoxelShell>, id: &str, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let title = state.t("instance.apply_version");
    let Some(inst) = state.instance(id) else {
        return;
    };
    let current = (inst.mc_version.clone(), inst.loader, inst.loader_version.clone());
    let worlds = std::fs::read_dir(state.game_dir(inst).join("saves"));
    let has_worlds = worlds.is_ok_and(|mut all| {
        all.any(|entry| entry.is_ok_and(|entry| entry.path().join("level.dat").is_file()))
    });
    let picker = cx.new(|cx| VersionPicker::new(shell, Some(current), window, cx));
    let form = cx.new(|cx| ChangeVersion {
        shell: shell.clone(),
        id: id.to_string(),
        has_worlds,
        _subscription: cx.subscribe(&picker, |_, _, _: &VersionPicked, cx| cx.notify()),
        picker,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(580.0))
            .on_ok(move |_, _, cx| submit.update(cx, |form, cx| form.submit(cx)))
            .child(form.clone())
    });
}

impl ChangeVersion {
    fn submit(&self, cx: &mut Context<Self>) -> bool {
        let picker = self.picker.read(cx);
        let Some(version) = picker.version().cloned() else {
            return false;
        };
        let (loader, build) = (picker.loader(), picker.loader_version().cloned());
        self.shell.update(cx, |shell, cx| {
            shell.change_version(&self.id, &version, loader, build, cx);
        });
        true
    }
}

impl Render for ChangeVersion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let picker = self.picker.read(cx);
        let warnings = state.instance(&self.id).map(|inst| {
            let Some(version) = picker.version() else {
                let names =
                    [("loader", picker.loader().display_name()), ("version", &inst.mc_version)];
                return vec![(p.status_warn, state.tf("instance.not_supported", &names))];
            };
            let parse = |version: &str| version.parse::<McVersion>().ok();
            let is_other_version = version.as_ref() != inst.mc_version;
            let is_other = is_other_version || picker.loader() != inst.loader;
            if parse(version) < parse(&inst.mc_version) {
                return vec![(p.status_danger, state.t("instance.older_version"))];
            }
            let worlds = (self.has_worlds && is_other_version)
                .then(|| (p.status_warn, state.t("instance.worlds_change")));
            let mods = (is_other && inst.loader != LoaderKind::Vanilla)
                .then(|| (p.status_warn, state.t("instance.mods_stay")));
            worlds.into_iter().chain(mods).collect()
        });
        let warnings = warnings.unwrap_or_default().into_iter();
        let has_version = picker.version().is_some();
        let submit = cx.entity();
        form_body()
            .child(self.picker.clone())
            .children(
                warnings
                    .map(|(color, text)| notice_box(IconName::TriangleAlert, color, text, None, p)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(u(8.0))
                    .pt(u(8.0))
                    .child(
                        button("cancel")
                            .ghost()
                            .label(state.t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("confirm")
                            .primary()
                            .label(state.t("action.change"))
                            .disabled(!has_version)
                            .on_click(move |_, window, cx| {
                                if submit.update(cx, |form, cx| form.submit(cx)) {
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
    }
}

// ---- Dedicated mod loader version picker ----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum LoaderRow {
    Recommended { version: Option<SharedString> },
    Build { version: SharedString, stable: bool, is_recommended: bool },
}

fn loader_rows(builds: &[LoaderVersion], query: &str, show_betas: bool) -> Vec<LoaderRow> {
    let preferred = preferred_version(builds).map(|b| b.version.as_str());
    let query = query.trim().to_lowercase();
    let has_stable = builds.iter().any(|b| b.stable);
    let mut rows = Vec::new();
    if query.is_empty() {
        rows.push(LoaderRow::Recommended { version: preferred.map(|v| v.to_string().into()) });
    }
    for build in builds {
        if !show_betas && has_stable && !build.stable {
            continue;
        }
        if !query.is_empty() && !build.version.to_lowercase().contains(&query) {
            continue;
        }
        rows.push(LoaderRow::Build {
            version: build.version.clone().into(),
            stable: build.stable,
            is_recommended: preferred == Some(build.version.as_str()),
        });
    }
    rows
}

struct ChangeLoaderVersion {
    shell: Entity<XcVoxelShell>,
    id: String,
    mc_version: String,
    loader: LoaderKind,
    /// `None` follows the recommended build.
    selected: Option<String>,
    show_betas: bool,
    search: Entity<InputState>,
    builds: Option<Vec<LoaderVersion>>,
    failed: bool,
    rows: Vec<LoaderRow>,
    scroll: UniformListScrollHandle,
    load_task: Option<Task<()>>,
    _subscription: Subscription,
}

/// Open a dedicated searchable list of builds for the instance's current mod loader.
pub fn open_loader(
    shell: &Entity<XcVoxelShell>,
    id: &str,
    initial_builds: Vec<LoaderVersion>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id).cloned() else {
        return;
    };
    if inst.loader == LoaderKind::Vanilla {
        open(shell, id, window, cx);
        return;
    }
    let title = state.tf("parts.change_loader", &[("loader", inst.loader.display_name())]);
    let search_text = state.t("create.search_version");
    let search = cx.new(|cx| InputState::new(window, cx).placeholder(search_text));
    let form = cx.new(|cx| {
        let _subscription =
            cx.subscribe(&search, |this: &mut ChangeLoaderVersion, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.update_rows(cx);
                }
            });
        let has_initial = !initial_builds.is_empty();
        let on_beta = inst
            .loader_version
            .as_deref()
            .is_some_and(|v| initial_builds.iter().any(|b| b.version == v && !b.stable));
        let mut this = ChangeLoaderVersion {
            shell: shell.clone(),
            id: inst.id.clone(),
            mc_version: inst.mc_version.clone(),
            loader: inst.loader,
            selected: inst.loader_version.clone(),
            show_betas: on_beta,
            search,
            builds: has_initial.then_some(initial_builds),
            failed: false,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            load_task: None,
            _subscription,
        };
        if has_initial {
            this.update_rows(cx);
        } else {
            this.load_builds(cx);
        }
        this
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(520.0))
            .on_ok(move |_, _, cx| submit.update(cx, |form, cx| form.submit(cx)))
            .child(form.clone())
    });
}

impl ChangeLoaderVersion {
    fn load_builds(&mut self, cx: &mut Context<Self>) {
        self.builds = None;
        self.failed = false;
        let (launcher, loader, mc_version) =
            (backend::launcher(cx), self.loader, self.mc_version.clone());
        self.load_task = Some(backend::run(
            cx,
            async move { loader_versions(launcher.net(), loader, &mc_version).await },
            |this: &mut Self, result, cx| match result {
                Ok(builds) => {
                    if let Some(current) = &this.selected
                        && builds.iter().any(|b| &b.version == current && !b.stable)
                    {
                        this.show_betas = true;
                    }
                    this.builds = Some(builds);
                    this.failed = false;
                    this.update_rows(cx);
                }
                Err(err) => {
                    tracing::warn!(%err, "could not load loader versions");
                    this.failed = true;
                    cx.notify();
                }
            },
        ));
        cx.notify();
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let Some(builds) = &self.builds else {
            self.rows.clear();
            return;
        };
        let query = self.search.read(cx).value().to_string();
        self.rows = loader_rows(builds, &query, self.show_betas);
        let picked = self.rows.iter().position(|row| match (row, &self.selected) {
            (LoaderRow::Recommended { .. }, None) => true,
            (LoaderRow::Build { version, .. }, Some(selected)) => version.as_ref() == selected,
            _ => false,
        });
        self.scroll.scroll_to_item(picked.unwrap_or(0), ScrollStrategy::Center);
        cx.notify();
    }

    fn submit(&self, cx: &mut Context<Self>) -> bool {
        self.shell.update(cx, |shell, cx| {
            shell.change_version(
                &self.id,
                &self.mc_version,
                self.loader,
                self.selected.clone(),
                cx,
            );
        });
        true
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let message = |content: AnyElement| {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(u(12.0))
                .child(content)
                .into_any_element()
        };
        if self.failed {
            return message(
                v_flex()
                    .items_center()
                    .gap(u(12.0))
                    .child(hint(state.t("create.failed"), p))
                    .child(
                        button("retry-loader-versions")
                            .label(state.t("action.retry"))
                            .on_click(cx.listener(|this, _, _, cx| this.load_builds(cx))),
                    )
                    .into_any_element(),
            );
        }
        let Some(builds) = &self.builds else {
            return skeleton::rows(6, ROW_HEIGHT, 0.0, p);
        };
        if builds.is_empty() {
            return message(hint(state.t("create.no_builds"), p).into_any_element());
        }
        if self.rows.is_empty() {
            return message(hint(state.t("create.no_match"), p).into_any_element());
        }

        uniform_list(
            "loader-versions",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.filter_map(|ix| this.row_view(ix, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
        .py(u(4.0))
        .into_any_element()
    }

    fn row_view(&self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.rows.get(ix)?;
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        match row {
            LoaderRow::Recommended { version } => {
                let selected = self.selected.is_none();
                let label = state.t("create.recommended_build");
                let right = version.clone().unwrap_or_default();
                Some(
                    pressable("loader-version-recommended", label.clone(), p)
                        .role(Role::ListBoxOption)
                        .aria_selected(selected)
                        .flex()
                        .items_center()
                        .w_full()
                        .h(u(ROW_HEIGHT))
                        .px(u(10.0))
                        .gap(u(10.0))
                        .rounded(p.radius_sm)
                        .when(selected, |el| el.bg(p.accent_aqua_soft).text_color(p.accent_aqua))
                        .hover_unless(selected, move |s| s.bg(p.bg_elevated))
                        .child(label)
                        .child(div().flex_1())
                        .child(div().text_size(u(13.0)).text_color(p.text_muted).child(right))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected = None;
                            cx.notify();
                        }))
                        .into_any_element(),
                )
            }
            LoaderRow::Build { version, stable, is_recommended } => {
                let selected = self.selected.as_deref() == Some(version.as_ref());
                let rec_badge = is_recommended
                    .then(|| badge(state.t("create.recommended_build"), p.accent_aqua));
                let beta_badge = (!*stable).then(|| badge(state.t("parts.beta"), p.status_warn));
                let picked = version.to_string();
                Some(
                    pressable(
                        SharedString::from(format!("loader-version-{version}")),
                        version.clone(),
                        p,
                    )
                    .role(Role::ListBoxOption)
                    .aria_selected(selected)
                    .flex()
                    .items_center()
                    .w_full()
                    .h(u(ROW_HEIGHT))
                    .px(u(10.0))
                    .gap(u(10.0))
                    .rounded(p.radius_sm)
                    .when(selected, |el| el.bg(p.accent_aqua_soft).text_color(p.accent_aqua))
                    .hover_unless(selected, move |s| s.bg(p.bg_elevated))
                    .child(version.clone())
                    .children(rec_badge)
                    .children(beta_badge)
                    .child(div().flex_1())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(picked.clone());
                        cx.notify();
                    }))
                    .into_any_element(),
                )
            }
        }
    }
}

impl Render for ChangeLoaderVersion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.list(cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let has_betas = self
            .builds
            .as_ref()
            .is_some_and(|b| b.iter().any(|v| v.stable) && b.iter().any(|v| !v.stable));
        let subtitle = state.tf(
            "parts.loader_for_mc",
            &[("loader", self.loader.display_name()), ("version", &self.mc_version)],
        );
        let (for_switch, switch_id) = (self.shell.clone(), self.id.clone());
        let submit = cx.entity();

        form_body()
            .child(
                v_flex()
                    .gap(u(8.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_color(p.text_secondary).child(subtitle))
                            .when(has_betas, |el| {
                                el.child(
                                    switch("loader-betas")
                                        .label(state.t("parts.show_betas"))
                                        .checked(self.show_betas)
                                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                            this.show_betas = *checked;
                                            this.update_rows(cx);
                                        })),
                                )
                            }),
                    )
                    .child(
                        Input::new(&self.search)
                            .prefix(small_icon(IconName::Search).text_color(p.text_muted))
                            .cleanable(true),
                    )
                    .child(
                        div()
                            .relative()
                            .h(u(LIST_HEIGHT))
                            .rounded(p.radius_md)
                            .bg(p.bg_base)
                            .overflow_hidden()
                            .child(list)
                            .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .pt(u(8.0))
                    .child(
                        button("switch-loader")
                            .ghost()
                            .label(state.t("parts.switch_loader"))
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                open(&for_switch, &switch_id, window, cx);
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(u(8.0))
                            .child(
                                button("cancel")
                                    .ghost()
                                    .label(state.t("action.cancel"))
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                button("confirm")
                                    .primary()
                                    .label(state.t("action.change"))
                                    .on_click(move |_, window, cx| {
                                        if submit.update(cx, |form, cx| form.submit(cx)) {
                                            window.close_dialog(cx);
                                        }
                                    }),
                            ),
                    ),
            )
    }
}

// ---- Extra compatible Minecraft versions picker -----------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct CompatRow {
    id: SharedString,
    date: SharedString,
    is_snapshot: bool,
    is_custom: bool,
}

fn compat_rows(
    manifest: Option<&xcvoxel_meta::VersionManifestV2>,
    primary: &str,
    selected: &[String],
    query: &str,
    snapshots: bool,
) -> Vec<CompatRow> {
    let trimmed = query.trim();
    let needle = trimmed.to_lowercase();
    let mut rows: Vec<CompatRow> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Some(manifest) = manifest {
        for v in &manifest.versions {
            if v.id == primary {
                continue;
            }
            let is_release = v.version_type == "release";
            let is_selected = selected.iter().any(|s| s == &v.id);
            if !snapshots && !is_release && !is_selected {
                continue;
            }
            if !needle.is_empty() && !v.id.to_lowercase().contains(&needle) {
                continue;
            }
            seen.insert(v.id.clone());
            rows.push(CompatRow {
                id: v.id.clone().into(),
                date: v.release_time.get(..10).unwrap_or_default().to_string().into(),
                is_snapshot: !is_release,
                is_custom: false,
            });
        }
    }
    // Keep any saved custom versions visible even when offline or not in Mojang's manifest.
    for version in selected {
        if version == primary || seen.contains(version) {
            continue;
        }
        if !needle.is_empty() && !version.to_lowercase().contains(&needle) {
            continue;
        }
        seen.insert(version.clone());
        rows.insert(
            0,
            CompatRow {
                id: version.clone().into(),
                date: SharedString::default(),
                is_snapshot: false,
                is_custom: true,
            },
        );
    }
    if !trimmed.is_empty() && trimmed != primary && !seen.contains(trimmed) {
        rows.insert(
            0,
            CompatRow {
                id: trimmed.to_string().into(),
                date: SharedString::default(),
                is_snapshot: false,
                is_custom: true,
            },
        );
    }
    rows
}

struct CompatibleVersionsDialog {
    shell: Entity<XcVoxelShell>,
    id: String,
    primary: String,
    selected: Vec<String>,
    snapshots: bool,
    search: Entity<InputState>,
    rows: Vec<CompatRow>,
    scroll: UniformListScrollHandle,
    manifest_seen: bool,
    _subscription: Subscription,
}

/// Open a multi-select searchable picker for extra compatible Minecraft versions of an instance.
pub fn open_compatible_versions(
    shell: &Entity<XcVoxelShell>,
    id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id).cloned() else {
        return;
    };
    let initial = state.compatible_versions.get(id).cloned().unwrap_or_default();
    let title = state.t("parts.compat_versions");
    let search_text = state.t("create.search_version");
    if state.mojang_manifest.is_none() && !state.manifest_loading {
        let shell = shell.clone();
        cx.defer(move |cx| shell.update(cx, |shell, cx| shell.load_minecraft_versions(cx)));
    }
    let search = cx.new(|cx| InputState::new(window, cx).placeholder(search_text));
    let form = cx.new(|cx| {
        let _subscription =
            cx.subscribe(&search, |this: &mut CompatibleVersionsDialog, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.update_rows(cx);
                }
            });
        let manifest_seen = shell.read(cx).state.mojang_manifest.is_some();
        let mut this = CompatibleVersionsDialog {
            shell: shell.clone(),
            id: inst.id.clone(),
            primary: inst.mc_version.clone(),
            selected: initial,
            snapshots: false,
            search,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            manifest_seen,
            _subscription,
        };
        this.update_rows(cx);
        this
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(520.0))
            .on_ok(move |_, _, cx| submit.update(cx, |form, cx| form.submit(cx)))
            .child(form.clone())
    });
}

impl CompatibleVersionsDialog {
    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        self.manifest_seen = state.mojang_manifest.is_some();
        let query = self.search.read(cx).value().to_string();
        self.rows = compat_rows(
            state.mojang_manifest.as_ref(),
            &self.primary,
            &self.selected,
            &query,
            self.snapshots,
        );
        cx.notify();
    }

    fn toggle(&mut self, version: &str, cx: &mut Context<Self>) {
        if let Some(pos) = self.selected.iter().position(|v| v == version) {
            self.selected.remove(pos);
        } else if version != self.primary {
            self.selected.push(version.to_string());
        }
        self.update_rows(cx);
    }

    fn submit(&self, cx: &mut Context<Self>) -> bool {
        let versions = self.selected.clone();
        let id = self.id.clone();
        self.shell.update(cx, |shell, cx| {
            shell.state.edit_settings(&id, |settings| {
                settings.compatible_mc_versions = versions;
            });
            shell.files_changed(cx);
        });
        true
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        if state.mojang_manifest.is_none() && state.manifest_loading && self.rows.is_empty() {
            return skeleton::rows(6, ROW_HEIGHT, 0.0, p);
        }
        if self.rows.is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(hint(state.t("create.no_match"), p))
                .into_any_element();
        }
        uniform_list(
            "compat-mc-versions",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.filter_map(|ix| this.row_view(ix, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
        .py(u(4.0))
        .into_any_element()
    }

    fn row_view(&self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.rows.get(ix)?;
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let checked = self.selected.iter().any(|v| v == row.id.as_ref());
        let version = row.id.to_string();
        let extra_badge = if row.is_custom && !checked {
            Some(badge(state.t("action.add"), p.accent_aqua))
        } else if row.is_snapshot {
            Some(badge(state.t("create.snapshot"), p.status_warn))
        } else {
            None
        };
        Some(
            pressable(SharedString::from(format!("compat-version-{}", row.id)), row.id.clone(), p)
                .role(Role::ListBoxOption)
                .aria_selected(checked)
                .flex()
                .items_center()
                .w_full()
                .h(u(ROW_HEIGHT))
                .px(u(10.0))
                .gap(u(10.0))
                .rounded(p.radius_sm)
                .when(checked, |el| el.bg(p.accent_aqua_soft).text_color(p.accent_aqua))
                .hover_unless(checked, move |s| s.bg(p.bg_elevated))
                .child(pick_box(checked, p))
                .child(row.id.clone())
                .children(extra_badge)
                .child(div().flex_1())
                .when(!row.date.is_empty(), |el| {
                    el.child(
                        div().text_size(u(13.0)).text_color(p.text_muted).child(row.date.clone()),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&version, cx)))
                .into_any_element(),
        )
    }
}

impl Render for CompatibleVersionsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.manifest_seen && self.shell.read(cx).state.mojang_manifest.is_some() {
            self.update_rows(cx);
        }
        let list = self.list(cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let subtitle = state.tf("parts.compat_for", &[("version", &self.primary)]);
        let selected_chips: Vec<AnyElement> = self
            .selected
            .iter()
            .enumerate()
            .map(|(ix, version)| {
                let v = version.clone();
                let label: SharedString = version.clone().into();
                pressable(SharedString::from(format!("compat-picked-{ix}")), label.clone(), p)
                    .flex()
                    .items_center()
                    .h(u(26.0))
                    .px(u(9.0))
                    .gap(u(5.0))
                    .rounded(p.radius_sm)
                    .bg(p.accent_aqua_soft)
                    .text_color(p.accent_aqua)
                    .text_size(u(13.0))
                    .hover(move |s| s.bg(p.bg_elevated))
                    .child(label)
                    .child(small_icon(IconName::X))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&v, cx)))
                    .into_any_element()
            })
            .collect();
        let submit = cx.entity();

        form_body()
            .child(
                v_flex()
                    .gap(u(8.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .gap(u(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(p.text_secondary)
                                    .child(subtitle),
                            )
                            .child(
                                switch("compat-snapshots")
                                    .label(state.t("create.snapshots"))
                                    .checked(self.snapshots)
                                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                        this.snapshots = *checked;
                                        this.update_rows(cx);
                                    })),
                            ),
                    )
                    .when(!selected_chips.is_empty(), |el| {
                        el.child(h_flex().flex_wrap().gap(u(6.0)).children(selected_chips))
                    })
                    .child(
                        Input::new(&self.search)
                            .prefix(small_icon(IconName::Search).text_color(p.text_muted))
                            .cleanable(true),
                    )
                    .child(
                        div()
                            .relative()
                            .h(u(LIST_HEIGHT))
                            .rounded(p.radius_md)
                            .bg(p.bg_base)
                            .overflow_hidden()
                            .child(list)
                            .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical),
                    ),
            )
            .child(form_footer(state.t("action.cancel"), state.t("action.save"), move |_, cx| {
                submit.update(cx, |form, cx| form.submit(cx))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builds() -> Vec<LoaderVersion> {
        vec![
            LoaderVersion { version: "0.21.0-beta.1".into(), stable: false, recommended: false },
            LoaderVersion { version: "0.20.1".into(), stable: true, recommended: true },
            LoaderVersion { version: "0.19.2".into(), stable: true, recommended: false },
        ]
    }

    #[test]
    fn loader_rows_filter_betas_and_search_query() {
        let stable_only = loader_rows(&builds(), "", false);
        assert_eq!(
            stable_only,
            vec![
                LoaderRow::Recommended { version: Some("0.20.1".into()) },
                LoaderRow::Build { version: "0.20.1".into(), stable: true, is_recommended: true },
                LoaderRow::Build { version: "0.19.2".into(), stable: true, is_recommended: false },
            ]
        );

        let with_betas = loader_rows(&builds(), "", true);
        assert_eq!(with_betas.len(), 4);

        let searched = loader_rows(&builds(), "0.19", false);
        assert_eq!(
            searched,
            vec![LoaderRow::Build {
                version: "0.19.2".into(),
                stable: true,
                is_recommended: false,
            }]
        );
    }

    #[test]
    fn compat_rows_exclude_primary_and_offer_custom_query() {
        let manifest = xcvoxel_meta::VersionManifestV2 {
            latest: xcvoxel_meta::LatestVersions {
                release: "26.4.1".into(),
                snapshot: "26.5-pre1".into(),
            },
            versions: vec![
                xcvoxel_meta::VersionSummary {
                    id: "26.5-pre1".into(),
                    version_type: "snapshot".into(),
                    url: String::new(),
                    time: String::new(),
                    release_time: "2026-12-20T00:00:00Z".into(),
                    sha1: String::new(),
                    compliance_level: 1,
                },
                xcvoxel_meta::VersionSummary {
                    id: "26.4.1".into(),
                    version_type: "release".into(),
                    url: String::new(),
                    time: String::new(),
                    release_time: "2026-12-10T00:00:00Z".into(),
                    sha1: String::new(),
                    compliance_level: 1,
                },
                xcvoxel_meta::VersionSummary {
                    id: "26.4".into(),
                    version_type: "release".into(),
                    url: String::new(),
                    time: String::new(),
                    release_time: "2026-12-01T00:00:00Z".into(),
                    sha1: String::new(),
                    compliance_level: 1,
                },
            ],
        };
        let rows = compat_rows(Some(&manifest), "26.4.1", &[], "", false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id.as_ref(), "26.4");

        // Snapshots shown when enabled, primary still excluded.
        let with_snaps = compat_rows(Some(&manifest), "26.4.1", &[], "", true);
        let ids: Vec<&str> = with_snaps.iter().map(|r| r.id.as_ref()).collect();
        assert_eq!(ids, vec!["26.5-pre1", "26.4"]);

        // Typing an unlisted version offers adding it as custom.
        let custom = compat_rows(Some(&manifest), "26.4.1", &[], "26.3", false);
        assert_eq!(custom.len(), 1);
        assert_eq!(custom[0].id.as_ref(), "26.3");
        assert!(custom[0].is_custom);
    }
}
