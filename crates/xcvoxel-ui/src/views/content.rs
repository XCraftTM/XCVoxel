//! Mods, resource packs, shaders and data packs of an instance.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::scroll::{ScrollableElement as _, ScrollbarAxis};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, ClickEvent, Context, ElementId, Entity, Hsla, KeyDownEvent, ScrollStrategy,
    SharedString, Subscription, Task, UniformListScrollHandle, Window, div, uniform_list,
};
use xcvoxel_app::Launcher;
use xcvoxel_core::{ContentSort, ContentType, InstanceRecord, LoaderKind, ModUpdateChannel};
use xcvoxel_instance::content::{ContentProblem, DISABLED_SUFFIX, find_problems_for};
use xcvoxel_instance::index::enabled_name;
use xcvoxel_instance::{ContentIndex, ContentItem, ContentKind, TrackedFile};
use xcvoxel_store::{ContentUpdates, InstallPlan, ManualDownload, UpdateCandidate};

use crate::backend;
use crate::components::{
    Disableable as _, ListScroll as _, Menu, MenuItem, NeedsInternet as _, bar, button, choice,
    empty_state, hint, icon_button, list_item, list_slot, local_icon, more_button, notice_box,
    pick_box, pickable_entry, reverse_button, segmented, small_icon, switch, title_link, u,
};
use crate::dialogs::install::install_items;
use crate::dialogs::{confirm, export_mods, pick_files, review};
use crate::format::version_range;
use crate::list_keys::{ListKey, ListKeys};
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::{Browse, FocusTarget, InstanceTab, LauncherState, NoticeKind, Page};

const ROW_HEIGHT: f32 = 54.0;
/// How often the download folder is checked for files from the browser.
const BROWSER_CHECK: Duration = Duration::from_secs(2);
/// Problems shown at once; more would push the list out of the window.
const MAX_PROBLEMS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Enabled,
    Disabled,
    Outdated,
    /// The version before the last update is still there.
    Updated,
    /// Mod or pack does not fit the instance's Minecraft version or loader.
    Incompatible,
}

const FILTERS: [(Filter, &str); 6] = [
    (Filter::All, "content.filter_all"),
    (Filter::Enabled, "content.filter_enabled"),
    (Filter::Disabled, "content.filter_disabled"),
    (Filter::Outdated, "content.filter_outdated"),
    (Filter::Updated, "content.filter_updated"),
    (Filter::Incompatible, "content.filter_incompatible"),
];

const CONTENT_SORTS: [(ContentSort, &str); 5] = [
    (ContentSort::Name, "content.sort_name"),
    (ContentSort::Enabled, "content.sort_enabled"),
    (ContentSort::Size, "content.sort_size"),
    (ContentSort::Modified, "content.sort_modified"),
    (ContentSort::Source, "content.sort_source"),
];

const UPDATE_CHANNELS: [(ModUpdateChannel, &str); 3] = [
    (ModUpdateChannel::Release, "content.channel_release"),
    (ModUpdateChannel::Beta, "content.channel_beta"),
    (ModUpdateChannel::Alpha, "content.channel_alpha"),
];

struct Folder {
    items: HashMap<ContentKind, Vec<ContentItem>>,
    /// Versions that were there before the current ones.
    previous: HashMap<ContentKind, Vec<TrackedFile>>,
    /// Tracked entries from `.index` whose files are currently missing on disk.
    missing_tracked: HashMap<ContentKind, Vec<TrackedFile>>,
    problems: Vec<ContentProblem>,
    manual: Vec<ManualDownload>,
}

enum UpdateCheck {
    Running(#[allow(dead_code, reason = "dropping it cancels the check")] Task<()>),
    Done(ContentUpdates),
}

pub struct ContentTab {
    shell: Entity<XcVoxelShell>,
    id: String,
    kind: ContentKind,
    seen: Option<u64>,
    folder: Option<Folder>,
    scan: Option<Task<()>>,
    updates: HashMap<ContentKind, UpdateCheck>,
    /// Accepted Minecraft versions and loader the updates were looked up for.
    target: Option<(Vec<String>, LoaderKind)>,
    search: Entity<InputState>,
    filter: Filter,
    /// Files the user marked, by their name without `.disabled`.
    selected: HashSet<String>,
    keys: ListKeys,
    /// Indices of the items that match the search.
    visible: Vec<usize>,
    scroll: UniformListScrollHandle,
    /// Looks for files from the browser while some are missing.
    watcher: Option<Task<()>>,
    _subscription: Subscription,
}

/// Name that stays the same when a file is switched off.
fn key(item: &ContentItem) -> &str {
    enabled_name(&item.file_name)
}

/// The file may have been switched on or off since the update was found.
fn is_for(update: &UpdateCandidate, item: &ContentItem) -> bool {
    enabled_name(&update.file_name) == key(item)
}

pub fn kind_label(kind: ContentKind) -> &'static str {
    type_label(kind.content_type())
}

pub fn type_label(content: ContentType) -> &'static str {
    match content {
        ContentType::Modpack => "type.modpacks",
        ContentType::Mod => "type.mods",
        ContentType::ResourcePack => "type.resource_packs",
        ContentType::Shader => "type.shaders",
        ContentType::DataPack => "type.data_packs",
        ContentType::World => "type.worlds",
    }
}

fn add_label(kind: ContentKind) -> &'static str {
    match kind {
        ContentKind::Mod => "content.add_mods",
        ContentKind::ResourcePack => "content.add_resource_packs",
        ContentKind::Shader => "content.add_shaders",
        ContentKind::DataPack => "content.add_data_packs",
    }
}

pub fn kind_icon(content: ContentType) -> IconName {
    match content {
        ContentType::Modpack => IconName::Package,
        ContentType::Mod => IconName::Puzzle,
        ContentType::ResourcePack => IconName::Image,
        ContentType::Shader => IconName::Sparkles,
        ContentType::DataPack => IconName::Braces,
        ContentType::World => IconName::Globe,
    }
}

/// The mod that makes the game load shader packs.
fn shader_mod(loader: LoaderKind) -> Option<&'static str> {
    match loader {
        LoaderKind::Fabric | LoaderKind::Quilt | LoaderKind::NeoForge => Some("iris"),
        LoaderKind::Forge => Some("oculus"),
        _ => None,
    }
}

fn matches(item: &ContentItem, query: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(query);
    query.is_empty()
        || has(item.title())
        || has(&item.file_name)
        || item
            .meta
            .as_ref()
            .is_some_and(|meta| has(&meta.id) || meta.authors.iter().any(|a| has(a)))
}

/// Show an item the way it is once it was switched on or off. The next click needs its new path.
pub fn show_switched(item: &mut ContentItem, on: bool) {
    let name = enabled_name(&item.file_name);
    let name = if on { name.to_string() } else { format!("{name}{DISABLED_SUFFIX}") };
    item.path.set_file_name(&name);
    (item.file_name, item.enabled) = (name, on);
}

