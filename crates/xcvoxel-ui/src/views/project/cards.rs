//! Cards next to a project. The user decides which of them to see and in which order.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Context, FontWeight, Hsla, SharedString, Task, div};
use xcvoxel_app::{Repository, SecurityCheck, SecurityResult};
use xcvoxel_core::{ContentType, StoreKind};
use xcvoxel_store::{Creator, DependencyKind, ProjectDetails, ProjectSummary};

use super::{ProjectPage, link_look};
use crate::assets::instance_icon;
use crate::backend;
use crate::components::{
    badge, button, card, exact_time, hint, icon_button, list_item, remote_icon, side_look,
    small_icon, tag, u,
};
use crate::format;
use crate::state::{Browse, LauncherState, NoticeKind, Page};
use crate::views::discover::releases;

const BAR_WIDTH: f32 = 284.0;
/// Room for the scrollbar next to the cards.
const SCROLLBAR: f32 = 10.0;
const MAX_VERSIONS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InfoCard {
    Compatibility,
    Links,
    Tags,
    Creators,
    Details,
    Needs,
    Modpacks,
    Elsewhere,
    Repository,
    Security,
    Tools,
}

/// Every card with its name in the settings and its title, in the usual order.
const CARDS: [(InfoCard, &str, &str); 11] = [
    (InfoCard::Compatibility, "compatibility", "card.compatibility"),
    (InfoCard::Links, "links", "card.links"),
    (InfoCard::Tags, "tags", "card.tags"),
    (InfoCard::Creators, "creators", "card.creators"),
    (InfoCard::Details, "details", "card.details"),
    (InfoCard::Needs, "needs", "card.needs"),
    (InfoCard::Modpacks, "modpacks", "card.modpacks"),
    (InfoCard::Elsewhere, "elsewhere", "card.elsewhere"),
    (InfoCard::Repository, "repository", "card.repository"),
    (InfoCard::Security, "security", "card.security"),
    (InfoCard::Tools, "tools", "card.tools"),
];

/// What the cards show besides the project itself.
#[derive(Default)]
pub(super) struct Extras {
    needs: Vec<(ProjectSummary, DependencyKind)>,
    modpacks: Vec<ProjectSummary>,
    elsewhere: Vec<ProjectSummary>,
    repository: Option<Repository>,
    security: Option<SecurityCheck>,
    asked: Vec<InfoCard>,
    tasks: Vec<Task<()>>,
}

/// All cards in the user's order.
fn ordered(state: &LauncherState) -> Vec<(InfoCard, &'static str, &'static str)> {
    let order = &state.config.project_cards.order;
    let mut cards = CARDS.to_vec();
    // Cards that are new in this version keep their usual place at the end.
    cards.sort_by_key(|(_, name, _)| {
        order.iter().position(|one| one == name).unwrap_or(order.len())
    });
    cards
}

fn is_hidden(state: &LauncherState, name: &str) -> bool {
    state.config.project_cards.hidden.iter().any(|hidden| hidden == name)
}

impl ProjectPage {
    /// Ask for what the visible cards show.
    pub(super) fn load_cards(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let visible = ordered(state).into_iter().filter(|(_, name, _)| !is_hidden(state, name));
        let new: Vec<_> =
            visible.map(|(card, ..)| card).filter(|c| !self.extras.asked.contains(c)).collect();
        if new.is_empty() || !matches!(self.details, Some(Ok(_))) {
            return;
        }
        for card in new {
            self.extras.asked.push(card);
            let task = self.load_card(card, cx);
            self.extras.tasks.extend(task);
        }
    }

    fn load_card(&self, card: InfoCard, cx: &mut Context<Self>) -> Option<Task<()>> {
        let Some(Ok(details)) = &self.details else {
            return None;
        };
        let (launcher, details) = (backend::launcher(cx), details.clone());
        let inst = self.instance(&self.shell.read(cx).state).cloned();
        Some(match card {
            InfoCard::Needs => {
                let work = async move { launcher.project_needs(inst.as_ref(), &details).await };
                backend::run(cx, work, |this, needs, _| {
                    this.extras.needs = needs.unwrap_or_default();
                })
            }
            InfoCard::Modpacks => {
                let work = async move { launcher.modpacks_with(&details.summary).await };
                backend::run(cx, work, |this, packs, _| {
                    this.extras.modpacks = packs.unwrap_or_default();
                })
            }
            InfoCard::Elsewhere => {
                let work = async move { launcher.registry().elsewhere(&details.summary).await };
                backend::run(cx, work, |this, found, _| this.extras.elsewhere = found)
            }
            InfoCard::Repository => {
                let work = async move {
                    for (_, url) in &details.links {
                        if let Some(found) = launcher.repository(url).await {
                            return Some(found);
                        }
                    }
                    None
                };
                backend::run(cx, work, |this, found, _| this.extras.repository = found)
            }
            InfoCard::Security => {
                let work = async move { launcher.security_check(&details.summary).await };
                backend::run(cx, work, |this, found, _| this.extras.security = found)
            }
            _ => return None,
        })
    }

