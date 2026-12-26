//! Worlds and servers of an instance.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, ClipboardItem, Context, Div, Entity, ExternalPaths, FontWeight,
    HighlightStyle, Image, ImageFormat, SharedString, StyledText, Task, Window, div, rgb,
};
use xcvoxel_app::AppError;
use xcvoxel_core::{InstanceRecord, McVersion};
use xcvoxel_instance::worlds::{self, GameMode};
use xcvoxel_instance::{
    InstanceResult, ServerEntry, ServerList, ServerStatus, WorldInfo, ping_server,
};
use xcvoxel_launch::QuickPlay;

use crate::backend;
use crate::components::{
    Menu, MenuItem, button, card, card_row, cover, empty_state, exact_time, hint, icon_button,
    local_icon, more_button, play_icon_button, segmented, small_icon, u,
};
use crate::dialogs::prompt::{self, Prompt};
use crate::dialogs::{self, confirm, pick_files, pick_target};
use crate::reorder::Reorder;
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::{LauncherState, NoticeKind};
use crate::theme_bridge::XcPalette;
use crate::views::instance_actions::{open_folder, shortcut_menu};

/// Whether the game can be told which world or server to open.
pub fn supports_quick_play(inst: &InstanceRecord) -> bool {
    inst.mc_version.parse::<McVersion>().is_ok_and(|version| version.supports_quick_play())
}

/// Name of an entry that stays the same when it is moved. Lists can contain a server twice.
fn server_id(servers: &ServerList, ix: usize) -> SharedString {
    let server = &servers.entries[ix];
    let same = |other: &&ServerEntry| other.name == server.name && other.address == server.address;
    let before = servers.entries[..ix].iter().filter(same).count();
    format!("{}-{}-{before}", server.name, server.address).into()
}

/// Where an entry is by now. The game changes the list, too.
fn place_of(servers: &ServerList, id: &str) -> Option<usize> {
    (0..servers.entries.len()).find(|ix| server_id(servers, *ix) == id)
}

/// Answer of a server, or `None` if it did not answer.
type Ping = Option<Arc<Answer>>;

struct Answer {
    status: ServerStatus,
    icon: Option<Arc<Image>>,
}

pub struct WorldsTab {
    shell: Entity<XcVoxelShell>,
    id: String,
    seen: Option<u64>,
    show_servers: bool,
    worlds: Option<Vec<WorldInfo>>,
    servers: Option<ServerList>,
    /// Addresses that were asked, with the answers that arrived so far.
    pings: Vec<(String, Option<Ping>)>,
    scan: Option<Task<()>>,
    ping_tasks: Vec<Task<()>>,
    order: Reorder,
}

