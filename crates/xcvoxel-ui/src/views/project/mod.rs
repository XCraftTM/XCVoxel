//! Page of a project in a store: description, versions and pictures.

mod cards;

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::{ScrollableElement as _, ScrollbarAxis};
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, Task, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use xcvoxel_app::{AppError, AppResult};
use xcvoxel_store::{
    FormattedText, GalleryImage, LinkKind, ProjectDetails, ReleaseChannel, StoreProvider, Version,
};

use self::cards::Extras;
use super::content::type_label;
use super::discover::{install_button, pick_button, releases};
use crate::backend;
use crate::components::{
    Disableable as _, ListScroll as _, button, card, choice, cover, empty_state, hint, list_item,
    list_slot, nav_tabs, pressable, remote_icon, small_icon, switch, time_ago, u,
};
use crate::dialogs::install::{self, Wanted};
use crate::dialogs::lightbox::{self, Picture};
use crate::dialogs::modpack::channel_badge;
use crate::format;
use crate::reorder::Reorder;
use crate::rich_text::{RichText, rich_text};
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::{Browse, LauncherState, Page, SettingsSection};
use crate::theme_bridge::XcPalette;
use crate::web_image::web_image;

const VERSION_HEIGHT: f32 = 58.0;
/// Narrower windows only show the project itself.
const MIN_WIDTH: f32 = 900.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    About,
    Versions,
    Gallery,
}

pub struct ProjectPage {
    shell: Entity<XcVoxelShell>,
    browse: Browse,
    store: String,
    id: String,
    tab: Tab,
    details: Option<AppResult<ProjectDetails>>,
    /// The text, and the store it is from.
    description: Option<(RichText, Arc<dyn StoreProvider>)>,
    versions: Option<AppResult<Vec<Version>>>,
    /// Also list versions that do not fit the instance.
    show_all: bool,
    /// Optional release-type filter on the Versions tab (`None` = all).
    release_filter: Option<ReleaseChannel>,
    /// Installed version in the instance the user looks for.
    installed: Option<String>,
    seen_files: Option<u64>,
    scroll: UniformListScrollHandle,
    _details_task: Task<()>,
    versions_task: Option<Task<()>>,
    installed_task: Option<Task<()>>,
    extras: Extras,
    /// Whether the cards are arranged at the moment.
    editing: bool,
    order: Reorder,
}

