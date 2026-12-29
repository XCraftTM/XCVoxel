//! Quick access to games, pages and actions by typing.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Window, px};
use xcvoxel_core::ContentType;

use super::{import, modpack, new_instance};
use crate::components::{hint, small_icon, u};
use crate::shell::XcVoxelShell;
use crate::state::{Browse, InstanceTab, LauncherState, Page, SettingsSection};
use crate::views::settings;

/// Games offered before anything is typed.
const RECENT: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Play(String),
    Page(Page),
    Downloads,
    NewInstance,
    ImportPack,
    ImportLauncher,
}

struct Entry {
    target: Target,
    label: SharedString,
    icon: IconName,
}

struct Palette {
    shell: Entity<XcVoxelShell>,
    command: Entity<CommandState>,
}

pub fn open(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let command = cx.new(|cx| CommandState::new(window, cx));
    let view = cx.new(|_| Palette { shell: shell.clone(), command: command.clone() });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.close_button(false).w(px(560.0)).p(px(0.0)).child(view.clone())
    });
    command.update(cx, |command, cx| command.focus(window, cx));
}

fn games(state: &LauncherState, all: bool) -> Vec<Entry> {
    let mut instances: Vec<_> =
        state.instances.iter().filter(|inst| !state.is_active(&inst.id)).collect();
    instances.sort_by_key(|inst| std::cmp::Reverse(inst.last_played_at));
    if !all {
        instances.truncate(RECENT);
    }
    let entry = |inst: &xcvoxel_core::InstanceRecord| Entry {
        target: Target::Play(inst.id.clone()),
        label: inst.name.clone().into(),
        icon: IconName::Play,
    };
    instances.into_iter().map(entry).collect()
}

fn pages(state: &LauncherState, all: bool) -> Vec<Entry> {
    let page =
        |page, key: &str, icon| Entry { target: Target::Page(page), label: state.t(key), icon };
    let discover = Page::Discover(Browse { content: ContentType::Modpack, instance: None });
    let settings = Page::Settings(SettingsSection::Appearance);
    let mut entries = vec![
        page(Page::Library, "nav.library", IconName::LayoutGrid),
        page(discover, "nav.discover", IconName::Compass),
        page(Page::Skins, "nav.skins", IconName::Shirt),
        page(Page::Screenshots, "nav.screenshots", IconName::Camera),
        page(Page::Playtime, "nav.playtime", IconName::ChartColumn),
        Entry {
            target: Target::Downloads,
            label: state.t("nav.downloads"),
            icon: IconName::Download,
        },
        page(settings, "nav.settings", IconName::Settings),
    ];
    if all {
        entries.extend(state.instances.iter().map(|inst| Entry {
            target: Target::Page(Page::Instance(
                inst.id.clone(),
                InstanceTab::default_for(inst.loader),
            )),
            label: inst.name.clone().into(),
            icon: IconName::Box,
        }));
        entries.extend(settings::SECTIONS.map(|(section, key, icon)| Entry {
            target: Target::Page(Page::Settings(section)),
            label: format!("{}: {}", state.t("nav.settings"), state.t(key)).into(),
            icon,
        }));
    }
    entries
}

fn actions(state: &LauncherState) -> Vec<Entry> {
    let action = |target, key: &str, icon| Entry { target, label: state.t(key), icon };
    vec![
        action(Target::NewInstance, "library.new_instance", IconName::Plus),
        action(Target::ImportPack, "library.import_pack", IconName::PackageOpen),
        action(Target::ImportLauncher, "library.import_launcher", IconName::FolderInput),
    ]
}

fn go(shell: &Entity<XcVoxelShell>, target: Target, window: &mut Window, cx: &mut App) {
    match target {
        Target::Downloads => shell.update(cx, |shell, cx| shell.show_downloads(true, cx)),
        Target::NewInstance => new_instance::open(shell, None, window, cx),
        Target::ImportPack => modpack::open_source(shell, window, cx),
        Target::ImportLauncher => import::open(shell, window, cx),
        Target::Play(id) => {
            shell.update(cx, |shell, cx| {
                shell.open_instance_default(&id, cx);
                shell.play_instance(&id, cx);
            });
        }
        Target::Page(page) => shell.update(cx, |shell, cx| shell.open_page(page, cx)),
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = !self.command.read(cx).query(cx).trim().is_empty();
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let groups = [
            ("palette.play", games(state, typed)),
            ("palette.go_to", pages(state, typed)),
            ("palette.actions", actions(state)),
        ];
        let mut command = Command::new(&self.command)
            .bordered(false)
            .rounded(p.radius_lg)
            .max_h(u(420.0))
            .placeholder(state.t("palette.search"));
        let mut targets: Vec<Vec<Target>> = Vec::new();
        for (key, entries) in groups {
            if entries.is_empty() {
                continue;
            }
            let items = entries.iter().map(|entry| {
                CommandItem::new().label(entry.label.clone()).icon(small_icon(entry.icon))
            });
            command = command.group(CommandGroup::new().label(state.t(key)).items(items));
            targets.push(entries.into_iter().map(|entry| entry.target).collect());
        }
        let nothing = state.t("palette.empty");
        let (shell, targets, this) = (self.shell.clone(), Rc::new(targets), cx.entity());
        command
            .empty(move |_, _, _| hint(nothing.clone(), p).p(u(24.0)))
            .on_query(move |_, _, cx| this.update(cx, |_, cx| cx.notify()))
            .on_confirm(move |ix, window, cx| {
                let target = targets.get(ix.section).and_then(|section| section.get(ix.row));
                let (Some(target), shell) = (target.cloned(), shell.clone()) else {
                    return;
                };
                window.close_dialog(cx);
                window.defer(cx, move |window, cx| go(&shell, target, window, cx));
            })
    }
}