impl WorldsTab {
    pub fn new(shell: Entity<XcVoxelShell>, id: String, _: &mut Context<Self>) -> Self {
        Self {
            shell,
            id,
            seen: None,
            show_servers: false,
            worlds: None,
            servers: None,
            pings: Vec::new(),
            scan: None,
            ping_tasks: Vec::new(),
            order: Reorder::new("servers"),
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        if self.seen == Some(state.files_revision) {
            return;
        }
        self.seen = Some(state.files_revision);
        let Some(inst) = state.instance(&self.id).cloned() else {
            return;
        };
        self.scan = Some(backend::run_blocking(
            cx,
            move |launcher| {
                let game_dir = launcher.game_dir(&inst);
                (worlds::list_worlds(&game_dir), ServerList::load(&game_dir))
            },
            |this, (worlds, servers), cx| {
                this.worlds = Some(worlds);
                match servers {
                    Ok(servers) => {
                        this.servers = Some(servers);
                        if this.show_servers {
                            this.ping_new(cx);
                        }
                    }
                    Err(err) => this.report("servers.unreadable", err.into(), cx),
                }
            },
        ));
    }

    fn report(&self, key: &str, err: AppError, cx: &mut Context<Self>) {
        self.shell.update(cx, |shell, cx| {
            shell.state.notify_error(key, &err);
            cx.notify();
        });
    }

    fn game_dir(&self, cx: &App) -> Option<PathBuf> {
        let state = &self.shell.read(cx).state;
        state.instance(&self.id).map(|inst| state.game_dir(inst))
    }

    // ---- Servers ----------------------------------------------------------------------------

    /// Ask servers that were not asked yet.
    fn ping_new(&mut self, cx: &mut Context<Self>) {
        let Some(servers) = &self.servers else {
            return;
        };
        let new: Vec<String> = servers
            .visible()
            .map(|(_, server)| server.address.clone())
            .filter(|address| self.pings.iter().all(|(asked, _)| asked != address))
            .collect();
        for address in new {
            self.pings.push((address.clone(), None));
            let asked = address.clone();
            let task = backend::run(
                cx,
                async move {
                    let answer = tokio::time::timeout(Duration::from_secs(8), ping_server(&asked));
                    answer.await.ok().and_then(Result::ok)
                },
                move |this: &mut Self, status, _| {
                    let answer = status.map(|status| {
                        let icon = status.icon.clone().map(png);
                        Arc::new(Answer { status, icon })
                    });
                    if let Some(entry) = this.pings.iter_mut().find(|(asked, _)| *asked == address)
                    {
                        entry.1 = Some(answer);
                    }
                },
            );
            self.ping_tasks.push(task);
        }
    }

    fn ping_all(&mut self, cx: &mut Context<Self>) {
        self.pings.clear();
        self.ping_tasks.clear();
        self.ping_new(cx);
        cx.notify();
    }

    /// Change the server list and save it.
    fn edit_servers(&mut self, edit: impl FnOnce(&mut ServerList), cx: &mut Context<Self>) {
        let Some(servers) = &mut self.servers else {
            return;
        };
        edit(servers);
        if let Err(err) = servers.save() {
            self.report("notice.save_failed", err.into(), cx);
        }
        self.ping_new(cx);
        cx.notify();
    }

    fn edit_server(&self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let servers = self.servers.as_ref();
        let entry = servers.zip(id).and_then(|(list, id)| list.entries.get(place_of(list, id)?));
        let (this, id) = (cx.entity(), id.map(str::to_string));
        dialogs::server::open(
            &self.shell,
            entry.cloned(),
            move |name, address, cx| {
                this.update(cx, |this, cx| {
                    let place = this.servers.as_ref().zip(id.as_ref());
                    let place = place.and_then(|(list, id)| place_of(list, id));
                    this.edit_servers(
                        |list| match place.and_then(|ix| list.entries.get_mut(ix)) {
                            Some(entry) => {
                                if entry.address != address {
                                    entry.icon = None;
                                }
                                entry.name = name;
                                entry.address = address;
                            }
                            None => list.entries.push(ServerEntry::new(name, address)),
                        },
                        cx,
                    );
                });
            },
            window,
            cx,
        );
    }

    fn servers_list(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let Some(servers) = &self.servers else {
            return skeleton::rows(4, 68.0, 44.0, p);
        };
        let mut rows = servers.visible().peekable();
        if rows.peek().is_none() {
            let add = button("add-first-server")
                .primary()
                .label(state.t("servers.add"))
                .on_click(cx.listener(|this, _, window, cx| this.edit_server(None, window, cx)));
            return empty_state(
                IconName::Server,
                state.t("servers.empty_title"),
                Some(state.t("servers.empty_body")),
                Some(add.into_any_element()),
                p,
            )
            .into_any_element();
        }
        let can_join =
            state.instance(&self.id).is_some_and(supports_quick_play) && !state.is_active(&self.id);
        card(p)
            .children(rows.map(|(ix, _)| self.server_place(state, servers, ix, can_join, cx)))
            .into_any_element()
    }

    /// Place of a server in the list, with which it can be moved.
    fn server_place(
        &self,
        state: &LauncherState,
        servers: &ServerList,
        ix: usize,
        can_join: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = server_id(servers, ix);
        let drawn = id.clone();
        let draw = move |this: &Self, cx: &mut Context<Self>| {
            let state = &this.shell.read(cx).state;
            // Its place in the list changes while it is moved.
            let row = this.servers.as_ref().and_then(|servers| {
                let ix = place_of(servers, &drawn)?;
                Some(this.server_row(state, ix, servers, can_join, cx))
            });
            div().children(row).into_any_element()
        };
        let row = self
            .order
            .handle(id.clone(), state.palette, cx, draw)
            .child(self.server_row(state, ix, servers, can_join, cx))
            .into_any_element();
        self.order.slot(id, row, state.palette, cx, move |this, moved, cx| {
            this.edit_servers(
                |list| {
                    if let Some(from) = place_of(list, moved) {
                        list.move_entry(from, ix);
                    }
                },
                cx,
            );
        })
    }

    fn server_row(
        &self,
        state: &LauncherState,
        ix: usize,
        servers: &ServerList,
        can_join: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (p, server) = (state.palette, &servers.entries[ix]);
        let ping =
            self.pings.iter().find(|(address, _)| *address == server.address).map(|(_, p)| p);
        let answer = ping.and_then(|ping| ping.as_ref()?.as_ref());
        let icon = answer.and_then(|a| a.icon.clone()).or_else(|| server.icon_png().map(png));

        let (line, facts): (AnyElement, Option<AnyElement>) = match ping {
            Some(Some(Some(answer))) => {
                let status = &answer.status;
                let players = format!("{} / {}", status.online, status.max);
                let facts = h_flex()
                    .flex_none()
                    .gap(u(16.0))
                    .text_size(u(13.0))
                    .text_color(p.text_secondary)
                    .child(
                        h_flex()
                            .gap(u(6.0))
                            .child(small_icon(IconName::Users).text_color(p.text_muted))
                            .child(players),
                    )
                    .child(
                        h_flex()
                            .gap(u(6.0))
                            .child(
                                small_icon(IconName::Signal)
                                    .text_color(ping_color(status.latency_ms, p)),
                            )
                            .child(format!("{} ms", status.latency_ms)),
                    );
                (motd(status, p), Some(facts.into_any_element()))
            }
            Some(Some(None)) => (
                div()
                    .text_color(p.status_danger)
                    .child(state.t("servers.offline"))
                    .into_any_element(),
                None,
            ),
            _ => (div().child(state.t("servers.asking")).into_any_element(), None),
        };

        let (shell, id, address) = (self.shell.clone(), self.id.clone(), server.address.clone());
        let (this, server_id) = (cx.entity(), server_id(servers, ix));
        let menu =
            Menu::new(move |menu, window, cx| server_menu(menu, &this, &server_id, window, cx));
        let row = card_row(p)
            .id(("server", ix))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(u(44.0))
                    .rounded(p.radius_sm)
                    .bg(p.bg_input)
                    .text_color(p.text_muted)
                    .map(|el| match icon {
                        Some(icon) => el.child(cover(icon, p.radius_sm)),
                        None => el.child(small_icon(IconName::Server)),
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(server.name.clone()),
                    )
                    .child(
                        div().truncate().text_size(u(13.0)).text_color(p.text_muted).child(line),
                    ),
            )
            .children(facts)
            .when(can_join, |row| {
                row.child(play_icon_button(("join", ix), state.t("servers.join"), p).on_click(
                    move |_, _, cx| {
                        let target = QuickPlay::Server(address.clone());
                        shell.update(cx, |shell, cx| shell.quick_play(&id, target, cx));
                    },
                ))
            })
            .child(menu.behind(more_button(("server-menu", ix), state), Anchor::TopRight));
        menu.on(row)
    }

    // ---- Worlds -----------------------------------------------------------------------------

    /// Run something slow with a world's files as a job.
    fn world_job<T: Send + 'static>(
        &self,
        title: SharedString,
        work: impl FnOnce() -> InstanceResult<T> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.id.clone();
        self.shell.update(cx, |shell, cx| {
            let job = shell.new_job(title, Some(&id));
            shell.start_job(
                job,
                |_, _| async move {
                    let done = tokio::task::spawn_blocking(work).await;
                    done.map_err(|err| AppError::Other(err.to_string()))?.map_err(AppError::from)
                },
                |_, _, _, _| {},
                window,
                cx,
            );
        });
    }