    fn change_cards(
        &self,
        change: impl FnOnce(&mut xcvoxel_core::CardsConfig),
        cx: &mut Context<Self>,
    ) {
        self.shell.update(cx, |shell, _| {
            change(&mut shell.state.config.project_cards);
            shell.state.save_config();
        });
        cx.notify();
    }

    /// Put a card in the place of another one.
    fn move_card(&self, name: &str, target: &str, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let mut names: Vec<_> = ordered(state).into_iter().map(|(_, name, _)| name).collect();
        let place = |name: &str| names.iter().position(|one| *one == name);
        let (Some(from), Some(to)) = (place(name), place(target)) else {
            return;
        };
        let moved = names.remove(from);
        names.insert(to, moved);
        let order = names.into_iter().map(str::to_string).collect();
        self.change_cards(|cards| cards.order = order, cx);
    }

    // ---- Interface --------------------------------------------------------------------------

    pub(super) fn side_bar(
        &self,
        state: &LauncherState,
        details: &ProjectDetails,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let cards: Vec<_> = ordered(state)
            .into_iter()
            .filter_map(|(card, name, title)| {
                if self.editing {
                    return Some(self.movable(card, name, title, state, details, cx));
                }
                let body = self.card_body(card, state, details, cx);
                let body = body.filter(|_| !is_hidden(state, name))?;
                Some(surface(state.t(title), body, state).into_any_element())
            })
            .collect();
        let edit = |editing: bool| {
            cx.listener(move |this: &mut Self, _: &gpui_kit::ClickEvent, _, cx| {
                this.editing = editing;
                cx.notify();
            })
        };
        let footer = match self.editing {
            false => h_flex().justify_center().child(
                button("edit-cards")
                    .ghost()
                    .small()
                    .icon(small_icon(IconName::Pencil))
                    .label(state.t("card.edit"))
                    .on_click(edit(true)),
            ),
            true => h_flex()
                .justify_between()
                .child(
                    button("reset-cards")
                        .ghost()
                        .small()
                        .icon(small_icon(IconName::RotateCcw))
                        .label(state.t("card.reset"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.change_cards(|cards| *cards = Default::default(), cx);
                        })),
                )
                .child(
                    button("cards-done")
                        .primary()
                        .small()
                        .icon(small_icon(IconName::Check))
                        .label(state.t("card.done"))
                        .on_click(edit(false)),
                ),
        };
        v_flex()
            .id("cards")
            .flex_none()
            .w(u(BAR_WIDTH))
            .h_full()
            .text_color(p.text_secondary)
            .overflow_y_scrollbar()
            .child(v_flex().gap(u(10.0)).pr(u(SCROLLBAR)).pb(u(10.0)).children(cards).child(footer))
            .into_any_element()
    }

    /// A card while the bar is edited: it can be moved and hidden, but not used.
    fn movable(
        &self,
        card: InfoCard,
        name: &'static str,
        title: &'static str,
        state: &LauncherState,
        details: &ProjectDetails,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let hidden = is_hidden(state, name);
        let draw = move |this: &Self, cx: &mut Context<Self>| match &this.details {
            Some(Ok(details)) => {
                this.face(card, title, hidden, &this.shell.read(cx).state, details, cx)
            }
            _ => div().into_any_element(),
        };
        // Lies on top, so nothing in the card reacts.
        let handle = self
            .order
            .handle(name, p, cx, draw)
            .absolute()
            .inset_0()
            .occlude()
            .cursor_grab()
            .child(
                Icon::new(IconName::GripVertical)
                    .absolute()
                    .top(u(14.0))
                    .right(u(44.0))
                    .size(u(16.0))
                    .text_color(p.text_muted),
            );
        let (label, icon) = match hidden {
            true => ("card.show", IconName::EyeOff),
            false => ("card.hide", IconName::Eye),
        };
        let eye = icon_button(SharedString::from(format!("eye-{name}")), state.t(label), icon, p)
            .absolute()
            .top(u(6.0))
            .right(u(8.0))
            .size(u(30.0))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change_cards(
                    |cards| match hidden {
                        true => cards.hidden.retain(|one| one != name),
                        false => cards.hidden.push(name.to_string()),
                    },
                    cx,
                );
            }));
        let face = self.face(card, title, hidden, state, details, cx);
        let entry = div().relative().child(face).child(handle).child(eye).into_any_element();
        self.order.slot(name, entry, p, cx, move |this, moved, cx| this.move_card(moved, name, cx))
    }

    /// Look of a card while the bar is edited.
    fn face(
        &self,
        card: InfoCard,
        title: &'static str,
        hidden: bool,
        state: &LauncherState,
        details: &ProjectDetails,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let nothing = || hint(state.t("card.empty"), p).into_any_element();
        let body = self.card_body(card, state, details, cx).unwrap_or_else(nothing);
        let color = if hidden { p.border_strong } else { p.accent_aqua };
        surface(state.t(title), body, state)
            .border_1()
            .border_dashed()
            .border_color(color.alpha(0.7))
            .when(hidden, |el| el.opacity(0.45))
            .into_any_element()
    }

    /// What is on a card, or `None` if there is nothing to say.
    fn card_body(
        &self,
        card: InfoCard,
        state: &LauncherState,
        details: &ProjectDetails,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let p = state.palette;
        let extras = &self.extras;
        let project = &details.summary;
        let lines = |lines: Vec<AnyElement>| {
            (!lines.is_empty()).then(|| v_flex().children(lines).into_any_element())
        };
        match card {
            InfoCard::Compatibility => compatibility(state, details),
            InfoCard::Links => {
                let links = details.links.iter().enumerate().map(|(ix, (kind, url))| {
                    let (label, icon) = link_look(*kind);
                    link(("link", ix), icon, state.t(label), url, state)
                });
                lines(links.collect())
            }
            InfoCard::Tags => {
                let tags = project.categories.iter().map(|name| tag(None, name.clone(), p));
                let tags = h_flex().flex_wrap().gap(u(6.0)).children(tags);
                (!project.categories.is_empty()).then(|| tags.into_any_element())
            }
            InfoCard::Creators => {
                let creators = details.creators.iter().enumerate();
                lines(creators.map(|(ix, one)| creator(ix, one, state)).collect())
            }
            InfoCard::Details => Some(facts(state, details)),
            InfoCard::Needs => {
                let needs = extras.needs.iter().enumerate().map(|(ix, (project, kind))| {
                    let (label, color) = match kind {
                        DependencyKind::Required => ("card.required", p.accent_aqua),
                        DependencyKind::Incompatible => ("card.incompatible", p.status_danger),
                        _ => ("card.optional", p.text_secondary),
                    };
                    let mark = badge(state.t(label), color).into_any_element();
                    self.other_project(("needs", ix), project, Some(mark), state, cx)
                });
                lines(needs.collect())
            }
            InfoCard::Modpacks => {
                let packs = extras.modpacks.iter().enumerate();
                let row = |(ix, pack)| self.other_project(("pack", ix), pack, None, state, cx);
                lines(packs.map(row).collect())
            }
            InfoCard::Elsewhere => {
                let found = extras.elsewhere.iter().enumerate().map(|(ix, project)| {
                    let downloads = project.downloads.map(|n| {
                        let icon = Icon::new(IconName::Download).size(u(13.0));
                        let count = h_flex().gap(u(5.0)).text_size(u(13.0)).child(icon);
                        count.child(format::count(n)).into_any_element()
                    });
                    let named = ProjectSummary {
                        title: state.store_name(&project.store_id).to_string(),
                        ..project.clone()
                    };
                    self.other_project(("elsewhere", ix), &named, downloads, state, cx)
                });
                // Without a key of the user, CurseForge is only there as a link.
                let mut known = extras.elsewhere.iter().chain([project]);
                let is_known = known.any(|project| {
                    let store = state.stores.iter().find(|store| store.id == project.store_id);
                    store.is_some_and(|store| store.kind == StoreKind::BuiltinCurseForge)
                });
                let id = extras.security.as_ref().and_then(|check| check.curseforge_id);
                let curseforge = id.filter(|_| !is_known).map(|id| {
                    let address = format!("https://www.curseforge.com/projects/{id}");
                    link(("curseforge", 0), IconName::Globe, "CurseForge".into(), &address, state)
                });
                lines(found.chain(curseforge).collect())
            }
            InfoCard::Repository => {
                let found = extras.repository.as_ref()?;
                let row = |ix: usize, icon, key: &str, n: u64, path: &str| {
                    let label = state.tn(key, n as usize);
                    link(("repository", ix), icon, label, &format!("{}{path}", found.url), state)
                };
                let pulls = found.pull_requests;
                lines(vec![
                    row(0, IconName::Star, "card.stars", found.stars, ""),
                    row(1, IconName::CircleDot, "card.issues", found.issues, "/issues"),
                    row(2, IconName::GitPullRequest, "card.pull_requests", pulls, "/pulls"),
                    row(3, IconName::GitFork, "card.forks", found.forks, "/forks"),
                ])
            }
            InfoCard::Security => Some(security(state, extras.security.as_ref()?)),
            InfoCard::Tools => lines(self.tools(state, project, cx)),
        }
    }

    /// Line that opens another project.
    fn other_project(
        &self,
        id: (&'static str, usize),
        project: &ProjectSummary,
        end: Option<AnyElement>,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let key = (project.store_id.clone(), project.id.clone());
        let content = project.content_type;
        let instance = self.browse.instance.clone().filter(|_| content != ContentType::Modpack);
        let browse = Browse { content, instance };
        line(id, project.title.clone().into(), state)
            .child(remote_icon(project.icon_url.as_deref(), &project.title, 24.0, p))
            .child(div().flex_1().min_w_0().truncate().child(project.title.clone()))
            .children(end)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.shell.update(cx, |shell, cx| {
                    shell.open_page(Page::Project(browse.clone(), key.clone()), cx);
                });
            }))
            .into_any_element()
    }

    fn tools(
        &self,
        state: &LauncherState,
        project: &ProjectSummary,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let copy = |id: usize, icon, key: &str, text: String| {
            let label = state.t(key);
            line(("tool", id), label.clone(), state)
                .child(small_icon(icon))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    this.shell.update(cx, |shell, cx| {
                        let title = shell.state.t("card.copied");
                        shell.state.notify(NoticeKind::Success, title, None);
                        cx.notify();
                    });
                }))
                .into_any_element()
        };
        let store = state.stores.iter().find(|store| store.id == project.store_id);
        let packwiz = match store.map(|store| store.kind) {
            Some(StoreKind::BuiltinModrinth) => Some("modrinth"),
            Some(StoreKind::BuiltinCurseForge) => Some("curseforge"),
            _ => None,
        };
        let packwiz = packwiz.filter(|_| project.content_type != ContentType::Modpack);
        let address = project.page_url.clone();
        let address = address.map(|url| copy(0, IconName::Link, "card.copy_link", url));
        let packwiz = packwiz.map(|store| {
            let command = format!("packwiz {store} add {}", project.slug);
            copy(1, IconName::SquareTerminal, "card.copy_packwiz", command)
        });
        address.into_iter().chain(packwiz).collect()
    }
}