impl ProjectPage {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        browse: Browse,
        (store, id): (String, String),
        cx: &mut Context<Self>,
    ) -> Self {
        let task = Self::load(&store, &id, cx);
        Self {
            shell,
            browse,
            store,
            id,
            tab: Tab::About,
            details: None,
            description: None,
            versions: None,
            show_all: false,
            release_filter: None,
            installed: None,
            seen_files: None,
            scroll: UniformListScrollHandle::new(),
            _details_task: task,
            versions_task: None,
            installed_task: None,
            extras: Extras::default(),
            editing: false,
            order: Reorder::new("cards"),
        }
    }

    fn load(store: &str, id: &str, cx: &mut Context<Self>) -> Task<()> {
        let (launcher, store, id) = (backend::launcher(cx), store.to_string(), id.to_string());
        let question = move || {
            let (launcher, store, id) = (launcher.clone(), store.clone(), id.clone());
            async move {
                let store = launcher.registry().get(&store)?.clone();
                let details = store.project(&id).await?;
                let description = RichText::read(&details.body);
                Ok((details, (description, store)))
            }
        };
        backend::ask(cx, Duration::ZERO, question, |this, loaded: AppResult<_>, is_new, cx| {
            if !is_new && loaded.is_err() {
                return;
            }
            let (details, description) = match loaded {
                Ok((details, description)) => (Ok(details), Some(description)),
                Err(err) => (Err(err), None),
            };
            if let Ok(details) = &details {
                let name = details.summary.title.clone().into();
                let key = (this.store.clone(), this.id.clone());
                this.shell.update(cx, |shell, cx| {
                    shell.state.project_names.insert(key, name);
                    cx.notify();
                });
            }
            this.details = Some(details);
            this.description = description;
        })
    }

    fn load_versions(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(details)) = &self.details else {
            return;
        };
        let (launcher, project) = (backend::launcher(cx), details.summary.clone());
        let work = async move {
            let registry = launcher.registry();
            let store = registry.get(&project.store_id)?;
            let content = project.content_type;
            Ok(store.versions(&project.id, content, &Default::default()).await?)
        };
        self.versions_task = Some(backend::run(cx, work, |this, versions, _| {
            this.versions = Some(versions);
        }));
    }

    /// Look up which version the instance has.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        if self.seen_files == Some(state.files_revision) {
            return;
        }
        self.seen_files = Some(state.files_revision);
        let Some(inst) = self.instance(state).cloned() else {
            return;
        };
        let (store, id) = (self.store.clone(), self.id.clone());
        self.installed_task = Some(backend::run_blocking(
            cx,
            move |launcher| {
                let mut files = launcher.tracked_files(&inst).into_iter();
                files.find(|file| file.store_id == store && file.project_id == id)
            },
            |this, file, _| this.installed = file.map(|file| file.version_id),
        ));
    }

    fn instance<'a>(&self, state: &'a LauncherState) -> Option<&'a xcvoxel_core::InstanceRecord> {
        self.browse.instance.as_ref().and_then(|id| state.instance(id))
    }

    /// Versions in the list, as indices.
    fn shown_versions(&self, state: &LauncherState) -> Vec<usize> {
        let (Some(Ok(details)), Some(Ok(versions))) = (&self.details, &self.versions) else {
            return Vec::new();
        };
        let target =
            self.instance(state).filter(|_| !self.show_all).map(|inst| state.target_of(inst));
        let content = details.summary.content_type;
        let channel_filter = self.release_filter;
        let fits = |version: &Version| {
            target.as_ref().is_none_or(|t| t.accepts(version, content))
                && channel_filter.is_none_or(|ch| version.channel == ch)
        };
        versions.iter().enumerate().filter(|(_, v)| fits(v)).map(|(ix, _)| ix).collect()
    }

    // ---- Interface --------------------------------------------------------------------------

    fn header(&self, state: &LauncherState, details: &ProjectDetails) -> AnyElement {
        let p = state.palette;
        let project = &details.summary;
        let mut origin = Vec::new();
        if !project.author.is_empty() {
            origin.push(project.author.clone());
        }
        origin.push(state.t(type_label(project.content_type)).to_string());
        origin.push(state.store_name(&self.store).to_string());
        let wanted = Wanted::project(project.clone());
        let instance = self.instance(state).map(|inst| inst.id.as_str());
        h_flex()
            .flex_none()
            .items_start()
            .gap(u(20.0))
            .child(remote_icon(project.icon_url.as_deref(), &project.title, 84.0, p))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(u(2.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(u(24.0))
                            .line_height(u(32.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(project.title.clone()),
                    )
                    .child(hint(origin.join(" · "), p))
                    .child(
                        div()
                            .pt(u(4.0))
                            .line_clamp(2)
                            .text_color(p.text_secondary)
                            .child(project.summary.clone()),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(u(8.0))
                    .children(project.page_url.clone().map(|url| {
                        button("open-page")
                            .ghost()
                            .icon(small_icon(IconName::ExternalLink))
                            .tooltip(state.t("project.open_page"))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    }))
                    .children(match self.installed {
                        Some(_) => None,
                        None => pick_button(&self.shell, state, project, instance),
                    })
                    .child(
                        install_button(
                            "install-project",
                            &self.shell,
                            state,
                            wanted,
                            instance,
                            self.installed.is_some(),
                        )
                        .primary(),
                    ),
            )
            .into_any_element()
    }

    fn tabs(
        &self,
        state: &LauncherState,
        details: &ProjectDetails,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let mut tabs = vec![
            (Tab::About, IconName::BookOpen, state.t("project.about")),
            (Tab::Versions, IconName::Layers, state.t("project.versions")),
        ];
        if !details.gallery.is_empty() {
            tabs.push((Tab::Gallery, IconName::Image, state.t("project.gallery")));
        }
        let selected = tabs.iter().position(|(tab, ..)| *tab == self.tab);
        let kinds: Vec<_> = tabs.iter().map(|(tab, ..)| *tab).collect();
        let labels = tabs.into_iter().map(|(_, icon, label)| (icon, label));
        let this = cx.entity();
        let tabs = nav_tabs("project-tabs", labels, selected, p, move |ix, _, cx| {
            this.update(cx, |this, cx| {
                this.tab = kinds[*ix];
                if this.tab == Tab::Versions && !matches!(this.versions, Some(Ok(_))) {
                    this.versions = None;
                    this.load_versions(cx);
                }
                cx.notify();
            });
        });
        let version_controls = (self.tab == Tab::Versions).then(|| {
            const CHANNELS: [(Option<ReleaseChannel>, &str); 4] = [
                (None, "channel.all"),
                (Some(ReleaseChannel::Release), "channel.release"),
                (Some(ReleaseChannel::Beta), "channel.beta"),
                (Some(ReleaseChannel::Alpha), "channel.alpha"),
            ];
            let this = cx.entity();
            let channel_picker = choice(
                "version-channel",
                CHANNELS.map(|(_, key)| state.t(key)).to_vec(),
                CHANNELS.iter().position(|(ch, _)| *ch == self.release_filter),
                "",
                move |ix, _, cx| {
                    this.update(cx, |this, cx| {
                        this.release_filter = CHANNELS[ix].0;
                        cx.notify();
                    });
                },
            );
            let all_versions = self.instance(state).map(|_| {
                switch("all-versions")
                    .label(state.t("project.all_versions"))
                    .checked(self.show_all)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.show_all = *on;
                        cx.notify();
                    }))
            });
            h_flex().gap(u(12.0)).pb(u(6.0)).child(channel_picker).children(all_versions)
        });
        tabs.when_some(version_controls, |bar, controls| bar.child(div().flex_1()).child(controls))
            .into_any_element()
    }

    fn about(&self, state: &LauncherState) -> AnyElement {
        let p = state.palette;
        let text = self
            .description
            .as_ref()
            .map(|(text, store)| rich_text("description", text, p).of_store(Some(store.clone())));
        v_flex()
            .id("about")
            .size_full()
            .overflow_y_scrollbar()
            .child(div().pr(u(12.0)).pb(u(24.0)).children(text))
            .into_any_element()
    }

    fn version_list(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        match &self.versions {
            None => return skeleton::rows(8, VERSION_HEIGHT, 0.0, p),
            Some(Err(err)) => return failed(state, err, None),
            Some(Ok(_)) => {}
        }
        let shown = self.shown_versions(state);
        if shown.is_empty() {
            let title = state.t("project.no_version");
            return empty_state(IconName::SearchX, title, None, None, p).into_any_element();
        }
        div()
            .relative()
            .size_full()
            .rounded(p.radius_md)
            .bg(p.bg_surface)
            .overflow_hidden()
            .child(
                uniform_list(
                    "versions",
                    shown.len(),
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let releases = releases(&this.shell.read(cx).state);
                        let ixs = range.filter_map(|row| shown.get(row).copied());
                        ixs.filter_map(|ix| this.version_row(ix, &releases, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full()
                .py(u(4.0)),
            )
            .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical)
            .into_any_element()
    }

    fn version_row(
        &self,
        ix: usize,
        releases: &[String],
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let (Some(Ok(details)), Some(Ok(versions))) = (&self.details, &self.versions) else {
            return None;
        };
        let version = versions.get(ix)?;
        let project = &details.summary;
        let mut facts = Vec::new();
        let ranges = format::version_ranges(releases, &version.mc_versions);
        facts.push(if ranges.is_empty() {
            version.mc_versions.join(", ")
        } else {
            ranges.join(", ")
        });
        facts.push(version.loaders.iter().map(|l| l.display_name()).collect::<Vec<_>>().join(", "));
        facts.retain(|fact| !fact.is_empty());

        let wanted = Wanted::version(project.clone(), version.clone());
        let current = self.installed.as_ref() == Some(&version.id);
        let inst = self.instance(state);
        let is_busy =
            inst.is_some_and(|inst| state.is_active(&inst.id) || state.is_changing(&inst.id));
        // Installing another version replaces the one that is there.
        let installed_label =
            if self.installed.is_some() { "action.change" } else { "action.install" };
        let install = if current || state.is_installing(&project.store_id, &project.id) {
            let id = inst.map(|inst| inst.id.as_str());
            install_button(("install-version", ix), &self.shell, state, wanted, id, current)
        } else {
            let (shell, id) = (self.shell.clone(), inst.map(|inst| inst.id.clone()));
            button(("install-version", ix))
                .label(state.t(installed_label))
                .disabled(is_busy)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    install::start(&shell, wanted.clone(), id.as_deref(), window, cx);
                })
        };
        let (shell, for_log) = (self.shell.clone(), version.clone());
        Some(list_slot(
            list_item(("version", ix), version.name.clone(), p)
                .h(u(VERSION_HEIGHT))
                .gap(u(14.0))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap(u(8.0))
                                .child(div().min_w_0().truncate().child(version.name.clone()))
                                .children(channel_badge(state, version.channel)),
                        )
                        .child(hint(facts.join(" · "), p).truncate()),
                )
                .children(version.published.map(|at| time_ago(("published", ix), at, state)))
                .child(install.small())
                .on_click(move |_, window, cx| open_changelog(&shell, &for_log, window, cx)),
        ))
    }

    fn gallery(&self, gallery: &[GalleryImage], state: &LauncherState) -> AnyElement {
        let p = state.palette;
        let pictures: Vec<_> = gallery
            .iter()
            .map(|image| (image.url.clone(), image.title.clone().unwrap_or_default()))
            .collect();
        let tiles = gallery.iter().enumerate().map(|(ix, image)| {
            let title = image.title.clone().unwrap_or_default();
            let (shell, pictures) = (self.shell.clone(), pictures.clone());
            v_flex()
                .flex_none()
                .w(u(272.0))
                .gap(u(6.0))
                .child(
                    pressable(("image", ix), title.clone(), p)
                        .relative()
                        .h(u(153.0))
                        .rounded(p.radius_md)
                        .overflow_hidden()
                        .bg(p.bg_surface)
                        .hover(move |s| s.border_color(p.border_strong))
                        .child(cover(web_image(image.thumbnail_url.clone(), 640), p.radius_md))
                        .on_click(move |_, window, cx| {
                            let picture = |(url, title): &(String, String)| Picture {
                                source: web_image(url.clone(), 1920),
                                title: title.clone().into(),
                            };
                            let pictures = pictures.iter().map(picture).collect();
                            lightbox::open(&shell, pictures, ix, None, window, cx);
                        }),
                )
                .when(!title.is_empty(), |el| el.child(hint(title, p).truncate()))
        });
        v_flex()
            .id("gallery")
            .size_full()
            .overflow_y_scrollbar()
            .child(div().flex().flex_wrap().gap(u(16.0)).pb(u(24.0)).children(tiles))
            .into_any_element()
    }
}