    fn import(&self, archive: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game_dir) = self.game_dir(cx) else {
            return;
        };
        let title = self.shell.read(cx).state.t("worlds.importing");
        self.world_job(title, move || worlds::import_world(&archive, &game_dir), window, cx);
    }

    fn worlds_list(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let Some(worlds) = &self.worlds else {
            return skeleton::rows(4, 68.0, 44.0, p);
        };
        if worlds.is_empty() {
            return empty_state(
                IconName::Globe,
                state.t("worlds.empty_title"),
                Some(state.t("instance.worlds_empty")),
                None,
                p,
            )
            .into_any_element();
        }
        let can_join =
            state.instance(&self.id).is_some_and(supports_quick_play) && !state.is_active(&self.id);
        card(p)
            .children(
                worlds
                    .iter()
                    .enumerate()
                    .map(|(ix, world)| self.world_row(state, ix, world, can_join, cx)),
            )
            .into_any_element()
    }

    fn world_row(
        &self,
        state: &LauncherState,
        ix: usize,
        world: &WorldInfo,
        can_join: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = state.palette;
        let mut facts: Vec<SharedString> = Vec::new();
        if world.hardcore {
            facts.push(state.t("worlds.hardcore"));
        } else if let Some(mode) = world.game_mode {
            facts.push(state.t(game_mode_key(mode)));
        }
        facts.extend(world.mc_version.clone().map(Into::into));
        facts.extend(world.last_played.map(|at| state.relative_time(at)));
        let facts = hint(facts.join(" · "), p).id(("world-facts", ix)).truncate();
        let (shell, id, folder) = (self.shell.clone(), self.id.clone(), world.folder.clone());
        let this = cx.entity();
        let menu = Menu::new(move |menu, window, cx| world_menu(menu, &this, ix, window, cx));
        let row = card_row(p)
            .id(("world", ix))
            .child(local_icon(world.icon.as_deref(), IconName::Globe, 44.0, p))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(world.name.clone()),
                    )
                    .child(match world.last_played {
                        Some(at) => exact_time(facts, at, state),
                        None => facts,
                    }),
            )
            .when(can_join, |row| {
                row.child(play_icon_button(("play-world", ix), state.t("worlds.play"), p).on_click(
                    move |_, _, cx| {
                        let target = QuickPlay::World(folder.clone());
                        shell.update(cx, |shell, cx| shell.quick_play(&id, target, cx));
                    },
                ))
            })
            .child(menu.behind(more_button(("world-menu", ix), state), Anchor::TopRight));
        menu.on(row)
    }
}

