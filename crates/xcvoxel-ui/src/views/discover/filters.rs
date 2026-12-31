//! Filters next to the results.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, FontWeight, SharedString, div, px};
use xcvoxel_core::{ContentType, LoaderKind};
use xcvoxel_store::{
    DependencyFilterKind, FilterKind, ProjectSummary, ReleaseChannel, SearchQuery, SortBy,
};

use super::{DiscoverPage, TYPING_PAUSE, releases};
use crate::assets::instance_icon;
use crate::backend;
use crate::components::{
    button, card, checkbox, hint, icon_button, icon_plate, list_item, pressable, remote_icon,
    small_icon, store_icon, u,
};
use crate::skeleton;
use crate::state::{InstanceTab, LauncherState};
use crate::theme_bridge::XcPalette;
use crate::views::library::version_line;

pub(super) const PANEL_WIDTH: f32 = 268.0;
/// Options of a group before the user asks for the rest.
const FEW_VERSIONS: usize = 7;
const FEW_LOADERS: usize = 3;
const FEW_OPTIONS: usize = 8;
/// Projects offered while typing.
const NEEDS_OFFERED: usize = 5;

/// Loaders people make mods for, the most common first.
const LOADERS: [LoaderKind; 9] = [
    LoaderKind::Fabric,
    LoaderKind::NeoForge,
    LoaderKind::Forge,
    LoaderKind::Quilt,
    LoaderKind::LegacyFabric,
    LoaderKind::Babric,
    LoaderKind::Ornithe,
    LoaderKind::LiteLoader,
    LoaderKind::Cleanroom,
];

/// One selected project in the "Depends on" / "Contains" filter, with its dependency kind.
#[derive(Clone)]
pub(super) struct SelectedNeed {
    pub project: ProjectSummary,
    pub kind: DependencyFilterKind,
}

/// What the user narrowed the search down to.
#[derive(Default)]
pub(super) struct Filters {
    /// The first store is searched until the user picks another one.
    pub store: Option<String>,
    pub all_stores: bool,
    pub mc_versions: Vec<String>,
    pub loaders: Vec<LoaderKind>,
    pub without_loaders: Vec<LoaderKind>,
    /// Ids of filters of the store.
    pub options: Vec<String>,
    pub without: Vec<String>,
    pub release_types: Vec<ReleaseChannel>,
    pub needs: Vec<SelectedNeed>,
    pub sort: SortBy,
    pub reversed: bool,
}

impl Filters {
    /// Drop what only has a meaning for one store and type of content.
    pub fn forget_options(&mut self) {
        self.options.clear();
        self.without.clear();
        self.needs.clear();
        self.release_types.clear();
    }

    fn count(&self) -> usize {
        self.mc_versions.len()
            + self.loaders.len()
            + self.without_loaders.len()
            + self.options.len()
            + self.without.len()
            + self.release_types.len()
            + self.needs.len()
    }
}

/// Something results can be filtered by.
#[derive(Clone)]
enum Filter {
    Version(String),
    Loader(LoaderKind),
    ReleaseType(ReleaseChannel),
    /// Id of a filter of the store.
    Option(String),
    /// The same, but the user never wants it, so it is saved.
    Never(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Off,
    On,
    Without,
}

/// What clicking a chip does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ways {
    On,
    Without,
    Both,
}

struct Chip {
    filter: Filter,
    label: SharedString,
    icon: Option<AnyElement>,
}

fn put<T: PartialEq>(list: &mut Vec<T>, value: T, wanted: bool) {
    list.retain(|one| *one != value);
    if wanted {
        list.push(value);
    }
}