fn link_look(kind: LinkKind) -> (&'static str, IconName) {
    match kind {
        LinkKind::Page => ("project.link_page", IconName::Globe),
        LinkKind::Source => ("project.link_source", IconName::Code),
        LinkKind::Issues => ("project.link_issues", IconName::Bug),
        LinkKind::Wiki => ("project.link_wiki", IconName::BookOpen),
        LinkKind::Discord => ("project.link_discord", IconName::MessageCircle),
        LinkKind::Donate => ("project.link_donate", IconName::Heart),
    }
}

/// The page of a project whose store is switched off or waits for its key.
fn store_missing(state: &LauncherState, store: &str, shell: &Entity<XcVoxelShell>) -> AnyElement {
    let title = state.tf("project.store_off", &[("store", &state.store_name(store))]);
    let shell = shell.clone();
    let set_up = button("set-up-store").primary().label(state.t("settings.stores")).on_click(
        move |_, _, cx| {
            shell.update(cx, |shell, cx| {
                shell.open_page(Page::Settings(SettingsSection::Stores), cx)
            });
        },
    );
    let body = Some(state.t("project.store_off_body"));
    let action = Some(set_up.into_any_element());
    empty_state(IconName::Store, title, body, action, state.palette).into_any_element()
}

fn failed(state: &LauncherState, err: &AppError, action: Option<AnyElement>) -> AnyElement {
    let (title, body) = (state.t("project.failed"), SharedString::from(state.explain(err)));
    empty_state(IconName::CircleAlert, title, Some(body), action, state.palette).into_any_element()
}