impl XcVoxelShell {
    /// Switch mods or packs on or off.
    pub fn switch_content(
        &mut self,
        id: &str,
        items: Vec<ContentItem>,
        on: bool,
        cx: &mut Context<Self>,
    ) {
        /// Quick clicks wait for each other, because only one change at a time is possible.
        static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

        let Some(inst) = self.state.instance(id).cloned() else {
            return;
        };
        let launcher = backend::launcher(cx);
        let work = async move {
            let _turn = TURN.lock().await;
            launcher.switch_content(&inst, items, on).await
        };
        backend::run(cx, work, |shell: &mut Self, result, cx| {
            shell.state.check(result);
            shell.files_changed(cx);
        })
        .detach();
    }

    /// Swap files with the versions that were there before.
    pub fn go_back(&mut self, id: &str, items: Vec<ContentItem>, cx: &mut Context<Self>) {
        let Some(inst) = self.state.instance(id).cloned() else {
            return;
        };
        let (launcher, for_work) = (backend::launcher(cx), items.clone());
        let work = async move { launcher.go_back(&inst, for_work).await };
        backend::run(cx, work, move |shell: &mut Self, result, cx| {
            if shell.state.check(result).is_some() {
                let names = shell.state.first_and_more(items.iter().map(ContentItem::title));
                let title = shell.state.tf("content.went_back", &[("names", &names)]);
                let body = shell.state.t("content.went_back_body").to_string();
                shell.state.notify(NoticeKind::Success, title, Some(body));
            }
            shell.files_changed(cx);
        })
        .detach();
    }
}