fn png(bytes: Vec<u8>) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, bytes))
}

fn ping_color(latency_ms: u32, p: XcPalette) -> gpui_kit::Hsla {
    match latency_ms {
        0..=99 => p.status_play,
        100..=249 => p.status_warn,
        _ => p.status_danger,
    }
}

/// First line of the server's message in its own colors.
fn motd(status: &ServerStatus, p: XcPalette) -> AnyElement {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for span in &status.motd {
        // The message has two lines; a row has room for one.
        let line = span.text.replace('\n', "  ");
        let start = text.len();
        text.push_str(&line);
        highlights.push((
            start..text.len(),
            HighlightStyle {
                color: Some(span.color.map_or(p.text_secondary, |color| rgb(color).into())),
                font_weight: span.bold.then_some(FontWeight::BOLD),
                ..HighlightStyle::default()
            },
        ));
    }
    StyledText::new(text).with_highlights(highlights).into_any_element()
}

pub fn game_mode_key(mode: GameMode) -> &'static str {
    match mode {
        GameMode::Survival => "worlds.survival",
        GameMode::Creative => "worlds.creative",
        GameMode::Adventure => "worlds.adventure",
        GameMode::Spectator => "worlds.spectator",
    }
}

fn menu_item(label: SharedString, icon: IconName) -> MenuItem {
    MenuItem::new(label).icon(small_icon(icon))
}

fn server_menu(
    menu: PopupMenu,
    tab: &Entity<WorldsTab>,
    server_id: &SharedString,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let this = tab.read(cx);
    let state = &this.shell.read(cx).state;
    let servers = this.servers.as_ref();
    let server = servers.and_then(|list| list.entries.get(place_of(list, server_id)?));
    let Some(server) = server else {
        return menu;
    };
    let p = state.palette;
    let [edit, copy, remove] =
        ["action.edit", "servers.copy_address", "action.remove"].map(|key| state.t(key));
    let address = server.address.clone();
    let goal = (QuickPlay::Server(address.clone()), server.name.clone());
    let (shell, id) = (this.shell.clone(), this.id.clone());
    let (for_edit, for_remove) = (tab.clone(), tab.clone());
    let (edited, removed) = (server_id.clone(), server_id.clone());
    menu.item(menu_item(edit, IconName::Pencil).on_click(move |_, window, cx| {
        for_edit.update(cx, |this, cx| this.edit_server(Some(&edited), window, cx));
    }))
    .item(menu_item(copy, IconName::Copy).on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
    }))
    .map(|menu| shortcut_menu(menu, &shell, &id, Some(goal), window, cx))
    .separator()
    .item(menu_item(remove, IconName::Trash).danger(p).on_click(move |_, _, cx| {
        for_remove.update(cx, |this, cx| {
            this.edit_servers(
                |list| {
                    if let Some(ix) = place_of(list, &removed) {
                        list.entries.remove(ix);
                    }
                },
                cx,
            );
        });
    }))
}

