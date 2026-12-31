//! Choice of a Minecraft version and a mod loader, used for new and existing instances.

use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, EventEmitter, ScrollStrategy, SharedString, Subscription, Task,
    UniformListScrollHandle, Window, div, uniform_list,
};
use xcvoxel_core::{LoaderKind, McVersion};
use xcvoxel_meta::VersionManifestV2;
use xcvoxel_meta::loaders::{LoaderVersion, loader_versions, supported_versions};

use crate::backend;
use crate::components::{
    HoverUnless as _, ListScroll as _, MenuItem, badge, button, choice, hint, pressable, segmented,
    small_icon, switch, u,
};
use crate::shell::XcVoxelShell;
use crate::skeleton;

const LIST_HEIGHT: f32 = 232.0;
const ROW_HEIGHT: f32 = 36.0;

/// Loaders most people use. The rest is for old Minecraft versions and sits in a menu.
const COMMON_LOADERS: [LoaderKind; 5] = [
    LoaderKind::Vanilla,
    LoaderKind::Fabric,
    LoaderKind::NeoForge,
    LoaderKind::Forge,
    LoaderKind::Quilt,
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct VersionRow {
    id: SharedString,
    /// Release date as `YYYY-MM-DD`.
    date: SharedString,
    kind: VersionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VersionKind {
    Release,
    Latest,
    Snapshot,
    Old,
}

/// Versions matching `query`, newest first as in Mojang's list. `supported` limits them to the
/// ones a loader has builds for.
fn version_rows(
    manifest: &VersionManifestV2,
    query: &str,
    snapshots: bool,
    supported: Option<&HashSet<String>>,
) -> Vec<VersionRow> {
    let query = query.trim().to_lowercase();
    manifest
        .versions
        .iter()
        .filter(|v| snapshots || v.version_type == "release")
        .filter(|v| supported.is_none_or(|supported| supported.contains(&v.id)))
        .filter(|v| query.is_empty() || v.id.to_lowercase().contains(&query))
        .map(|v| VersionRow {
            id: v.id.clone().into(),
            date: v.release_time.get(..10).unwrap_or_default().to_string().into(),
            kind: match v.version_type.as_str() {
                _ if v.id == manifest.latest.release => VersionKind::Latest,
                "release" => VersionKind::Release,
                "snapshot" => VersionKind::Snapshot,
                _ => VersionKind::Old,
            },
        })
        .collect()
}

/// What to pick instead of a version the loader has no builds for: the one an instance has now, but
/// never another one the user did not ask for. New instances start with the newest release.
fn fallback(
    manifest: &VersionManifestV2,
    current: Option<&Build>,
    supported: Option<&HashSet<String>>,
) -> Option<SharedString> {
    match current {
        Some((version, ..)) => {
            supported.is_none_or(|all| all.contains(version)).then(|| version.clone().into())
        }
        None => version_rows(manifest, "", false, supported).into_iter().next().map(|row| row.id),
    }
}

/// Something else was picked.
pub struct VersionPicked;

/// Minecraft version, loader and its version.
type Build = (String, LoaderKind, Option<String>);

pub struct VersionPicker {
    shell: Entity<XcVoxelShell>,
    search: Entity<InputState>,
    snapshots: bool,
    /// What the instance has now.
    current: Option<Build>,
    version: Option<SharedString>,
    loader: LoaderKind,
    /// `None` follows the recommended build.
    loader_version: Option<String>,
    /// Minecraft versions the loader has builds for, if it is picky.
    supported: Option<HashSet<String>>,
    /// Builds for the picked Minecraft version. `None` while they load.
    builds: Option<Vec<LoaderVersion>>,
    rows: Vec<VersionRow>,
    scroll: UniformListScrollHandle,
    loading: [Option<Task<()>>; 2],
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<VersionPicked> for VersionPicker {}

impl VersionPicker {
    /// Starts with what an instance has, or with the newest release.
    pub fn new(
        shell: &Entity<XcVoxelShell>,
        current: Option<Build>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_text = shell.read(cx).state.t("create.search_version");
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(search_text));
        let subscriptions = vec![
            cx.subscribe(&search, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.update_rows(cx);
                }
            }),
            // The version list may still be loading when the dialog opens.
            cx.observe(shell, |this, _, cx| {
                if this.rows.is_empty() {
                    this.update_rows(cx);
                }
            }),
        ];
        let (version, loader, loader_version) = match current.clone() {
            Some((version, loader, build)) => (Some(version.into()), loader, build),
            None => (None, LoaderKind::Vanilla, None),
        };
        let on_snapshot = version
            .as_ref()
            .and_then(|version: &SharedString| version.parse::<McVersion>().ok())
            .is_some_and(|version| !version.is_stable());
        let mut this = Self {
            shell: shell.clone(),
            search,
            snapshots: on_snapshot,
            current,
            version,
            loader,
            loader_version,
            supported: None,
            builds: None,
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            loading: [None, None],
            _subscriptions: subscriptions,
        };
        this.update_rows(cx);
        this.load_supported(cx);
        this.load_builds(cx);
        this
    }

    pub fn version(&self) -> Option<&SharedString> {
        self.version.as_ref()
    }

    pub fn loader(&self) -> LoaderKind {
        self.loader
    }

    pub fn loader_version(&self) -> Option<&String> {
        self.loader_version.as_ref()
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        if let Some(manifest) = &self.shell.read(cx).state.mojang_manifest {
            let supported = self.supported.as_ref();
            self.rows = version_rows(manifest, &query, self.snapshots, supported);
            let fits = |version: &SharedString| {
                supported.is_none_or(|supported| supported.contains(version.as_ref()))
            };
            if !self.version.as_ref().is_some_and(fits) {
                let version = fallback(manifest, self.current.as_ref(), supported);
                self.pick_version(version, cx);
            }
            let picked = self.rows.iter().position(|row| Some(&row.id) == self.version.as_ref());
            self.scroll.scroll_to_item(picked.unwrap_or(0), ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn pick_version(&mut self, version: Option<SharedString>, cx: &mut Context<Self>) {
        self.version = version;
        self.loader_version = self.current_build();
        self.load_builds(cx);
        cx.emit(VersionPicked);
        cx.notify();
    }

    /// The version of the loader the instance has, if it fits to what is picked.
    fn current_build(&self) -> Option<String> {
        let (version, loader, build) = self.current.as_ref()?;
        let is_same = self.version.as_deref() == Some(version) && self.loader == *loader;
        build.clone().filter(|_| is_same)
    }

    fn pick_loader(&mut self, loader: LoaderKind, cx: &mut Context<Self>) {
        if self.loader == loader {
            return;
        }
        self.loader = loader;
        self.loader_version = self.current_build();
        self.supported = None;
        self.load_supported(cx);
        self.load_builds(cx);
        self.update_rows(cx);
        cx.emit(VersionPicked);
    }

    /// Only show versions the loader works with.
    fn load_supported(&mut self, cx: &mut Context<Self>) {
        self.loading[0] = None;
        if self.loader == LoaderKind::Vanilla {
            return;
        }
        let (launcher, loader) = (backend::launcher(cx), self.loader);
        self.loading[0] = Some(backend::run(
            cx,
            async move { supported_versions(launcher.net(), loader).await },
            |this, result, cx| match result {
                Ok(versions) => {
                    this.supported = versions.map(HashSet::from_iter);
                    this.update_rows(cx);
                }
                Err(err) => tracing::warn!(%err, "could not load the versions of a loader"),
            },
        ));
    }

    fn load_builds(&mut self, cx: &mut Context<Self>) {
        (self.loading[1], self.builds) = (None, None);
        let Some(version) = self.version.clone().filter(|_| self.loader != LoaderKind::Vanilla)
        else {
            return;
        };
        let (launcher, loader) = (backend::launcher(cx), self.loader);
        self.loading[1] = Some(backend::run(
            cx,
            async move { loader_versions(launcher.net(), loader, &version).await },
            |this, result, _| {
                this.builds = Some(result.unwrap_or_else(|err| {
                    tracing::warn!(%err, "could not load the builds of a loader");
                    Vec::new()
                }));
            },
        ));
    }

    fn loader_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let rare: Vec<LoaderKind> =
            LoaderKind::ALL.into_iter().filter(|l| !COMMON_LOADERS.contains(l)).collect();
        let (picker, current) = (cx.entity(), self.loader);
        let more = button("more-loaders")
            .ghost()
            .label(if rare.contains(&current) {
                current.display_name().into()
            } else {
                state.t("create.more_loaders")
            })
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                rare.iter().fold(menu, |menu, loader| {
                    let (picker, loader) = (picker.clone(), *loader);
                    menu.item(
                        MenuItem::new(loader.display_name()).checked(loader == current).on_click(
                            move |_, _, cx| {
                                picker.update(cx, |picker, cx| picker.pick_loader(loader, cx));
                            },
                        ),
                    )
                })
            });
        h_flex()
            .gap(u(8.0))
            .child(segmented(
                "loader",
                COMMON_LOADERS.map(|loader| loader.display_name().into()),
                COMMON_LOADERS.iter().position(|loader| *loader == self.loader),
                p,
                cx.listener(|this, ix: &usize, _, cx| this.pick_loader(COMMON_LOADERS[*ix], cx)),
            ))
            .child(more)
    }

    /// Choice of the loader's build, once there is something to choose from.
    fn build_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let Some(builds) = &self.builds else {
            return skeleton::outline(skeleton::block(180.0, 32.0, p));
        };
        if builds.is_empty() {
            return hint(state.t("create.no_builds"), p).into_any_element();
        }
        let names: Vec<String> = builds.iter().map(|build| build.version.clone()).collect();
        let options = std::iter::once(state.t("create.recommended_build"))
            .chain(builds.iter().map(|build| {
                if build.stable {
                    build.version.clone().into()
                } else {
                    SharedString::from(format!("{} (beta)", build.version))
                }
            }))
            .collect();
        let selected = match &self.loader_version {
            Some(version) => names.iter().position(|name| name == version).map(|ix| ix + 1),
            None => Some(0),
        };
        let current = self.loader_version.clone().unwrap_or_default();
        let picker = cx.entity();
        choice("loader-build", options, selected, current, move |ix, _, cx| {
            let version = ix.checked_sub(1).and_then(|ix| names.get(ix).cloned());
            picker.update(cx, |picker, cx| {
                picker.loader_version = version;
                cx.emit(VersionPicked);
                cx.notify();
            });
        })
        .into_any_element()
    }

    fn version_list(&self, cx: &mut Context<Self>) -> AnyElement {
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
        if state.mojang_manifest.is_none() {
            if state.manifest_loading {
                return skeleton::rows(6, ROW_HEIGHT, 0.0, p);
            }
            let shell = self.shell.clone();
            return message(
                v_flex()
                    .items_center()
                    .gap(u(12.0))
                    .child(hint(state.t("create.failed"), p))
                    .child(button("retry").label(state.t("action.retry")).on_click(
                        move |_, _, cx| {
                            shell.update(cx, |shell, cx| {
                                shell.load_minecraft_versions(cx);
                                cx.notify();
                            });
                        },
                    ))
                    .into_any_element(),
            );
        }
        if self.rows.is_empty() {
            return message(hint(state.t("create.no_match"), p).into_any_element());
        }

        uniform_list(
            "versions",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.filter_map(|ix| this.version_row(ix, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full()
        .py(u(4.0))
        .into_any_element()
    }

    fn version_row(&self, ix: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.rows.get(ix)?;
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let selected = self.version.as_ref() == Some(&row.id);
        let tag = match row.kind {
            VersionKind::Release => None,
            VersionKind::Latest => Some(badge(state.t("create.latest"), p.accent_aqua)),
            VersionKind::Snapshot => Some(badge(state.t("create.snapshot"), p.status_warn)),
            VersionKind::Old => Some(badge(state.t("create.old"), p.text_muted)),
        };
        let id = row.id.clone();
        Some(
            pressable(SharedString::from(format!("version-{id}")), id.clone(), p)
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
                .child(id.clone())
                .children(tag)
                .child(div().flex_1())
                .child(div().text_size(u(13.0)).text_color(p.text_muted).child(row.date.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_version(Some(id.clone()), cx);
                }))
                .into_any_element(),
        )
    }
}

impl Render for VersionPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let loaders = self.loader_row(cx).into_any_element();
        let has_builds = self.loader != LoaderKind::Vanilla && self.version.is_some();
        let builds = has_builds.then(|| self.build_row(cx));
        let versions = self.version_list(cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let label = |key: &str| div().text_color(p.text_secondary).child(state.t(key));

        v_flex()
            .gap(u(18.0))
            .child(v_flex().gap(u(8.0)).child(label("create.loader")).child(loaders))
            .child(
                v_flex()
                    .gap(u(8.0))
                    .child(
                        h_flex().justify_between().child(label("create.version")).child(
                            switch("snapshots")
                                .label(state.t("create.snapshots"))
                                .checked(self.snapshots)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.snapshots = *checked;
                                    this.update_rows(cx);
                                })),
                        ),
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
                            .child(versions)
                            .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical),
                    ),
            )
            .children(builds.map(|builds| {
                h_flex()
                    .justify_between()
                    .min_h(u(34.0))
                    .child(label("create.loader_version"))
                    .child(builds)
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xcvoxel_meta::{LatestVersions, VersionSummary};

    fn manifest() -> VersionManifestV2 {
        let version = |id: &str, kind: &str| VersionSummary {
            id: id.into(),
            version_type: kind.into(),
            url: String::new(),
            time: String::new(),
            release_time: "2026-09-15T10:00:00+00:00".into(),
            sha1: String::new(),
            compliance_level: 1,
        };
        VersionManifestV2 {
            latest: LatestVersions { release: "26.3".into(), snapshot: "26.4-rc1".into() },
            versions: vec![
                version("26.4-rc1", "snapshot"),
                version("26.3", "release"),
                version("1.21.11", "release"),
                version("b1.7.3", "old_beta"),
            ],
        }
    }

    fn ids(query: &str, snapshots: bool) -> Vec<String> {
        version_rows(&manifest(), query, snapshots, None).iter().map(|r| r.id.to_string()).collect()
    }

    #[test]
    fn releases_come_first_and_snapshots_are_opt_in() {
        assert_eq!(ids("", false), ["26.3", "1.21.11"]);
        assert_eq!(ids("", true).len(), 4);
        assert_eq!(ids(" 26 ", false), ["26.3"]);
        assert_eq!(ids("RC", true), ["26.4-rc1"]);
    }

    #[test]
    fn loaders_limit_the_versions() {
        let supported = HashSet::from(["1.21.11".to_string(), "other".to_string()]);
        let rows = version_rows(&manifest(), "", true, Some(&supported));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "1.21.11");
    }

    #[test]
    fn existing_instances_never_jump_to_another_version() {
        let current = ("1.8.9".to_string(), LoaderKind::Forge, None);
        let neoforge = HashSet::from(["26.3".to_string()]);
        let forge = HashSet::from(["26.3".to_string(), "1.8.9".to_string()]);
        let pick = |current: Option<&Build>, supported| fallback(&manifest(), current, supported);
        assert_eq!(pick(Some(&current), Some(&neoforge)), None);
        assert_eq!(pick(Some(&current), Some(&forge)).as_deref(), Some("1.8.9"));
        assert_eq!(pick(Some(&current), None).as_deref(), Some("1.8.9"));
        assert_eq!(pick(None, Some(&neoforge)).as_deref(), Some("26.3"));
    }

    #[test]
    fn rows_carry_kind_and_date() {
        let rows = version_rows(&manifest(), "", true, None);
        assert_eq!(rows[0].kind, VersionKind::Snapshot);
        assert_eq!(rows[1].kind, VersionKind::Latest);
        assert_eq!(rows[3].kind, VersionKind::Old);
        assert_eq!(rows[1].date, "2026-09-15");
    }
}