impl ContentTab {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        id: String,
        kind: ContentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = shell.read(cx).state.t("content.search");
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let _subscription = cx.subscribe(&search, |this: &mut Self, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.start_over(cx);
            }
        });
        Self {
            shell,
            id,
            kind,
            seen: None,
            folder: None,
            scan: None,
            updates: HashMap::new(),
            target: None,
            search,
            filter: Filter::All,
            selected: HashSet::new(),
            keys: ListKeys::new(cx),
            visible: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            watcher: None,
            _subscription,
        }
    }

    // ---- Data -------------------------------------------------------------------------------

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.shell.update(cx, |shell, _| shell.state.focus_request.take()) {
            Some(FocusTarget::Search) => {
                self.search.update(cx, |search, cx| search.focus(window, cx));
            }
            Some(FocusTarget::List) => self.keys.focus.focus(window, cx),
            None => {}
        }
        if let Page::Instance(_, InstanceTab::Content(kind)) = *self.shell.read(cx).state.page()
            && kind != self.kind
        {
            self.set_kind(kind, cx);
        }
        let state = &self.shell.read(cx).state;
        if self.seen == Some(state.files_revision) {
            return;
        }
        self.seen = Some(state.files_revision);
        let Some(inst) = state.instance(&self.id).cloned() else {
            return;
        };
        let accepted = state.accepted_mc_versions(&inst);
        let target = Some((accepted.clone(), inst.loader));
        if self.target != target {
            self.target = target;
            self.updates.clear();
        }
        self.scan = Some(backend::run_blocking(
            cx,
            move |launcher| {
                let items: HashMap<_, _> = ContentKind::ALL
                    .into_iter()
                    .map(|kind| (kind, launcher.scan_content(&inst, kind)))
                    .collect();
                let previous = ContentKind::ALL
                    .into_iter()
                    .map(|kind| (kind, launcher.previous_versions(&inst, kind)))
                    .collect();
                let missing_tracked = ContentKind::ALL
                    .into_iter()
                    .map(|kind| (kind, launcher.missing_tracked(&inst, kind)))
                    .collect();
                Folder {
                    previous,
                    missing_tracked,
                    problems: find_problems_for(&items[&ContentKind::Mod], inst.loader, &accepted),
                    manual: launcher.manual_downloads(&inst),
                    items,
                }
            },
            |this, folder, cx| this.show(folder, cx),
        ));
    }

    fn show(&mut self, folder: Folder, cx: &mut Context<Self>) {
        let names: HashSet<_> = folder.items[&self.kind].iter().map(key).collect();
        self.selected.retain(|name| names.contains(name.as_str()));
        let old = self.folder.as_ref().map(|folder| &folder.items);
        self.updates.retain(|kind, check| {
            let UpdateCheck::Done(found) = check else {
                return true;
            };
            let items = &folder.items[kind];
            // Installed updates are not offered any more, nor those that turned out not to fit.
            found.updates.retain(|update| {
                items.iter().filter(|item| is_for(update, item)).any(|item| {
                    item.tracked.as_ref().is_some_and(|tracked| {
                        tracked.version_id == update.tracked.version_id
                            && tracked.rejected.as_ref() != Some(&update.version.id)
                    })
                })
            });
            // What was in the way of an update may be gone.
            found.held_back.is_empty() || old.is_some_and(|old| old[kind] == *items)
        });
        if folder.manual.is_empty() {
            self.watcher = None;
        } else if self.watcher.is_none() {
            self.watcher = Some(self.watch_downloads(cx));
        }
        self.folder = Some(folder);
        if !self.updates.contains_key(&self.kind) {
            self.check_updates(cx);
        }
    }

    fn instance<'a>(&self, state: &'a LauncherState) -> Option<&'a InstanceRecord> {
        state.instance(&self.id)
    }

    /// A running game needs its files, and a search for the mod that causes a problem its mods.
    fn is_locked(&self, state: &LauncherState) -> bool {
        let is_needed = state.is_active(&self.id) || state.culprit_searches.contains_key(&self.id);
        // The game can load packs again while it runs.
        state.is_changing(&self.id) || self.kind == ContentKind::Mod && is_needed
    }

    fn items(&self) -> &[ContentItem] {
        self.folder.as_ref().map_or(&[], |folder| &folder.items[&self.kind])
    }

    fn marked(&self) -> impl Iterator<Item = &ContentItem> {
        self.items().iter().filter(|item| self.selected.contains(key(item)))
    }

    fn found_updates(&self) -> &[UpdateCandidate] {
        match self.updates.get(&self.kind) {
            Some(UpdateCheck::Done(found)) => &found.updates,
            _ => &[],
        }
    }

    fn update_of(&self, item: &ContentItem) -> Option<&UpdateCandidate> {
        self.found_updates().iter().find(|update| is_for(update, item))
    }

    /// The version that was there before the one of a file.
    fn previous_of(&self, item: &ContentItem) -> Option<&TrackedFile> {
        let (folder, tracked) = (self.folder.as_ref()?, item.tracked.as_ref()?);
        folder.previous[&item.kind].iter().find(|old| old.is_same_project(tracked))
    }

    /// The mod that keeps a file from being updated.
    fn held_back_by(&self, item: &ContentItem) -> Option<&String> {
        match self.updates.get(&self.kind)? {
            UpdateCheck::Done(found) => found.held_back.get(&item.file_name),
            UpdateCheck::Running(_) => None,
        }
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        let kind = self.kind;
        if self.items().is_empty() {
            return;
        }
        let Some(inst) = self.instance(&self.shell.read(cx).state).cloned() else {
            return;
        };
        let launcher = backend::launcher(cx);
        let task = backend::run(
            cx,
            async move { launcher.check_updates(&inst, kind).await },
            move |this, result, cx| {
                let found = result.unwrap_or_else(|err| ContentUpdates {
                    errors: vec![this.shell.read(cx).state.explain(&err)],
                    ..ContentUpdates::default()
                });
                if found.recognized {
                    // Read the names and versions that are known now.
                    this.seen = None;
                }
                this.updates.insert(kind, UpdateCheck::Done(found));
            },
        );
        self.updates.insert(kind, UpdateCheck::Running(task));
        cx.notify();
    }

    fn watch_downloads(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some(work)) = this.read_with(cx, |this, cx| {
                    let inst = this.instance(&this.shell.read(cx).state).cloned()?;
                    let launcher = backend::launcher(cx);
                    Some(backend::start(cx, async move { launcher.collect_manual(&inst).await }))
                }) else {
                    return;
                };
                if work.await.is_ok_and(|count| count > 0) {
                    let updated = this.update(cx, |this, cx| {
                        this.shell.update(cx, |shell, cx| shell.files_changed(cx));
                    });
                    if updated.is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(BROWSER_CHECK).await;
            }
        })
    }

    // ---- Actions ----------------------------------------------------------------------------

    fn switch(&mut self, items: Vec<ContentItem>, enabled: bool, cx: &mut Context<Self>) {
        // Show it right away; the next scan corrects it if a file could not be renamed.
        if let Some(folder) = &mut self.folder {
            for item in folder.items.get_mut(&self.kind).into_iter().flatten() {
                if items.iter().any(|changed| changed.path == item.path) {
                    show_switched(item, enabled);
                }
            }
        }
        cx.notify();
        self.shell.update(cx, |shell, cx| {
            shell.switch_content(&self.id, items, enabled, cx);
        });
    }

    fn set_pinned(&mut self, item: &ContentItem, pinned: bool, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let (Some(inst), Some(tracked)) = (self.instance(state).cloned(), item.tracked.clone())
        else {
            return;
        };
        let kind = item.kind;
        let work = move |launcher: Launcher| {
            let index = ContentIndex::new(&launcher.instance_dir(&inst));
            index.put(kind, &TrackedFile { pinned, ..tracked })
        };
        backend::run_blocking(cx, work, move |this: &mut Self, result, cx| {
            this.shell.update(cx, |shell, cx| {
                shell.state.check(result.map_err(Into::into));
                shell.files_changed(cx);
            });
            // The version may be out of date now that it is not locked any more.
            this.check_updates(cx);
        })
        .detach();
    }

    fn remove(&mut self, items: Vec<ContentItem>, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let may_delete = !items.is_empty() && !self.is_locked(state);
        let Some(inst) = self.instance(state).cloned().filter(|_| may_delete) else {
            return;
        };
        let n = items.len().to_string();
        let (title, name) = match items.as_slice() {
            [one] => {
                let title = state.tf("content.delete_one", &[("name", one.title())]);
                (title, one.title().to_string())
            }
            _ => {
                let title = state.tf("content.delete_title", &[("n", &n)]);
                (title, state.tf("pack.files", &[("n", &n)]).to_string())
            }
        };
        let (body, ok, cancel) =
            (state.t("dialog.recycle_body"), state.t("action.delete"), state.t("action.cancel"));
        let shell = self.shell.clone();
        let start = move |window: &mut Window, cx: &mut gpui_kit::App| {
            let (inst, items) = (inst.clone(), items.clone());
            let delete = move |launcher: Launcher, deletion| {
                let (inst, items) = (inst.clone(), items.clone());
                async move { launcher.remove_content(&inst, items, deletion).await }
            };
            shell.update(cx, |shell, cx| shell.delete(name.clone(), delete, window, cx));
        };
        confirm(title, body, ok, cancel, start, window, cx);
    }

    fn install_updates(
        &mut self,
        updates: Vec<UpdateCandidate>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = self.kind.content_type();
        let items = self.folder.iter().flat_map(|folder| &folder.items[&self.kind]);
        let pictures = items.filter_map(|item| {
            let update = updates.iter().find(|update| is_for(update, item))?;
            Some((update.tracked.project_id.clone(), item.icon.clone()?))
        });
        let (pictures, title) = (pictures.collect(), "install.update_review");
        let plan = move |launcher: Launcher, inst| async move {
            launcher.plan_updates(&inst, content, updates).await
        };
        review::open(&self.shell, &self.id, title, pictures, window, cx, plan);
    }

    fn add_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        let Some(inst) = self.instance(&self.shell.read(cx).state).cloned() else {
            return;
        };
        let work = async move { launcher.add_files(&inst, files).await };
        backend::run(cx, work, |this, result, cx| {
            let kinds = this.shell.update(cx, |shell, cx| {
                let kinds = match result {
                    Ok(kinds) => kinds,
                    Err(err) => {
                        shell.state.notify_error("content.add_failed", &err);
                        Vec::new()
                    }
                };
                shell.files_changed(cx);
                kinds
            });
            // Show where the files went.
            if let Some(kind) = kinds.first().filter(|_| !kinds.contains(&this.kind)) {
                this.set_kind(*kind, cx);
            }
        })
        .detach();
    }

    /// Install mods by the ids other mods call them.
    fn install_missing(&mut self, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let Some(inst) = self.instance(state).cloned() else {
            return;
        };
        let (launcher, shell, id) = (backend::launcher(cx), self.shell.clone(), self.id.clone());
        let work = async move { launcher.plan_missing(&inst, &ids).await };
        backend::run_in(window, cx, work, move |_, plan, window, cx| {
            let plan = plan.unwrap_or_else(|err| {
                shell.update(cx, |shell, _| shell.state.notify_error("notice.job_failed", &err));
                InstallPlan::default()
            });
            if !plan.unresolved.is_empty() {
                let names: Vec<_> = plan.unresolved.iter().map(|m| m.name.as_str()).collect();
                let names = names.join(", ");
                shell.update(cx, |shell, _| {
                    let title = shell.state.tf("content.not_found", &[("mods", &names)]);
                    shell.state.notify(NoticeKind::Error, title, None);
                });
            }
            if !plan.items.is_empty() {
                install_items(&shell, &id, plan.items, window, cx);
            }
        })
        .detach();
    }

    fn set_kind(&mut self, kind: ContentKind, cx: &mut Context<Self>) {
        self.kind = kind;
        self.filter = Filter::All;
        self.selected.clear();
        self.start_over(cx);
        if self.folder.is_some() && !self.updates.contains_key(&kind) {
            self.check_updates(cx);
        }
    }

    /// Show the list from its start, because there are other rows in it now.
    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.keys.set(None);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// Names of the files in some of the visible rows.
    fn names(&self, first: usize, last: usize) -> Vec<String> {
        let rows = self.visible.iter().take(last + 1).skip(first);
        rows.filter_map(|ix| self.items().get(*ix)).map(|item| key(item).to_string()).collect()
    }

    /// Mark a row, or take its mark away. With Shift, mark everything from the last row to it.
    fn mark(&mut self, row: usize, with_shift: bool) {
        let from = if with_shift { self.keys.at() } else { row };
        self.keys.set(Some(row));
        let names = self.names(from.min(row), from.max(row));
        match names.as_slice() {
            [one] if self.selected.contains(one) => {
                self.selected.remove(one);
            }
            _ => self.selected.extend(names),
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.keys.press(event, self.visible.len(), 1, window, cx) {
            Some(ListKey::Moved(row)) => self.scroll.scroll_to_item(row, ScrollStrategy::Nearest),
            Some(ListKey::Pressed(row)) => self.mark(row, false),
            Some(ListKey::Above) => {
                // Other buttons take the place of the search while something is marked.
                if self.selected.is_empty() {
                    self.search.update(cx, |search, cx| search.focus(window, cx));
                }
            }
            None => match event.keystroke.key.as_str() {
                "delete" if !self.selected.is_empty() => {
                    let marked = self.marked().cloned().collect();
                    self.remove(marked, window, cx);
                }
                "escape" if !self.selected.is_empty() => self.selected.clear(),
                "a" if event.keystroke.modifiers.secondary(cx) => {
                    self.selected.extend(self.names(0, self.visible.len()));
                }
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Down in the search field leads to what was found.
    fn leave_search(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        self.keys.focus.focus(window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    // ---- Interface --------------------------------------------------------------------------

    fn kinds(&self, inst: &InstanceRecord) -> Vec<ContentKind> {
        let count = |kind| {
            self.folder
                .as_ref()
                .map_or(0, |folder| folder.items[&kind].len() + folder.missing_tracked[&kind].len())
        };
        ContentKind::ALL
            .into_iter()
            .filter(|kind| {
                *kind == self.kind
                    || count(*kind) > 0
                    || match kind {
                        ContentKind::ResourcePack => true,
                        ContentKind::Mod | ContentKind::Shader => {
                            inst.loader != LoaderKind::Vanilla
                        }
                        // Data packs belong to worlds; this folder needs an extra mod.
                        ContentKind::DataPack => false,
                    }
            })
            .collect()
    }

    fn top_row(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let kinds = self.kinds(inst);
        let labels = kinds.iter().map(|kind| {
            let count = self.folder.as_ref().map_or(0, |folder| folder.items[kind].len());
            match count {
                0 => state.t(kind_label(*kind)),
                n => format!("{} {n}", state.t(kind_label(*kind))).into(),
            }
        });
        let selected = kinds.iter().position(|kind| *kind == self.kind);
        let (shell, id, options) = (self.shell.clone(), self.id.clone(), kinds.clone());
        let switch = segmented("content-kind", labels, selected, p, move |ix, _, cx| {
            let tab = InstanceTab::Content(options[*ix]);
            shell.update(cx, |shell, cx| shell.open_instance(&id, tab, cx));
        });
        let (this, shell, id) = (cx.entity(), self.shell.clone(), self.id.clone());
        let content = self.kind.content_type();
        let may_search = self.kind == ContentKind::Mod
            && !self.is_locked(state)
            && self.items().iter().any(|item| item.enabled);
        let search = may_search.then(|| {
            let (shell, id) = (self.shell.clone(), self.id.clone());
            button("find-culprit")
                .icon(small_icon(IconName::Bug))
                .tooltip(state.t("culprit.find"))
                .on_click(move |_, window, cx| {
                    shell.update(cx, |shell, cx| shell.find_culprit(&id, window, cx));
                })
        });
        let export_list = (self.kind == ContentKind::Mod && !self.items().is_empty()).then(|| {
            let name = inst.name.clone();
            button("export-mod-list")
                .icon(small_icon(IconName::FileText))
                .tooltip(state.t("content.export_list"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let items = this.items().to_vec();
                    export_mods::open(&this.shell, name.clone(), items, window, cx);
                }))
        });
        h_flex()
            .justify_between()
            .gap(u(12.0))
            .child(switch)
            .child(
                h_flex()
                    .gap(u(8.0))
                    .children(export_list)
                    .children(search)
                    .child(
                        button("add-files")
                            .icon(small_icon(IconName::FolderPlus))
                            .tooltip(state.t("content.add_files"))
                            .on_click(move |_, window, cx| {
                                let this = this.clone();
                                pick_files(true, window, cx, move |files, _, cx| {
                                    this.update(cx, |this, cx| this.add_files(files, cx));
                                });
                            }),
                    )
                    .child(
                        button("add-content")
                            .primary()
                            .icon(small_icon(IconName::Plus))
                            .label(state.t(add_label(self.kind)))
                            .on_click(move |_, _, cx| {
                                shell.update(cx, |shell, cx| {
                                    shell.open_discover(content, Some(id.clone()), cx);
                                });
                            }),
                    ),
            )
            .into_any_element()
    }

    fn filter_row(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let blocked = self.is_locked(state);
        let updates = self.found_updates();
        let status = match self.updates.get(&self.kind) {
            Some(UpdateCheck::Running(_)) => {
                hint(state.t("content.checking"), p).flex_none().into_any_element()
            }
            Some(UpdateCheck::Done(_)) if !updates.is_empty() => {
                let label = match updates.len() {
                    1 => state.t("content.update_one"),
                    n => state.tf("content.update_all", &[("n", &n.to_string())]),
                };
                button("update-all")
                    .icon(small_icon(IconName::CircleArrowUp))
                    .label(label)
                    .needs_internet(state)
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let updates = this.found_updates().to_vec();
                        this.install_updates(updates, window, cx);
                    }))
                    .into_any_element()
            }
            Some(UpdateCheck::Done(found)) => {
                let text = match found.errors.is_empty() {
                    true => state.t("content.up_to_date"),
                    false => state.t("content.check_failed"),
                };
                h_flex()
                    .flex_none()
                    .gap(u(4.0))
                    .child(hint(text, p))
                    .child(
                        icon_button(
                            "check-updates",
                            state.t("content.check_updates"),
                            IconName::RefreshCw,
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx))),
                    )
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        let this = cx.entity();
        let filter = choice(
            "content-filter",
            FILTERS.map(|(_, label)| state.t(label)).to_vec(),
            FILTERS.iter().position(|(filter, _)| *filter == self.filter),
            "",
            move |ix, _, cx| {
                this.update(cx, |this, cx| {
                    this.filter = FILTERS[ix].0;
                    this.start_over(cx);
                });
            },
        );
        let for_sort = cx.entity();
        let sort_choice = choice(
            "content-sort",
            CONTENT_SORTS.map(|(_, label)| state.t(label)).to_vec(),
            CONTENT_SORTS.iter().position(|(s, _)| *s == state.config.content_sort),
            "",
            move |ix, _, cx| {
                for_sort.update(cx, |this, cx| {
                    this.shell.update(cx, |shell, _| {
                        shell.state.config.content_sort = CONTENT_SORTS[ix].0;
                        shell.state.save_config();
                    });
                    this.start_over(cx);
                });
            },
        );
        let sort_reverse = reverse_button(state.config.content_sort_reversed, state).on_click(
            cx.listener(|this, _, _, cx| {
                this.shell.update(cx, |shell, _| {
                    shell.state.config.content_sort_reversed =
                        !shell.state.config.content_sort_reversed;
                    shell.state.save_config();
                });
                this.start_over(cx);
            }),
        );
        let for_channel = cx.entity();
        let channel_choice = choice(
            "content-channel",
            UPDATE_CHANNELS.map(|(_, label)| state.t(label)).to_vec(),
            UPDATE_CHANNELS.iter().position(|(c, _)| *c == state.config.mod_update_channel),
            "",
            move |ix, _, cx| {
                for_channel.update(cx, |this, cx| {
                    this.shell.update(cx, |shell, _| {
                        shell.state.config.mod_update_channel = UPDATE_CHANNELS[ix].0;
                        shell.state.save_config();
                    });
                    this.updates.clear();
                    this.check_updates(cx);
                    cx.notify();
                });
            },
        );
        h_flex()
            .h(u(36.0))
            .gap(u(8.0))
            .child(
                div()
                    .flex_1()
                    .max_w(u(280.0))
                    .capture_action(cx.listener(Self::leave_search))
                    .child(
                        Input::new(&self.search)
                            .prefix(small_icon(IconName::Search).text_color(p.text_muted))
                            .cleanable(true),
                    ),
            )
            .child(filter)
            .child(sort_choice)
            .child(sort_reverse)
            .child(channel_choice)
            .child(div().flex_1())
            .child(status)
            .into_any_element()
    }

    /// Replaces the search while rows are marked.
    fn selection_row(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let locked = self.is_locked(state);
        let marked: Vec<_> = self.marked().collect();
        let has_update = marked.iter().any(|item| self.update_of(item).is_some());
        let has_previous = marked.iter().any(|item| self.previous_of(item).is_some());
        let button = |id: &'static str, key: &str, icon: IconName| {
            button(id).ghost().icon(small_icon(icon)).label(state.t(key))
        };
        let switch = |on: bool| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                let marked = this.marked().cloned().collect();
                this.switch(marked, on, cx);
            })
        };
        h_flex()
            .h(u(36.0))
            .gap(u(6.0))
            .child(
                icon_button("clear-selection", state.t("content.clear"), IconName::X, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.selected.clear();
                        cx.notify();
                    }),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .child(state.tf("content.selected", &[("n", &marked.len().to_string())])),
            )
            .when(has_update, |row| {
                row.child(
                    button("update-marked", "content.update", IconName::CircleArrowUp)
                        .disabled(locked)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let updates = this.marked().filter_map(|item| this.update_of(item));
                            let updates = updates.cloned().collect();
                            this.install_updates(updates, window, cx);
                        })),
                )
            })
            .when(has_previous, |row| {
                row.child(
                    button("go-back-marked", "content.go_back_marked", IconName::Undo2)
                        .disabled(locked)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let updated =
                                this.marked().filter(|item| this.previous_of(item).is_some());
                            let updated = updated.cloned().collect();
                            this.shell.update(cx, |shell, cx| shell.go_back(&this.id, updated, cx));
                        })),
                )
            })
            .when(marked.iter().any(|item| !item.enabled), |row| {
                row.child(
                    button("enable-marked", "content.enable", IconName::Check)
                        .disabled(locked)
                        .on_click(switch(true)),
                )
            })
            .when(marked.iter().any(|item| item.enabled), |row| {
                row.child(
                    button("disable-marked", "content.disable", IconName::Ban)
                        .disabled(locked)
                        .on_click(switch(false)),
                )
            })
            .child(
                button("delete-marked", "action.delete", IconName::Trash)
                    .disabled(locked)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let marked = this.marked().cloned().collect();
                        this.remove(marked, window, cx);
                    })),
            )
            .into_any_element()
    }

    fn problems(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let p = state.palette;
        let Some(folder) = &self.folder else {
            return Vec::new();
        };
        let fix = |ids: Vec<String>| {
            button("install-missing")
                .label(state.t("content.install_missing"))
                .needs_internet(state)
                .disabled(state.is_active(&self.id) || state.is_changing(&self.id))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.install_missing(ids.clone(), window, cx);
                }))
                .into_any_element()
        };
        if self.kind == ContentKind::Shader {
            let mods = &folder.items[&ContentKind::Mod];
            let ready = mods.iter().any(|item| {
                let id = item.meta.as_ref().map(|meta| meta.id.as_str());
                matches!(id, Some("iris" | "oculus" | "optifine" | "optifabric"))
                    || item.file_name.to_lowercase().contains("optifine")
            });
            return shader_mod(inst.loader)
                .filter(|_| !ready && !folder.items[&ContentKind::Shader].is_empty())
                .map(|id| {
                    let text = state.t("content.shader_mod");
                    let action = Some(fix(vec![id.to_string()]));
                    notice_box(IconName::Info, p.accent_aqua, text, action, p).into_any_element()
                })
                .into_iter()
                .collect();
        }
        if self.kind != ContentKind::Mod {
            return Vec::new();
        }

        let mut missing: Vec<(String, String)> = Vec::new();
        let mut incompatible: Vec<(String, String)> = Vec::new();
        let mut rows = Vec::new();
        for problem in &folder.problems {
            let text = match problem {
                ContentProblem::MissingDependency { id, needed_by, .. } => {
                    if missing.iter().all(|(known, _)| known != id) {
                        missing.push((id.clone(), needed_by.clone()));
                    }
                    continue;
                }
                ContentProblem::WrongLoader { name, file }
                | ContentProblem::WrongMinecraft { name, file, .. } => {
                    if incompatible.iter().all(|(_, known)| known != file) {
                        incompatible.push((name.clone(), file.clone()));
                    }
                    continue;
                }
                ContentProblem::WrongVersion { id, needed_by, installed, versions } => state.tf(
                    "content.wrong_version",
                    &[
                        ("needed_by", needed_by),
                        ("mod", id),
                        ("versions", &versions.join(", ")),
                        ("installed", installed),
                    ],
                ),
                ContentProblem::Conflict { first, second } => {
                    state.tf("content.conflict", &[("first", first), ("second", second)])
                }
                ContentProblem::Duplicate { name, files } => {
                    let files = files.join(", ");
                    state.tf("content.duplicate", &[("name", name), ("files", &files)])
                }
            };
            rows.push(
                notice_box(IconName::TriangleAlert, p.status_warn, text, None, p)
                    .into_any_element(),
            );
        }
        if !incompatible.is_empty() {
            let target = match inst.loader {
                LoaderKind::Vanilla => format!("Minecraft {}", inst.mc_version),
                loader => format!("{} {}", loader.display_name(), inst.mc_version),
            };
            let title = match incompatible.as_slice() {
                [(name, _)] => {
                    state.tf("content.incompatible_one", &[("name", name), ("target", &target)])
                }
                list => state.tf(
                    "content.incompatible_many",
                    &[("n", &list.len().to_string()), ("target", &target)],
                ),
            };
            let names: Vec<_> = incompatible.iter().map(|(name, _)| name.as_str()).collect();
            let text = v_flex().child(title).child(hint(names.join(", "), p).line_clamp(2));
            let files: HashSet<String> = incompatible.into_iter().map(|(_, file)| file).collect();
            let disable = button("disable-incompatible")
                .label(state.t("content.disable_incompatible"))
                .disabled(self.is_locked(state))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let to_disable: Vec<_> = this
                        .items()
                        .iter()
                        .filter(|item| item.enabled && files.contains(&item.file_name))
                        .cloned()
                        .collect();
                    if !to_disable.is_empty() {
                        this.switch(to_disable, false, cx);
                    }
                }))
                .into_any_element();
            rows.insert(
                0,
                notice_box(IconName::TriangleAlert, p.status_warn, text, Some(disable), p)
                    .into_any_element(),
            );
        }
        if !missing.is_empty() {
            let mods: Vec<_> =
                missing.iter().map(|(id, needed_by)| format!("{id} ({needed_by})")).collect();
            let text = v_flex()
                .child(state.t("content.missing"))
                .child(hint(mods.join(", "), p).line_clamp(2));
            let ids = missing.into_iter().map(|(id, _)| id).collect();
            rows.insert(
                0,
                notice_box(IconName::TriangleAlert, p.status_danger, text, Some(fix(ids)), p)
                    .into_any_element(),
            );
        }
        let more = rows.len().saturating_sub(MAX_PROBLEMS);
        rows.truncate(MAX_PROBLEMS);
        if more > 0 {
            let text = state.tf("content.more_problems", &[("n", &more.to_string())]);
            rows.push(hint(text, p).px(u(16.0)).into_any_element());
        }
        rows
    }

    /// Files known from `.index` that are missing on disk (for example after cross-device sync).
    fn missing_tracked_bar(&self, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        let p = state.palette;
        let files = self.folder.as_ref()?.missing_tracked.get(&self.kind)?;
        if files.is_empty() {
            return None;
        }
        let blocked = self.is_locked(state);
        let names: Vec<&str> = files
            .iter()
            .map(|f| if f.name.is_empty() { f.file_name.as_str() } else { f.name.as_str() })
            .collect();
        let text = v_flex()
            .child(state.tn("content.missing_local", files.len()))
            .child(hint(names.join(", "), p).line_clamp(2));
        let actions = h_flex()
            .flex_none()
            .gap(u(8.0))
            .child(
                button("forget-missing-tracked")
                    .ghost()
                    .label(state.t("content.missing_local_forget"))
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, _, cx| this.forget_missing_tracked(cx))),
            )
            .child(
                button("restore-missing-tracked")
                    .primary()
                    .icon(small_icon(IconName::Download))
                    .label(state.t("action.download"))
                    .needs_internet(state)
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.restore_missing_tracked(window, cx);
                    })),
            )
            .into_any_element();
        Some(
            notice_box(IconName::Download, p.accent_aqua, text, Some(actions), p)
                .into_any_element(),
        )
    }

    fn restore_missing_tracked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) =
            self.folder.as_ref().and_then(|f| f.missing_tracked.get(&self.kind)).cloned()
        else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let kind = self.kind;
        let plan = move |launcher: Launcher, inst| async move {
            launcher.plan_restore_tracked(&inst, kind, files).await
        };
        review::open(
            &self.shell,
            &self.id,
            "install.restore_review",
            review::Pictures::new(),
            window,
            cx,
            plan,
        );
    }

    fn forget_missing_tracked(&mut self, cx: &mut Context<Self>) {
        let Some(inst) = self.instance(&self.shell.read(cx).state).cloned() else {
            return;
        };
        let Some(files) =
            self.folder.as_ref().and_then(|f| f.missing_tracked.get(&self.kind)).cloned()
        else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let kind = self.kind;
        let result = backend::launcher(cx).forget_missing_tracked(&inst, kind, &files);
        self.shell.update(cx, |shell, cx| {
            shell.state.check(result);
            shell.files_changed(cx);
        });
    }

    /// Files whose authors want them to be downloaded on their page.
    fn browser_queue(&self, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        let p = state.palette;
        let files = &self.folder.as_ref()?.manual;
        let first = files.first()?;
        let folder = backend::launcher(cx).download_folder().unwrap_or_default();
        let title = state.tn("install.browser_needed", files.len());
        let text = state.tf("content.browser_hint", &[("folder", &folder.display().to_string())]);
        let next = first.page_url.clone();
        Some(
            v_flex()
                .flex_none()
                .gap(u(10.0))
                .p(u(16.0))
                .rounded(p.radius_md)
                .bg(p.accent_aqua.alpha(0.1))
                .child(
                    h_flex()
                        .gap(u(12.0))
                        .child(v_flex().flex_1().min_w_0().child(title).child(hint(text, p)))
                        .child(
                            button("skip-browser")
                                .ghost()
                                .label(state.t("content.browser_skip"))
                                .on_click(cx.listener(|this, _, _, cx| this.skip_manual(cx))),
                        )
                        .child(
                            button("open-next")
                                .primary()
                                .icon(small_icon(IconName::ExternalLink))
                                .label(state.t("content.browser_open"))
                                .on_click(move |_, _, cx| cx.open_url(&next)),
                        ),
                )
                .child(
                    v_flex().id("browser-files").max_h(u(130.0)).overflow_y_scrollbar().children(
                        files.iter().enumerate().map(|(ix, file)| {
                            let url = file.page_url.clone();
                            list_item(("browser-file", ix), file.title.clone(), p)
                                .py(u(4.0))
                                .child(small_icon(IconName::FileDown).text_color(p.text_muted))
                                .child(div().flex_none().child(file.title.clone()))
                                .child(hint(file.file_name.clone(), p).truncate())
                                .on_click(move |_, _, cx| cx.open_url(&url))
                        }),
                    ),
                )
                .into_any_element(),
        )
    }

    fn skip_manual(&mut self, cx: &mut Context<Self>) {
        let Some(inst) = self.instance(&self.shell.read(cx).state).cloned() else {
            return;
        };
        let result = backend::launcher(cx).skip_manual(&inst);
        self.shell.update(cx, |shell, cx| {
            shell.state.check(result);
            shell.files_changed(cx);
        });
    }

    fn row(&self, row: usize, highlighted: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let item = self.items().get(*self.visible.get(row)?)?;
        let marked = self.selected.contains(key(item));
        // Tab only stops at the controls of the current row, or it would never get past the list.
        let in_reach = row == self.keys.at();
        let locked = self.is_locked(state);
        let title = SharedString::from(item.title().to_string());

        let mut facts: Vec<String> = item.version().map(str::to_string).into_iter().collect();
        facts.extend(made_for(item));
        match (&item.meta, &item.pack) {
            (Some(meta), _) if !meta.authors.is_empty() => facts.push(meta.authors.join(", ")),
            (_, Some(pack)) if !pack.description.is_empty() => {
                facts.push(pack.description.replace('\n', " "));
            }
            _ => {}
        }
        if facts.is_empty() {
            facts.push(item.file_name.clone());
        }

        let update = self.update_of(item).filter(|_| !locked).cloned().map(|update| {
            let label = state.tf("pack.update_to", &[("version", &update.version.name)]);
            icon_button(("update", row), label, IconName::CircleArrowUp, p)
                .tab_stop(in_reach)
                .text_color(p.accent_aqua)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.install_updates(vec![update.clone()], window, cx);
                }))
        });
        let pinned = item.tracked.as_ref().is_some_and(|tracked| tracked.pinned);
        let kept = match self.held_back_by(item) {
            Some(other) => Some(state.tf("content.held_back", &[("mod", other)])),
            None => pinned.then(|| state.t("content.locked")),
        };
        let switch = {
            let item = item.clone();
            switch(("enabled", row))
                .accessibility_label(title.clone())
                .checked(item.enabled)
                .disabled(locked)
                .tab_stop(in_reach)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.switch(vec![item.clone()], *on, cx);
                }))
        };
        let name = match has_page(item, state) {
            true => {
                let item = item.clone();
                title_link(("title", row), title.clone(), p)
                    .tab_stop(in_reach)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.keys.set(Some(row));
                        open_project_of(&this.shell, &this.id, &item, cx);
                    }))
                    .into_any_element()
            }
            false => div().truncate().child(title.clone()).into_any_element(),
        };
        let (this, for_menu) = (cx.entity(), item.clone());
        let menu = Menu::new(move |menu, _, cx| item_menu(menu, &this, &for_menu, cx));
        let more = more_button(("content-menu", row), state);
        let entry = pickable_entry(("content", row), title, marked, highlighted, p);
        let element = bar(entry, marked, p)
            .h(u(ROW_HEIGHT))
            .child(pick_box(marked, p))
            .child(
                local_icon(item.icon.as_deref(), kind_icon(item.kind.content_type()), 36.0, p)
                    .when(!item.enabled, |el| el.opacity(0.45)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(!item.enabled, |el| el.opacity(0.55))
                    .child(h_flex().child(name))
                    .child(hint(facts.join(" · "), p).truncate()),
            )
            .children(self.instance(state).and_then(|inst| misfit(row, item, inst, state)))
            .children(kept.map(|reason| sign(("kept", row), IconName::Lock, reason, p.text_muted)))
            .children(update)
            .child(
                // Clicks on the controls should not mark the row.
                h_flex()
                    .id(("controls", row))
                    .flex_none()
                    .gap(u(6.0))
                    .cursor_default()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(switch)
                    .child(menu.behind(more.tab_stop(in_reach), Anchor::TopRight)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.mark(row, event.modifiers().shift);
                cx.notify();
            }));
        Some(list_slot(menu.on(element)))
    }

    fn list(&mut self, state_empty: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        if self.folder.is_none() {
            let p = self.shell.read(cx).state.palette;
            return skeleton::rows(8, ROW_HEIGHT, 36.0, p);
        }
        if self.visible.is_empty() {
            return state_empty;
        }
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        div()
            .id("files")
            .role(Role::ListBox)
            .aria_label(state.t(kind_label(self.kind)))
            .track_focus(&self.keys.focus)
            .tab_index(0)
            .relative()
            .size_full()
            .rounded(p.radius_md)
            .bg(p.bg_surface)
            .overflow_hidden()
            .child(
                uniform_list(
                    "content",
                    self.visible.len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        let at = this.keys.highlighted(window);
                        let row = |row| this.row(row, at == Some(row), cx);
                        range.filter_map(row).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .py(u(4.0)),
            )
            .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical)
            .into_any_element()
    }

    fn nothing(&self, state: &LauncherState, inst: &InstanceRecord) -> AnyElement {
        let p = state.palette;
        let icon = kind_icon(self.kind.content_type());
        if !self.items().is_empty() {
            return empty_state(IconName::SearchX, state.t("content.no_match"), None, None, p)
                .into_any_element();
        }
        if self.kind == ContentKind::Mod && inst.loader == LoaderKind::Vanilla {
            let (shell, id) = (self.shell.clone(), self.id.clone());
            let action = button("choose-loader")
                .primary()
                .label(state.t("content.choose_loader"))
                .on_click(move |_, _, cx| {
                    shell.update(cx, |shell, cx| {
                        shell.open_instance(&id, InstanceTab::Settings, cx);
                    });
                });
            return empty_state(
                icon,
                state.t("content.vanilla_title"),
                Some(state.t("content.vanilla_body")),
                Some(action.into_any_element()),
                p,
            )
            .into_any_element();
        }
        let title = match self.kind {
            ContentKind::Mod => "content.empty_mods",
            ContentKind::ResourcePack => "content.empty_resource_packs",
            ContentKind::Shader => "content.empty_shaders",
            ContentKind::DataPack => "content.empty_data_packs",
        };
        empty_state(icon, state.t(title), Some(state.t("content.empty_body")), None, p)
            .into_any_element()
    }
}