fn world_menu(
    menu: PopupMenu,
    tab: &Entity<WorldsTab>,
    ix: usize,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let this = tab.read(cx);
    let state = &this.shell.read(cx).state;
    let Some(world) = this.worlds.as_ref().and_then(|worlds| worlds.get(ix)).cloned() else {
        return menu;
    };
    let (p, active) = (state.palette, state.is_active(&this.id));
    let changing = state.is_changing(&this.id);
    let [details, open, data_packs, rename, duplicate, back_up, delete] = [
        "worlds.details",
        "instance.open_folder",
        "worlds.data_packs",
        "action.rename",
        "instance.duplicate",
        "worlds.back_up",
        "action.delete",
    ]
    .map(|key| state.t(key));
    let (shell, id) = (this.shell.clone(), this.id.clone());
    let goal = (QuickPlay::World(world.folder.clone()), world.name.clone());
    let with_world = |action: fn(&WorldsTab, WorldInfo, &mut Window, &mut Context<WorldsTab>)| {
        let (tab, world) = (tab.clone(), world.clone());
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
            tab.update(cx, |this, cx| action(this, world.clone(), window, cx));
        }
    };
    menu.item(menu_item(details, IconName::Info).on_click({
        let (shell, world) = (shell.clone(), world.clone());
        move |_, window, cx| dialogs::world::open(&shell, world.clone(), window, cx)
    }))
    .item(menu_item(open, IconName::FolderOpen).on_click({
        let folder = world.path.clone();
        move |_, _, cx| open_folder(&folder, cx)
    }))
    .item(menu_item(data_packs, IconName::Package).on_click({
        let (shell, id, world) = (shell.clone(), id.clone(), world.clone());
        move |_, window, cx| dialogs::data_packs::open(&shell, &id, world.clone(), window, cx)
    }))
    .map(|menu| shortcut_menu(menu, &shell, &id, Some(goal), window, cx))
    .separator()
    // The game writes these files while it runs.
    .item(menu_item(rename, IconName::Pencil).disabled(active).on_click(with_world(rename_world)))
    .item(
        menu_item(duplicate, IconName::Copy).disabled(active).on_click(with_world(duplicate_world)),
    )
    .item(
        menu_item(back_up, IconName::Archive).disabled(active).on_click(with_world(back_up_world)),
    )
    .separator()
    .item(
        // A copy or backup of it may not be done yet.
        menu_item(delete, IconName::Trash)
            .danger(p)
            .disabled(active || changing)
            .on_click(with_world(delete_world)),
    )
}

fn rename_world(
    this: &WorldsTab,
    world: WorldInfo,
    window: &mut Window,
    cx: &mut Context<WorldsTab>,
) {
    let state = &this.shell.read(cx).state;
    let prompt = Prompt {
        title: state.t("worlds.rename"),
        value: world.name.into(),
        confirm: state.t("action.rename"),
        ..Prompt::default()
    };
    let shell = this.shell.clone();
    prompt::open(
        &this.shell,
        prompt,
        move |name, _, cx| {
            worlds::rename_world(&world.path, name)
                .map_err(|err| SharedString::from(err.to_string()))?;
            shell.update(cx, |shell, cx| shell.files_changed(cx));
            Ok(())
        },
        window,
        cx,
    );
}

fn duplicate_world(
    this: &WorldsTab,
    world: WorldInfo,
    window: &mut Window,
    cx: &mut Context<WorldsTab>,
) {
    let state = &this.shell.read(cx).state;
    let name = state.tf("instance.copy_name", &[("name", &world.name)]);
    let copy = name.to_string();
    this.world_job(name, move || worlds::clone_world(&world.path, &copy), window, cx);
}