/// Texts of filters that are the same in every store. Categories keep the names their store
/// gives them.
fn option_label(state: &LauncherState, name: &str) -> SharedString {
    state.t(match name {
        "client" => "side.client",
        "server" => "side.server",
        "open_source" => "filter.open_source",
        "more_files" => "filter.more_files",
        "ai_content" => "filter.ai_content",
        "ai_content_code" => "filter.ai_content_code",
        "ai_content_assets" => "filter.ai_content_assets",
        "ai_content_text" => "filter.ai_content_text",
        "ai_functionality" => "filter.ai_functionality",
        "advertisements" => "filter.advertisements",
        "telemetry" => "filter.telemetry",
        "telemetry_opt_in" => "filter.telemetry_opt_in",
        "telemetry_opt_out" => "filter.telemetry_opt_out",
        "telemetry_always_active" => "filter.telemetry_always_active",
        "epilepsy_triggers" => "filter.epilepsy_triggers",
        "system_interactions" => "filter.system_interactions",
        "paid_features" => "filter.paid_features",
        "archived" => "filter.archived",
        other => return other.to_string().into(),
    })
}

fn option_icon(name: &str) -> Option<IconName> {
    match name {
        "client" => Some(IconName::Monitor),
        "server" => Some(IconName::Server),
        _ => None,
    }
}

fn group_title(kind: FilterKind) -> &'static str {
    match kind {
        FilterKind::Environment => "filter.environment",
        FilterKind::Loader => "filter.shader_loader",
        FilterKind::Category => "filter.category",
        FilterKind::Feature => "filter.feature",
        FilterKind::Resolution => "filter.resolution",
        FilterKind::Performance => "filter.performance",
        FilterKind::Details => "filter.details",
        FilterKind::Disclosure => "filter.disclosure",
    }
}

impl DiscoverPage {
    fn mark_of(&self, filter: &Filter, state: &LauncherState) -> Mark {
        let filters = &self.filters;
        let (on, without) = match filter {
            Filter::Version(version) => (filters.mc_versions.contains(version), false),
            Filter::Loader(loader) => {
                (filters.loaders.contains(loader), filters.without_loaders.contains(loader))
            }
            Filter::ReleaseType(ch) => (filters.release_types.contains(ch), false),
            Filter::Option(id) => (filters.options.contains(id), filters.without.contains(id)),
            Filter::Never(id) => (false, state.config.discover.without.contains(id)),
        };
        match (on, without) {
            (true, _) => Mark::On,
            (_, true) => Mark::Without,
            _ => Mark::Off,
        }
    }

    fn set_mark(&mut self, filter: Filter, mark: Mark, cx: &mut Context<Self>) {
        let (on, without) = (mark == Mark::On, mark == Mark::Without);
        let filters = &mut self.filters;
        match filter {
            Filter::Version(version) => put(&mut filters.mc_versions, version, on),
            Filter::Loader(loader) => {
                put(&mut filters.loaders, loader, on);
                put(&mut filters.without_loaders, loader, without);
            }
            Filter::ReleaseType(ch) => put(&mut filters.release_types, ch, on),
            Filter::Option(id) => {
                put(&mut filters.options, id.clone(), on);
                put(&mut filters.without, id, without);
            }
            Filter::Never(id) => self.shell.update(cx, |shell, _| {
                put(&mut shell.state.config.discover.without, id, without);
                shell.state.save_config();
            }),
        }
        self.load(Duration::ZERO, cx);
    }

    fn set_store(&mut self, store: Option<String>, cx: &mut Context<Self>) {
        self.filters.all_stores = store.is_none();
        self.filters.store = store;
        self.filters.forget_options();
        self.needs_task = None;
        self.needs_found.clear();
        self.load_groups(cx);
        self.load(Duration::ZERO, cx);
    }

    /// Look for projects by the name typed below "Depends on".
    pub(super) fn find_needed(&mut self, cx: &mut Context<Self>) {
        let text = self.needs_search.read(cx).value().trim().to_string();
        let Some(store) = self.store(cx).filter(|_| !text.is_empty()) else {
            self.needs_task = None;
            self.needs_found.clear();
            cx.notify();
            return;
        };
        let launcher = backend::launcher(cx);
        let work = async move {
            tokio::time::sleep(TYPING_PAUSE).await;
            let query =
                SearchQuery { text, limit: NEEDS_OFFERED, ..SearchQuery::new(ContentType::Mod) };
            launcher.registry().search(&query, Some(&store)).await
        };
        self.needs_task = Some(backend::run(cx, work, |this, found, _| {
            this.needs_found = found.hits.into_iter().map(|hit| hit.project).collect();
        }));
    }