/// Minecraft versions a pack is made for, such as "Minecraft 1.21 – 1.21.4".
pub fn made_for(pack: &ContentItem) -> Option<String> {
    let (oldest, newest) = pack.mc_versions()?;
    Some(format!("Minecraft {}", version_range((&oldest, &newest))))
}

/// Shows that a mod or pack does not fit the instance's Minecraft version or mod loader.
pub fn misfit(
    row: usize,
    item: &ContentItem,
    inst: &InstanceRecord,
    state: &LauncherState,
) -> Option<AnyElement> {
    let color = state.palette.status_warn;
    if item.fits_loader(inst.loader) == Some(false) {
        let text = state.tf(
            "content.wrong_loader",
            &[("name", item.title()), ("loader", inst.loader.display_name())],
        );
        return Some(sign(("misfit", row), IconName::TriangleAlert, text, color));
    }
    let accepted = state.accepted_mc_versions(inst);
    if item.fits_any(&accepted) == Some(false) {
        let text = match item.mc_requirement() {
            Some(required) => state.tf(
                "content.other_version_needs",
                &[("version", &inst.mc_version), ("required", &required)],
            ),
            None => state.tf("content.other_version", &[("version", &inst.mc_version)]),
        };
        return Some(sign(("misfit", row), IconName::TriangleAlert, text, color));
    }
    None
}

