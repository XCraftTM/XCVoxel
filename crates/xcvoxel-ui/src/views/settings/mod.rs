//! Settings: section list on the left, controls on the right.

mod about;
mod accounts;
mod assistants;
mod general;
mod keys;
mod plugins;
mod stores;
mod sync;

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, div};

use crate::components::{page_title, section_entry, section_list, u};
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::{Page, SettingsSection};
use crate::views::game_options::GameSection;

pub use general::{accent_swatches, theme_cards};
pub use keys::Recording;

pub const SECTIONS: [(SettingsSection, &str, IconName); 12] = [
    (SettingsSection::Appearance, "settings.appearance", IconName::Palette),
    (SettingsSection::Keys, "settings.keys", IconName::Keyboard),
    (SettingsSection::Game, "settings.game", IconName::Gamepad2),
    (SettingsSection::Java, "settings.java", IconName::Coffee),
    (SettingsSection::Advanced, "instance.advanced", IconName::Terminal),
    (SettingsSection::Stores, "settings.stores", IconName::Store),
    (SettingsSection::Plugins, "settings.plugins", IconName::Plug),
    (SettingsSection::Assistants, "settings.assistants", IconName::Bot),
    (SettingsSection::Sync, "settings.sync", IconName::RefreshCw),
    (SettingsSection::Storage, "settings.storage", IconName::HardDrive),
    (SettingsSection::Accounts, "settings.accounts", IconName::Users),
    (SettingsSection::About, "settings.about", IconName::Info),
];

pub fn section_label(section: SettingsSection) -> &'static str {
    SECTIONS.iter().find(|(s, ..)| *s == section).map_or("", |(_, label, _)| label)
}

pub fn render(
    shell: &XcVoxelShell,
    current: SettingsSection,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;

    let nav = section_list(p).w(u(212.0)).pl(u(20.0)).pt(u(24.0)).children(SECTIONS.map(
        |(section, key, icon)| {
            let active = section == current;
            let label = state.t(key);
            section_entry(key, label, icon, active, p).on_click(
                cx.listener(move |this, _, _, cx| this.open_page(Page::Settings(section), cx)),
            )
        },
    ));

    let title = section_label(current);
    let body = match current {
        SettingsSection::Appearance => general::appearance(shell, cx),
        SettingsSection::Keys => keys::render(shell, cx),
        SettingsSection::Game => general::game_options(shell, GameSection::Game, cx),
        SettingsSection::Java => general::game_options(shell, GameSection::Java, cx),
        SettingsSection::Advanced => general::game_options(shell, GameSection::Advanced, cx),
        SettingsSection::Storage => general::storage(shell, cx),
        SettingsSection::Stores => stores::render(shell, cx),
        SettingsSection::Plugins => plugins::render(shell, cx),
        SettingsSection::Assistants => assistants::render(shell, cx),
        SettingsSection::Sync => sync::render(shell, cx),
        SettingsSection::Accounts => accounts::render(shell, cx),
        SettingsSection::About => about::render(shell, cx),
    };

    let content = v_flex()
        .w_full()
        .max_w(u(800.0))
        .px(u(28.0))
        .pt(u(26.0))
        .pb(u(40.0))
        .gap(u(20.0))
        .child(page_title(state.t(title), p))
        .child(body);
    div()
        .flex()
        .size_full()
        .child(nav)
        .child(
            // Named after the section, so each one starts at the top.
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scrollbar()
                .id(title)
                .child(motion::enter_later(content, "section", (0.0, 10.0), cx)),
        )
        .into_any_element()
}
