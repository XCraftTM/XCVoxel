//! Details of a singleplayer world: seed, difficulty, size and players.

use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Task, Window, div, px};
use xcvoxel_instance::worlds::{self, Difficulty};
use xcvoxel_instance::{PlayerInfo, WorldInfo};

use super::form_body;
use crate::backend;
use crate::components::{card, card_row, section_title, u};
use crate::format;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::theme_bridge::XcPalette;
use crate::views::worlds::game_mode_key;

struct WorldDetails {
    shell: Entity<XcVoxelShell>,
    world: WorldInfo,
    /// Read from many files, so it arrives later.
    more: Option<(u64, Vec<PlayerInfo>)>,
    _task: Task<()>,
}

pub fn open(shell: &Entity<XcVoxelShell>, world: WorldInfo, window: &mut Window, cx: &mut App) {
    let title = SharedString::from(world.name.clone());
    let path = world.path.clone();
    let view = cx.new(|cx| WorldDetails {
        shell: shell.clone(),
        world,
        more: None,
        _task: backend::run_blocking(
            cx,
            move |_| (worlds::world_size(&path), worlds::read_players(&path)),
            |this: &mut WorldDetails, more, _| this.more = Some(more),
        ),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(520.0)).child(view.clone())
    });
}

fn fact(label: SharedString, value: impl IntoElement, p: XcPalette) -> impl IntoElement {
    card_row(p)
        .min_h(u(42.0))
        .py(u(8.0))
        .justify_between()
        .child(div().text_color(p.text_secondary).child(label))
        .child(value)
}

fn player_facts(state: &LauncherState, player: &PlayerInfo) -> SharedString {
    let mut facts: Vec<SharedString> = Vec::new();
    facts.extend(player.game_mode.map(|mode| state.t(game_mode_key(mode))));
    facts.push(state.tf("worlds.level", &[("n", &player.level.to_string())]));
    facts.extend(player.position.map(|[x, y, z]| format!("{x:.0} {y:.0} {z:.0}").into()));
    facts.extend(player.dimension.clone().map(|dimension| {
        dimension.strip_prefix("minecraft:").unwrap_or(&dimension).to_string().into()
    }));
    facts.join(" · ").into()
}

impl Render for WorldDetails {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let world = &self.world;
        let difficulty = world.difficulty.map(|difficulty| {
            state.t(match difficulty {
                Difficulty::Peaceful => "worlds.peaceful",
                Difficulty::Easy => "worlds.easy",
                Difficulty::Normal => "worlds.normal",
                Difficulty::Hard => "worlds.hard",
            })
        });
        let yes_no = |on: bool| state.t(if on { "action.yes" } else { "action.no" });
        let size = self.more.as_ref().map_or_else(|| "…".into(), |(size, _)| format::bytes(*size));
        let players = self.more.as_ref().map(|(_, players)| players.as_slice()).unwrap_or_default();

        form_body()
            .child(
                card(p)
                    .children(world.seed.map(|seed| {
                        let seed = seed.to_string();
                        fact(
                            state.t("worlds.seed"),
                            h_flex()
                                .gap(u(6.0))
                                .child(seed.clone())
                                .child(Clipboard::new("copy-seed").value(seed)),
                            p,
                        )
                    }))
                    .children(difficulty.map(|text| fact(state.t("worlds.difficulty"), text, p)))
                    .child(fact(state.t("worlds.cheats"), yes_no(world.cheats), p))
                    .child(fact(state.t("worlds.played"), state.duration(world.ticks / 20), p))
                    .child(fact(state.t("worlds.size"), size, p)),
            )
            .when(!players.is_empty(), |body| {
                body.child(
                    v_flex().gap(u(8.0)).child(section_title(state.t("worlds.players"), p)).child(
                        card(p).children(players.iter().map(|player| {
                            card_row(p)
                                .min_h(u(42.0))
                                .py(u(8.0))
                                .justify_between()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(p.text_secondary)
                                        .child(player.uuid.clone()),
                                )
                                .child(div().flex_none().child(player_facts(state, player)))
                        })),
                    ),
                )
            })
    }
}