/// Icon that says more under the mouse.
fn sign(id: impl Into<ElementId>, icon: IconName, text: SharedString, color: Hsla) -> AnyElement {
    div()
        .id(id)
        .flex_none()
        .text_color(color)
        .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
        .child(small_icon(icon))
        .into_any_element()
}

/// Whether the store a file came from can be asked about it.
pub fn has_page(item: &ContentItem, state: &LauncherState) -> bool {
    item.tracked.as_ref().is_some_and(|tracked| {
        state.stores.iter().any(|store| store.id == tracked.store_id && store.enabled)
    })
}

/// Show the page of the project a file came from.
pub fn open_project_of(
    shell: &Entity<XcVoxelShell>,
    id: &str,
    item: &ContentItem,
    cx: &mut gpui_kit::App,
) {
    let Some(tracked) = &item.tracked else {
        return;
    };
    let browse = Browse { content: item.kind.content_type(), instance: Some(id.to_string()) };
    let project = (tracked.store_id.clone(), tracked.project_id.clone());
    let title = item.title().to_string().into();
    shell.update(cx, |shell, cx| {
        shell.state.project_names.entry(project.clone()).or_insert(title);
        shell.open_page(Page::Project(browse, project), cx);
    });
}

fn item_menu(
    menu: PopupMenu,
    tab: &Entity<ContentTab>,
    item: &ContentItem,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let this = tab.read(cx);
    let state = &this.shell.read(cx).state;
    let locked = this.is_locked(state);
    let entry = |key: &str, icon: IconName| MenuItem::new(state.t(key)).icon(small_icon(icon));
    let homepage = item.meta.as_ref().and_then(|meta| meta.homepage.clone());
    let path = item.path.clone();
    let (shell, id) = (this.shell.clone(), this.id.clone());
    menu.when(has_page(item, state), |menu| {
        let item = item.clone();
        menu.item(
            entry("content.show_project", kind_icon(item.kind.content_type()))
                .on_click(move |_, _, cx| open_project_of(&shell, &id, &item, cx)),
        )
    })
    .when_some(homepage, |menu, url| {
        menu.item(
            entry("content.homepage", IconName::ExternalLink)
                .on_click(move |_, _, cx| cx.open_url(&url)),
        )
    })
    .item(
        entry("content.show_file", IconName::FolderOpen)
            .on_click(move |_, _, cx| cx.reveal_path(&path)),
    )
    .when_some(item.tracked.as_ref().map(|tracked| tracked.pinned), |menu, pinned| {
        let (tab, item) = (tab.clone(), item.clone());
        let entry = match pinned {
            true => entry("content.unlock", IconName::LockOpen),
            false => entry("content.lock", IconName::Lock),
        };
        menu.item(entry.on_click(move |_, _, cx| {
            tab.update(cx, |this, cx| this.set_pinned(&item, !pinned, cx));
        }))
    })
    .when_some(this.previous_of(item), |menu, old| {
        let label = state.tf("content.go_back", &[("version", &old.version_name)]);
        let entry = MenuItem::new(label).icon(small_icon(IconName::Undo2)).disabled(locked);
        let (shell, id, item) = (this.shell.clone(), this.id.clone(), item.clone());
        menu.item(entry.on_click(move |_, _, cx| {
            shell.update(cx, |shell, cx| shell.go_back(&id, vec![item.clone()], cx));
        }))
    })
    .separator()
    .item(
        entry("action.delete", IconName::Trash).danger(state.palette).disabled(locked).on_click({
            let (tab, item) = (tab.clone(), item.clone());
            move |_, window, cx| {
                tab.update(cx, |this, cx| this.remove(vec![item.clone()], window, cx));
            }
        }),
    )
}