    // ---- Interface --------------------------------------------------------------------------

    fn chip(
        &self,
        Chip { filter, label, icon }: Chip,
        ways: Ways,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let mark = self.mark_of(&filter, state);
        let id = match &filter {
            Filter::Version(id) | Filter::Option(id) | Filter::Never(id) => id.clone(),
            Filter::Loader(loader) => loader.as_str().to_string(),
            Filter::ReleaseType(ch) => format!("ch-{ch:?}"),
        };
        let (ground, color) = match mark {
            Mark::Off => (p.bg_input, p.text_secondary),
            Mark::On => (p.accent_aqua_soft, p.accent_aqua),
            Mark::Without => (p.status_danger.alpha(0.16), p.status_danger),
        };
        let turn = |way: Mark| {
            let filter = filter.clone();
            let next = if mark == way { Mark::Off } else { way };
            cx.listener(move |this, _, _, cx| this.set_mark(filter.clone(), next, cx))
        };
        let part = |name: &str, label: SharedString| {
            pressable(SharedString::from(format!("{name}-{id}")), label, p)
                .flex()
                .items_center()
                .h_full()
                .rounded(p.radius_sm)
                .hover(move |s| s.bg(p.bg_elevated.alpha(0.8)))
        };
        let ban = || Icon::new(IconName::Ban).size(u(13.0)).flex_none();
        let main = if ways == Ways::Without { Mark::Without } else { Mark::On };
        h_flex()
            .h(u(28.0))
            .max_w_full()
            .rounded(p.radius_sm)
            .bg(ground)
            .text_color(color)
            .text_size(u(13.0))
            .child(
                part("filter", label.clone())
                    .aria_selected(mark == main)
                    .min_w(u(50.0))
                    .justify_center()
                    .px(u(9.0))
                    .gap(u(6.0))
                    .children(icon)
                    .when(ways == Ways::Without, |el| el.child(ban()))
                    .child(div().min_w_0().truncate().child(label.clone()))
                    .on_click(turn(main)),
            )
            .when(ways == Ways::Both, |chip| {
                let hint = state.tf("filter.without", &[("name", &label)]);
                chip.child(
                    part("without", hint)
                        .px(u(7.0))
                        .when(mark == Mark::Off, |el| el.text_color(p.text_muted))
                        .child(ban())
                        .on_click(turn(Mark::Without)),
                )
            })
            .into_any_element()
    }