struct Changelog {
    shell: Entity<XcVoxelShell>,
    store: Option<Arc<dyn StoreProvider>>,
    text: Option<AppResult<Option<RichText>>>,
    _task: Task<()>,
}

/// Show what is new in a version.
pub fn open_changelog(
    shell: &Entity<XcVoxelShell>,
    version: &Version,
    window: &mut Window,
    cx: &mut App,
) {
    let title = SharedString::from(version.name.clone());
    let (launcher, shell) = (backend::launcher(cx), shell.clone());
    let version = version.clone();
    let store = launcher.registry().get(&version.store_id).ok().cloned();
    let view = cx.new(|cx| {
        let work = async move {
            let text = match version.changelog {
                Some(text) => Some(FormattedText::Markdown(text)),
                None => {
                    let registry = launcher.registry();
                    let store = registry.get(&version.store_id)?;
                    store.changelog(&version.project_id, &version.id).await?
                }
            };
            Ok(text.map(|text| RichText::read(&text)).filter(|text| !text.is_empty()))
        };
        let task = backend::run(cx, work, |this: &mut Changelog, text, _| this.text = Some(text));
        Changelog { shell, store, text: None, _task: task }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(620.0)).child(view.clone())
    });
}

impl Render for Changelog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let body = match &self.text {
            None => skeleton::text(state.palette),
            Some(Err(err)) => hint(state.explain(err), state.palette).into_any_element(),
            Some(Ok(None)) => {
                hint(state.t("project.no_changelog"), state.palette).into_any_element()
            }
            Some(Ok(Some(text))) => rich_text("text", text, state.palette)
                .of_store(self.store.clone())
                .into_any_element(),
        };
        v_flex().id("changelog").pt(u(6.0)).max_h(u(480.0)).overflow_y_scrollbar().child(body)
    }
}