impl Render for ContentTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(kind) =
            self.shell.update(cx, |shell, _| shell.state.pending_content_kind.take())
            && self.kind != kind
        {
            self.set_kind(kind, cx);
        }
        self.refresh(window, cx);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let target = {
            let state = &self.shell.read(cx).state;
            self.instance(state).map(|inst| (state.accepted_mc_versions(inst), inst.loader))
        };
        let (sort, reversed) = {
            let cfg = &self.shell.read(cx).state.config;
            (cfg.content_sort, cfg.content_sort_reversed)
        };
        let items = self.items();
        let mut visible: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                let shown = match self.filter {
                    Filter::All => true,
                    Filter::Enabled => item.enabled,
                    Filter::Disabled => !item.enabled,
                    Filter::Outdated => self.update_of(item).is_some(),
                    Filter::Updated => self.previous_of(item).is_some(),
                    Filter::Incompatible => target
                        .as_ref()
                        .is_some_and(|(mc, loader)| item.is_incompatible_with(mc, *loader)),
                };
                shown && matches(item, &query)
            })
            .map(|(ix, _)| ix)
            .collect();
        visible.sort_by(|&a, &b| {
            let (ia, ib) = (&items[a], &items[b]);
            let ord = match sort {
                ContentSort::Name => ia
                    .title()
                    .to_lowercase()
                    .cmp(&ib.title().to_lowercase())
                    .then_with(|| ia.file_name.cmp(&ib.file_name)),
                ContentSort::Enabled => ib
                    .enabled
                    .cmp(&ia.enabled)
                    .then_with(|| ia.title().to_lowercase().cmp(&ib.title().to_lowercase())),
                ContentSort::Size => ib
                    .size
                    .cmp(&ia.size)
                    .then_with(|| ia.title().to_lowercase().cmp(&ib.title().to_lowercase())),
                ContentSort::Modified => ib
                    .modified
                    .cmp(&ia.modified)
                    .then_with(|| ia.title().to_lowercase().cmp(&ib.title().to_lowercase())),
                ContentSort::Source => {
                    let sa = ia.tracked.as_ref().map_or("", |t| t.store_id.as_str());
                    let sb = ib.tracked.as_ref().map_or("", |t| t.store_id.as_str());
                    sa.cmp(sb)
                        .then_with(|| ia.title().to_lowercase().cmp(&ib.title().to_lowercase()))
                }
            };
            if reversed { ord.reverse() } else { ord }
        });
        self.visible = visible;

        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let _ = p;
        let Some(inst) = self.instance(state) else {
            return div().into_any_element();
        };
        let top = self.top_row(state, inst, cx);
        let has_items = !self.items().is_empty();
        let tools = has_items.then(|| match self.selected.is_empty() {
            true => self.filter_row(state, cx),
            false => self.selection_row(state, cx),
        });
        let problems = self.problems(state, inst, cx);
        let missing_tracked = self.missing_tracked_bar(state, cx);
        let browser = self.browser_queue(state, cx);
        let nothing = self.nothing(state, inst);
        let list = self.list(nothing, cx);
        let body = v_flex()
            .size_full()
            .gap(u(12.0))
            .children(tools)
            .children(missing_tracked)
            .children(browser)
            .children(problems)
            .child(div().flex_1().min_h_0().child(list));
        v_flex()
            .id("content-tab")
            .size_full()
            .px(u(28.0))
            .pt(u(8.0))
            .pb(u(20.0))
            .gap(u(12.0))
            .on_key_down(cx.listener(Self::on_key))
            .child(top)
            .child(div().flex_1().min_h_0().child(motion::enter_later(
                body,
                ("content-kind-body", self.kind as usize),
                (0.0, 8.0),
                cx,
            )))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(file_name: &str) -> ContentItem {
        ContentItem {
            kind: ContentKind::Mod,
            file_name: file_name.into(),
            path: PathBuf::from("mods").join(file_name),
            enabled: !file_name.ends_with(DISABLED_SUFFIX),
            size: 0,
            modified: 0,
            meta: None,
            pack: None,
            icon: None,
            tracked: None,
        }
    }

    #[test]
    fn a_switched_file_is_found_by_the_next_click() {
        let mut sodium = item("sodium.jar");
        for (on, name) in [(false, "sodium.jar.disabled"), (true, "sodium.jar")] {
            show_switched(&mut sodium, on);
            assert_eq!(sodium, item(name));
        }
    }

    #[test]
    fn a_switched_off_file_keeps_its_key() {
        assert_eq!(key(&item("sodium.jar")), key(&item("sodium.jar.disabled")));
        assert!(matches(&item("Sodium-0.6.jar"), "sodium"));
        assert!(!matches(&item("Sodium-0.6.jar"), "lithium"));
    }
}