fn back_up_world(
    this: &WorldsTab,
    world: WorldInfo,
    window: &mut Window,
    cx: &mut Context<WorldsTab>,
) {
    let state = &this.shell.read(cx).state;
    let title = state.tf("worlds.backing_up", &[("name", &world.name)]);
    let done_text = state.tf("worlds.backed_up", &[("name", &world.name)]);
    let folder = this.game_dir(cx).map(|dir| dir.join("backups")).unwrap_or_default();
    let _ = std::fs::create_dir_all(&folder);
    let (shell, id) = (this.shell.clone(), this.id.clone());
    pick_target(
        &folder,
        &format!("{}.zip", world.folder),
        window,
        cx,
        move |target, window, cx| {
            shell.update(cx, |shell, cx| {
                let job = shell.new_job(title, Some(&id));
                let file = target.clone();
                shell.start_job(
                    job,
                    |_, _| async move {
                        let work = move || worlds::backup_world(&world.path, &file);
                        let done = tokio::task::spawn_blocking(work).await;
                        done.map_err(|err| AppError::Other(err.to_string()))?
                            .map_err(AppError::from)
                    },
                    move |shell, (), _, _| {
                        let detail = Some(target.display().to_string());
                        shell.state.notify(NoticeKind::Success, done_text, detail);
                    },
                    window,
                    cx,
                );
            });
        },
    );
}

fn delete_world(
    this: &WorldsTab,
    world: WorldInfo,
    window: &mut Window,
    cx: &mut Context<WorldsTab>,
) {
    let state = &this.shell.read(cx).state;
    let title = state.tf("worlds.delete_title", &[("name", &world.name)]);
    let (body, ok, cancel) =
        (state.t("dialog.recycle_body"), state.t("action.delete"), state.t("action.cancel"));
    let shell = this.shell.clone();
    let on_confirm = move |window: &mut Window, cx: &mut App| {
        let (name, path) = (world.name.clone(), world.path.clone());
        shell.update(cx, |shell, cx| shell.delete_files(name, vec![path], window, cx));
    };
    confirm(title, body, ok, cancel, on_confirm, window, cx);
}

fn is_archive(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

impl Render for WorldsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let list = if self.show_servers {
            self.servers_list(state, cx)
        } else {
            self.worlds_list(state, cx)
        };
        let switch = segmented(
            "worlds-or-servers",
            [state.t("instance.worlds"), state.t("servers.title")],
            Some(usize::from(self.show_servers)),
            p,
            cx.listener(|this, ix: &usize, _, cx| {
                this.show_servers = *ix == 1;
                if this.show_servers {
                    this.ping_new(cx);
                }
                cx.notify();
            }),
        );
        let actions: Div = if self.show_servers {
            h_flex()
                .gap(u(8.0))
                .child(
                    icon_button("ping-again", state.t("servers.refresh"), IconName::RefreshCw, p)
                        .on_click(cx.listener(|this, _, _, cx| this.ping_all(cx))),
                )
                .child(
                    button("add-server")
                        .icon(small_icon(IconName::Plus))
                        .label(state.t("servers.add"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.edit_server(None, window, cx)),
                        ),
                )
        } else {
            let this = cx.entity();
            h_flex().child(
                button("import-world")
                    .icon(small_icon(IconName::Import))
                    .label(state.t("worlds.import"))
                    .on_click(move |_, window, cx| {
                        let this = this.clone();
                        pick_files(true, window, cx, move |files, window, cx| {
                            this.update(cx, |this, cx| {
                                for file in files {
                                    this.import(file, window, cx);
                                }
                            });
                        });
                    }),
            )
        };

        v_flex()
            .id("worlds")
            .size_full()
            .overflow_y_scrollbar()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent_aqua_soft))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
                for file in dropped.paths().iter().filter(|path| is_archive(path)) {
                    this.import(file.clone(), window, cx);
                }
            }))
            .child(
                v_flex()
                    .min_h_full()
                    .px(u(28.0))
                    .pt(u(8.0))
                    .pb(u(32.0))
                    .gap(u(14.0))
                    .child(h_flex().justify_between().child(switch).child(actions))
                    .child(div().flex_1().child(list)),
            )
    }
}