/// Shape of the page while nothing is known about the project.
fn outline(has_room: bool, p: XcPalette) -> AnyElement {
    let title = v_flex()
        .flex_1()
        .gap(u(12.0))
        .pt(u(8.0))
        .child(skeleton::line(0.3, 20.0, p))
        .child(skeleton::line(0.22, 11.0, p))
        .child(skeleton::line(0.7, 11.0, p));
    let header = h_flex()
        .items_start()
        .gap(u(20.0))
        .child(skeleton::block(84.0, 84.0, p))
        .child(title)
        .child(skeleton::block(120.0, 34.0, p));
    let side_bar = v_flex()
        .gap(u(12.0))
        .children([150.0, 210.0].map(|height| card(p).w(u(272.0)).h(u(height))));
    let below = h_flex()
        .items_start()
        .gap(u(20.0))
        .child(div().flex_1().child(skeleton::text(p)))
        .when(has_room, |row| row.child(side_bar));
    let page = v_flex().gap(u(24.0)).child(header).child(skeleton::block(240.0, 32.0, p));
    div().px(u(28.0)).pt(u(24.0)).child(skeleton::outline(page.child(below))).into_any_element()
}

impl Render for ProjectPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(cx);
        let has_room = window.viewport_size().width > window.rem_size() * (MIN_WIDTH / 16.0);
        if has_room {
            self.load_cards(cx);
        }
        let state = &self.shell.read(cx).state;
        let details = match &self.details {
            None => return outline(has_room, state.palette),
            Some(Err(_)) if backend::launcher(cx).registry().get(&self.store).is_err() => {
                return store_missing(state, &self.store, &self.shell);
            }
            Some(Err(err)) => {
                let retry = button("retry")
                    .label(state.t("action.retry"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.details = None;
                        this._details_task = Self::load(&this.store, &this.id, cx);
                        cx.notify();
                    }))
                    .into_any_element();
                return failed(state, err, Some(retry));
            }
            Some(Ok(details)) => details,
        };
        let body = match self.tab {
            Tab::About => self.about(state),
            Tab::Versions => self.version_list(state, cx),
            Tab::Gallery => self.gallery(&details.gallery, state),
        };
        v_flex()
            .size_full()
            .px(u(28.0))
            .pt(u(24.0))
            .pb(u(20.0))
            .gap(u(16.0))
            .child(self.header(state, details))
            .child(self.tabs(state, details, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .gap(u(20.0))
                    .child(div().flex_1().min_w_0().h_full().child(body))
                    .when(has_room, |row| row.child(self.side_bar(state, details, cx))),
            )
            .into_any_element()
    }
}