    /// Title and chips. All but the first `few` are hidden until the user asks for them.
    fn group(
        &self,
        title: &'static str,
        chips: Vec<Chip>,
        few: usize,
        ways: Ways,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let open = self.expanded.contains(title);
        // One more is not worth a click.
        let few = if chips.len() <= few + 1 { chips.len() } else { few };
        let hidden = chips.len() - few;
        let chips: Vec<_> = chips
            .into_iter()
            .enumerate()
            .filter(|(ix, chip)| {
                open || *ix < few || self.mark_of(&chip.filter, state) != Mark::Off
            })
            .map(|(_, chip)| self.chip(chip, ways, state, cx))
            .collect();
        let more = (hidden > 0).then(|| {
            let label = match open {
                true => state.t("filter.less"),
                false => state.tn("filter.more", hidden),
            };
            pressable(title, label.clone(), p)
                .flex()
                .items_center()
                .h(u(28.0))
                .px(u(8.0))
                .rounded(p.radius_sm)
                .text_size(u(13.0))
                .text_color(p.text_muted)
                .hover(move |s| s.text_color(p.text_primary))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.expanded.remove(title) {
                        this.expanded.insert(title);
                    }
                    cx.notify();
                }))
        });
        let chips = h_flex().flex_wrap().gap(u(6.0)).children(chips).children(more);
        v_flex().gap(u(8.0)).child(group_label(state.t(title))).child(chips).into_any_element()
    }

    /// Group with the filters of a kind the store has.
    fn store_group(
        &self,
        kind: FilterKind,
        ways: Ways,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let group = self.groups.iter().find(|group| group.kind == kind)?;
        let chips = group.options.iter().map(|option| Chip {
            filter: match kind {
                FilterKind::Disclosure => Filter::Never(option.id.clone()),
                _ => Filter::Option(option.id.clone()),
            },
            label: option_label(state, &option.name),
            icon: option_icon(&option.name).map(|icon| small_icon(icon).into_any_element()),
        });
        Some(self.group(group_title(kind), chips.collect(), FEW_OPTIONS, ways, state, cx))
    }

    fn stores(&self, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        let p = state.palette;
        let stores = self.offering(cx);
        if stores.len() < 2 {
            return None;
        }
        let current = self.store(cx);
        let all = (None, state.t("discover.all_stores"));
        let named = stores.into_iter().map(|id| (Some(id.clone()), state.store_name(&id)));
        let chips = named.chain([all]).enumerate().map(|(ix, (store, name))| {
            let icon = store.as_ref().and_then(|id| state.store(id));
            let is_current = store == current;
            pressable(("store", ix), name.clone(), p)
                .aria_selected(is_current)
                .flex()
                .items_center()
                .h(u(28.0))
                .px(u(9.0))
                .gap(u(6.0))
                .rounded(p.radius_sm)
                .text_size(u(13.0))
                .children(icon.map(|store| store_icon(store, 15.0, p)))
                .map(|el| match is_current {
                    true => el.bg(p.accent_aqua_soft).text_color(p.accent_aqua),
                    false => el
                        .bg(p.bg_input)
                        .text_color(p.text_secondary)
                        .hover(move |s| s.bg(p.bg_elevated)),
                })
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| this.set_store(store.clone(), cx)))
        });
        let chips = h_flex().flex_wrap().gap(u(6.0)).children(chips);
        let label = group_label(state.t("filter.store"));
        Some(v_flex().gap(u(8.0)).child(label).child(chips).into_any_element())
    }

    fn versions(&self, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        let p = state.palette;
        let text = self.version_search.read(cx).value().trim().to_lowercase();
        let mut versions = releases(state);
        if versions.is_empty() {
            return None;
        }
        let few = match text.is_empty() {
            true => FEW_VERSIONS,
            false => {
                versions.retain(|version| version.contains(&text));
                if versions.is_empty() {
                    let all = state.mojang_manifest.iter().flat_map(|manifest| &manifest.versions);
                    versions = all.map(|v| v.id.clone()).filter(|v| v.contains(&text)).collect();
                }
                FEW_VERSIONS * 3
            }
        };
        let chip = |version: String| Chip {
            label: version.clone().into(),
            filter: Filter::Version(version),
            icon: None,
        };
        let chips = versions.into_iter().map(chip).collect();
        let search = Input::new(&self.version_search)
            .small()
            .prefix(small_icon(IconName::Search).text_color(p.text_muted))
            .cleanable(true);
        let group = self.group("filter.version", chips, few, Ways::On, state, cx);
        Some(v_flex().gap(u(8.0)).child(group).child(search).into_any_element())
    }

    fn loaders(&self, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        let matters = matches!(self.shown.content, ContentType::Mod | ContentType::Modpack);
        let chips = || {
            let chip = |loader: LoaderKind| Chip {
                filter: Filter::Loader(loader),
                label: loader.display_name().into(),
                icon: Some(instance_icon(loader.default_icon_key(), u(14.0))),
            };
            LOADERS.map(chip).into()
        };
        // Only stores with a fine search can leave loaders out.
        let ways = if self.fine_search(cx) { Ways::Both } else { Ways::On };
        matters.then(|| self.group("create.loader", chips(), FEW_LOADERS, ways, state, cx))
    }

    fn fine_search(&self, cx: &Context<Self>) -> bool {
        self.store(cx).is_some_and(|store| {
            let registry = backend::launcher(cx).registry();
            registry.get(&store).is_ok_and(|store| store.info().capabilities.fine_search)
        })
    }

    /// Projects the results have to need, or contain if they are modpacks.
    fn needs(&self, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.fine_search(cx) {
            return None;
        }
        let p = state.palette;
        let show_kind = self.shown.content != ContentType::Modpack;
        let kinds = [
            (DependencyFilterKind::Required, "filter.dep_required"),
            (DependencyFilterKind::Optional, "filter.dep_optional"),
            (DependencyFilterKind::Any, "filter.dep_any"),
        ];
        let chosen = self.filters.needs.iter().enumerate().map(|(ix, need)| {
            let project = &need.project;
            let current = need.kind;
            let header = h_flex()
                .w_full()
                .items_center()
                .gap(u(8.0))
                .child(remote_icon(project.icon_url.as_deref(), &project.title, 22.0, p))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(u(13.0))
                        .text_color(p.text_primary)
                        .child(project.title.clone()),
                )
                .child(
                    icon_button(("needs-not", ix), state.t("action.remove"), IconName::X, p)
                        .size(u(24.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.filters.needs.remove(ix);
                            this.load(Duration::ZERO, cx);
                        })),
                );
            let mode_bar = show_kind.then(|| {
                h_flex()
                    .w_full()
                    .h(u(24.0))
                    .p(px(2.0))
                    .gap(px(2.0))
                    .rounded(p.radius_sm)
                    .bg(p.bg_base)
                    .children(kinds.into_iter().enumerate().map(|(k_ix, (kind, key))| {
                        let active = current == kind;
                        let label = state.t(key);
                        pressable(
                            SharedString::from(format!("needs-kind-{ix}-{k_ix}")),
                            label.clone(),
                            p,
                        )
                        .aria_selected(active)
                        .flex()
                        .flex_1()
                        .h_full()
                        .items_center()
                        .justify_center()
                        .px(u(4.0))
                        .rounded(p.radius_sm - px(2.0))
                        .text_size(u(12.0))
                        .when(active, |el| {
                            el.bg(p.accent_aqua_soft)
                                .text_color(p.accent_aqua)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!active, |el| {
                            el.text_color(p.text_muted).hover(move |s| s.text_color(p.text_primary))
                        })
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(entry) = this.filters.needs.get_mut(ix)
                                && entry.kind != kind
                            {
                                entry.kind = kind;
                                this.load(Duration::ZERO, cx);
                            }
                        }))
                    }))
            });
            v_flex()
                .w_full()
                .p(u(6.0))
                .gap(u(6.0))
                .rounded(p.radius_sm)
                .bg(p.bg_input)
                .border_1()
                .border_color(p.border_subtle)
                .child(header)
                .children(mode_bar)
        });
        let found = self
            .needs_found
            .iter()
            .filter(|project| !self.filters.needs.iter().any(|n| n.project.id == project.id))
            .enumerate()
            .map(|(ix, project)| {
                let project = project.clone();
                list_item(("needs", ix), project.title.clone(), p)
                    .h(u(34.0))
                    .px(u(6.0))
                    .gap(u(8.0))
                    .child(remote_icon(project.icon_url.as_deref(), &project.title, 22.0, p))
                    .child(div().min_w_0().truncate().child(project.title.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.filters.needs.iter().any(|n| n.project.id == project.id) {
                            this.filters.needs.push(SelectedNeed {
                                project: project.clone(),
                                kind: DependencyFilterKind::Required,
                            });
                        }
                        this.needs_task = None;
                        this.needs_found.clear();
                        this.needs_search.update(cx, |search, cx| search.set_value("", window, cx));
                        this.load(Duration::ZERO, cx);
                    }))
            });
        let title = match self.shown.content {
            ContentType::Modpack => "filter.contains",
            _ => "filter.needs",
        };
        Some(
            v_flex()
                .gap(u(8.0))
                .child(group_label(state.t(title)))
                .when(!self.filters.needs.is_empty(), |el| {
                    el.child(v_flex().w_full().gap(u(6.0)).children(chosen))
                })
                .child(
                    Input::new(&self.needs_search)
                        .small()
                        .prefix(small_icon(IconName::Search).text_color(p.text_muted))
                        .cleanable(true),
                )
                .children(found)
                .into_any_element(),
        )
    }

    /// The instance everything is for, which decides on the version and the loader.
    fn target(&self, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        let p = state.palette;
        let inst = self.instance(state)?;
        let (shell, content, inst_id) = (self.shell.clone(), self.shown.content, inst.id.clone());
        let (back_shell, back_id) = (self.shell.clone(), inst.id.clone());
        let extra = state.compatible_versions.get(&inst.id);
        let subtitle: SharedString = if self.filters_unlocked {
            state.t("filter.custom_filters")
        } else if let Some(extra) = extra.filter(|v| !v.is_empty()) {
            format!("{} (+{})", version_line(inst), extra.join(", ")).into()
        } else {
            version_line(inst)
        };
        let back_tip = state.tf("discover.back_to_instance", &[("name", &inst.name)]);
        let unlocked = self.filters_unlocked;
        let lock_label =
            state.t(if unlocked { "filter.lock_instance" } else { "filter.unlock_instance" });
        let lock_btn = icon_button(
            "toggle-instance-lock",
            lock_label,
            if unlocked { IconName::LockOpen } else { IconName::Lock },
            p,
        )
        .size(u(28.0))
        .when(unlocked, |el| el.bg(p.accent_aqua_soft).text_color(p.accent_aqua))
        .on_click(cx.listener(move |this, _, _, cx| {
            if this.filters_unlocked {
                this.filters_unlocked = false;
                this.filters.mc_versions.clear();
                this.filters.loaders.clear();
                this.filters.without_loaders.clear();
            } else {
                let state = &this.shell.read(cx).state;
                if let Some(inst) = state.instance(&inst_id) {
                    this.filters.mc_versions = state.accepted_mc_versions(inst);
                    this.filters.loaders = inst.loader.compatible_mod_loaders().to_vec();
                    this.filters.without_loaders.clear();
                }
                this.filters_unlocked = true;
            }
            this.load(Duration::ZERO, cx);
        }));
        Some(
            h_flex()
                .gap(u(6.0))
                .child(
                    pressable("target-instance", back_tip, p)
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(u(10.0))
                        .p(u(3.0))
                        .m(u(-3.0))
                        .rounded(p.radius_sm)
                        .hover(move |s| s.bg(p.bg_elevated))
                        .child(icon_plate(&inst.icon_key, &inst.plate, 36.0, p))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(inst.name.clone()))
                                .child(
                                    hint(subtitle, p)
                                        .truncate()
                                        .when(unlocked, |el| el.text_color(p.accent_aqua)),
                                ),
                        )
                        .on_click(move |_, _, cx| {
                            back_shell.update(cx, |shell, cx| {
                                shell.open_instance(&back_id, InstanceTab::with(content), cx);
                            });
                        }),
                )
                .child(lock_btn)
                .child(
                    icon_button("any-instance", state.t("discover.any_instance"), IconName::X, p)
                        .size(u(28.0))
                        .on_click(move |_, _, cx| {
                            shell.update(cx, |shell, cx| shell.open_discover(content, None, cx));
                        }),
                )
                .into_any_element(),
        )
    }

    /// Hide projects that are already installed in the target instance.
    fn hide_installed_toggle(
        &self,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        self.instance(state)?;
        Some(
            checkbox("hide-installed")
                .label(state.t("filter.hide_installed"))
                .checked(state.config.discover.hide_installed)
                .on_click(cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.shell.update(cx, |shell, _| {
                        shell.state.config.discover.hide_installed = on;
                        shell.state.save_config();
                    });
                    this.load(Duration::ZERO, cx);
                }))
                .into_any_element(),
        )
    }

    /// Only where one of the searched stores can tell them apart.
    fn release_types(&self, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        let (registry, only) = (backend::launcher(cx).registry(), self.store(cx));
        let mut stores = registry.offering(self.shown.content).map(|store| store.info());
        let is_searched = |id: &String| only.as_ref().is_none_or(|only| only == id);
        if !stores.any(|store| is_searched(&store.id) && store.capabilities.release_types) {
            return None;
        }
        let chips = [
            (ReleaseChannel::Release, "channel.release"),
            (ReleaseChannel::Beta, "channel.beta"),
            (ReleaseChannel::Alpha, "channel.alpha"),
        ]
        .map(|(ch, key)| Chip { filter: Filter::ReleaseType(ch), label: state.t(key), icon: None })
        .into();
        Some(self.group("filter.release_type", chips, 3, Ways::On, state, cx))
    }

    pub(super) fn filter_panel(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let group = |kind, ways| self.store_group(kind, ways, state, cx);
        let target = self.target(state, cx);
        let show_version_and_loader = target.is_none() || self.filters_unlocked;
        let first = [
            target,
            self.hide_installed_toggle(state, cx),
            self.stores(state, cx),
            show_version_and_loader.then(|| self.versions(state, cx)).flatten(),
            show_version_and_loader.then(|| self.loaders(state, cx)).flatten(),
            group(FilterKind::Loader, Ways::Both),
            group(FilterKind::Environment, Ways::On),
            self.release_types(state, cx),
        ];
        let second = [
            (self.groups_task.is_some() && self.groups.is_empty()).then(|| outline(p)),
            group(FilterKind::Category, Ways::Both),
            group(FilterKind::Feature, Ways::Both),
            group(FilterKind::Resolution, Ways::Both),
            group(FilterKind::Performance, Ways::Both),
            self.needs(state, cx),
        ];
        let more =
            [group(FilterKind::Details, Ways::On), group(FilterKind::Disclosure, Ways::Without)];
        let panel =
            |groups: Vec<AnyElement>| card(p).flex_none().p(u(14.0)).gap(u(16.0)).children(groups);
        let list = |groups: Vec<Option<AnyElement>>| groups.into_iter().flatten().collect();
        let (first, second, more): (Vec<_>, Vec<_>, Vec<_>) =
            (list(first.into()), list(second.into()), list(more.into()));

        let open = self.expanded.contains("filter.advanced");
        let advanced = (!more.is_empty()).then(|| {
            let label = state.t("filter.advanced");
            let toggle = pressable("advanced", label.clone(), p)
                .aria_expanded(open)
                .flex()
                .items_center()
                .justify_between()
                .child(group_label(label))
                .child(small_icon(match open {
                    true => IconName::ChevronUp,
                    false => IconName::ChevronDown,
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.expanded.remove("filter.advanced") {
                        this.expanded.insert("filter.advanced");
                    }
                    cx.notify();
                }));
            card(p)
                .flex_none()
                .p(u(14.0))
                .gap(u(16.0))
                .child(toggle)
                .when(open, |card| card.children(more))
        });
        let count = self.filters.count();
        let reset = (count > 0).then(|| {
            button("reset-filters")
                .ghost()
                .small()
                .icon(small_icon(IconName::RotateCcw))
                .label(state.tn("filter.reset", count))
                .on_click(cx.listener(|this, _, window, cx| {
                    let old = std::mem::take(&mut this.filters);
                    this.filters = Filters {
                        store: old.store,
                        all_stores: old.all_stores,
                        sort: old.sort,
                        reversed: old.reversed,
                        ..Filters::default()
                    };
                    this.needs_task = None;
                    this.needs_found.clear();
                    this.needs_search.update(cx, |search, cx| search.set_value("", window, cx));
                    this.load(Duration::ZERO, cx);
                }))
        });
        v_flex()
            .id("filters")
            .flex_none()
            .w(u(PANEL_WIDTH))
            .h_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap(u(10.0))
                    .pb(u(10.0))
                    .children(reset)
                    .when(!first.is_empty(), |el| el.child(panel(first)))
                    .when(!second.is_empty(), |el| el.child(panel(second)))
                    .children(advanced),
            )
            .into_any_element()
    }
}

/// Groups of the store, before it said which ones it has.
fn outline(p: XcPalette) -> AnyElement {
    let chips = [92.0, 116.0, 74.0, 104.0, 84.0, 128.0, 96.0, 70.0];
    let chips = chips.map(|width| skeleton::block(width, 28.0, p));
    let title = skeleton::line(0.4, 12.0, p);
    let chips = h_flex().flex_wrap().gap(u(6.0)).children(chips);
    skeleton::outline(v_flex().gap(u(12.0)).child(title).child(chips))
}

fn group_label(text: SharedString) -> impl IntoElement {
    div().text_size(u(14.0)).font_weight(FontWeight::SEMIBOLD).child(text)
}