fn surface(title: SharedString, body: AnyElement, state: &LauncherState) -> gpui_kit::Div {
    let p = state.palette;
    card(p)
        .flex_none()
        .p(u(14.0))
        .gap(u(8.0))
        .child(
            div()
                .text_size(u(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .child(title),
        )
        .child(body)
}

/// Clickable line of a card. It reaches a bit to the left, so its content lines up with the title.
fn line(
    id: (&'static str, usize),
    label: SharedString,
    state: &LauncherState,
) -> crate::components::Pressable {
    list_item(id, label, state.palette).min_h(u(32.0)).px(u(6.0)).mx(u(-6.0)).gap(u(9.0))
}

fn link(
    id: (&'static str, usize),
    icon: IconName,
    label: SharedString,
    url: &str,
    state: &LauncherState,
) -> AnyElement {
    let (address, url) = (SharedString::from(url.to_string()), url.to_string());
    line(id, label.clone(), state)
        .child(small_icon(icon))
        .child(label)
        .tooltip(move |window, cx| Tooltip::new(address.clone()).build(window, cx))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element()
}

fn compatibility(state: &LauncherState, details: &ProjectDetails) -> Option<AnyElement> {
    let p = state.palette;
    let mut versions = format::version_groups(&releases(state), &details.mc_versions);
    if versions.is_empty() {
        versions = details.mc_versions.iter().rev().cloned().collect();
    }
    let rest = versions.split_off(versions.len().min(MAX_VERSIONS));
    let more = (!rest.is_empty()).then(|| {
        let names = SharedString::from(rest.join(", "));
        tag(None, format!("+{}", rest.len()), p)
            .id("more-versions")
            .tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx))
            .into_any_element()
    });
    let versions = versions.into_iter().map(|version| tag(None, version, p).into_any_element());
    let loaders = details.loaders.iter().map(|loader| {
        let logo = instance_icon(loader.default_icon_key(), u(13.0));
        tag(Some(logo), loader.display_name(), p).into_any_element()
    });
    let side = details.summary.side.map(|side| {
        let (icon, label) = side_look(side);
        let icon = Icon::new(icon).size(u(13.0)).into_any_element();
        tag(Some(icon), state.t(label), p).into_any_element()
    });
    let groups: Vec<_> = [
        ("project.minecraft", versions.chain(more).collect::<Vec<_>>()),
        ("create.loader", loaders.collect()),
        ("filter.environment", side.into_iter().collect()),
    ]
    .into_iter()
    .filter(|(_, tags)| !tags.is_empty())
    .map(|(title, tags)| {
        let tags = h_flex().flex_wrap().gap(u(6.0)).children(tags);
        v_flex().gap(u(6.0)).child(hint(state.t(title), p)).child(tags)
    })
    .collect();
    (!groups.is_empty()).then(|| v_flex().gap(u(10.0)).children(groups).into_any_element())
}

fn creator(ix: usize, creator: &Creator, state: &LauncherState) -> AnyElement {
    let p = state.palette;
    let page = creator.page_url.clone();
    line(("creator", ix), creator.name.clone().into(), state)
        .py(u(4.0))
        .child(remote_icon(creator.picture_url.as_deref(), &creator.name, 32.0, p))
        .child(
            v_flex()
                .min_w_0()
                .child(div().truncate().text_color(p.text_primary).child(creator.name.clone()))
                .when(!creator.role.is_empty(), |el| {
                    el.child(hint(creator.role.clone(), p).truncate())
                }),
        )
        .when_some(page, |el, page| el.on_click(move |_, _, cx| cx.open_url(&page)))
        .into_any_element()
}

/// Line that only says something.
fn fact(icon: IconName, color: Hsla, text: impl Into<SharedString>) -> gpui_kit::Div {
    let icon = small_icon(icon).flex_none().mt(u(3.0)).text_color(color);
    let text = div().flex_1().min_w_0().child(text.into());
    h_flex().items_start().py(u(4.0)).gap(u(9.0)).child(icon).child(text)
}

/// Line about something that happened, such as "Updated 3 h ago".
fn time_fact(
    icon: IconName,
    key: &'static str,
    at: Option<i64>,
    state: &LauncherState,
) -> Option<AnyElement> {
    let at = at?;
    let text = state.tf(key, &[("time", &state.relative_time(at))]);
    let line = fact(icon, state.palette.text_secondary, text).id(key);
    Some(exact_time(line, at, state).into_any_element())
}

fn facts(state: &LauncherState, details: &ProjectDetails) -> AnyElement {
    let project = &details.summary;
    let color = state.palette.text_secondary;
    let count = |icon, key: &str, n: Option<u64>| {
        let n = format::exact(n.filter(|n| *n > 0)?);
        Some(fact(icon, color, state.tf(key, &[("n", &n)])).into_any_element())
    };
    let license = details.license.as_ref().map(|name| {
        fact(IconName::Scale, color, state.tf("card.license", &[("name", name)])).into_any_element()
    });
    let lines = [
        license,
        time_fact(IconName::Calendar, "card.published", details.published, state),
        time_fact(IconName::RotateCcwClock, "card.updated", project.updated, state),
        count(IconName::Download, "discover.downloads", project.downloads),
        count(IconName::Heart, "discover.follows", project.follows),
    ];
    v_flex().children(lines.into_iter().flatten()).into_any_element()
}

fn security(state: &LauncherState, check: &SecurityCheck) -> AnyElement {
    let p = state.palette;
    let (icon, color, key) = match check.result {
        SecurityResult::Passed => (IconName::ShieldCheck, p.accent_aqua, "card.passed"),
        SecurityResult::Warning => (IconName::ShieldAlert, p.status_warn, "card.warning"),
        SecurityResult::Malware => (IconName::ShieldX, p.status_danger, "card.malware"),
        SecurityResult::NotChecked => (IconName::ShieldAlert, p.text_muted, "card.not_checked"),
    };
    let args = [("n", check.checked.to_string()), ("total", check.files.to_string())];
    let files = (check.files > 0).then(|| {
        let args = args.each_ref().map(|(name, value)| (*name, value.as_str()));
        fact(IconName::FileSearch, p.text_secondary, state.tf("card.checked_files", &args))
    });
    let date = time_fact(IconName::Clock, "card.checked_at", check.checked_at, state);
    let page = state.t("card.modgrade");
    v_flex()
        .child(fact(icon, color, state.t(key)).text_color(color))
        .children(files)
        .children(date)
        .child(link(("modgrade", 0), IconName::ExternalLink, page, &check.page_url, state))
        .into_any_element()
}
