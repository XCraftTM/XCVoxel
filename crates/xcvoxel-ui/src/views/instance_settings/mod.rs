//! Settings of a single instance.

mod version;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Window, div};
use xcvoxel_core::{GraphicsBackend, InstanceRecord, LoaderKind, McVersion};
use xcvoxel_instance::{Component, InstanceSettings};

use self::version::Builds;
use super::game_options::{GameOptionsView, GameSection};
use crate::backend;
use crate::components::{
    Disableable as _, button, card, icon_button, icon_plate, input_row, section_entry,
    section_title, segmented, setting_row, u,
};
use crate::dialogs::new_instance::category_choice;
use crate::dialogs::{self, pick_folder};
use crate::reorder::Reorder;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::views::instance_actions::open_folder;

pub const GRAPHICS_OPTIONS: [(GraphicsBackend, &str); 3] = [
    (GraphicsBackend::Auto, "graphics.auto"),
    (GraphicsBackend::Vulkan, "graphics.vulkan"),
    (GraphicsBackend::OpenGl, "graphics.opengl"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    Version,
    Game,
    Java,
    Advanced,
}

const SECTIONS: [(Section, &str, IconName); 5] = [
    (Section::General, "instance.general", IconName::SlidersHorizontal),
    (Section::Version, "instance.version", IconName::Boxes),
    (Section::Game, "settings.game", IconName::Gamepad2),
    (Section::Java, "settings.java", IconName::Coffee),
    (Section::Advanced, "instance.advanced", IconName::Terminal),
];

pub struct SettingsTab {
    shell: Entity<XcVoxelShell>,
    id: String,
    section: Section,
    settings: InstanceSettings,
    seen: u64,
    name: Entity<InputState>,
    sync_group: Entity<InputState>,
    notes: Entity<TextareaState>,
    options: Entity<GameOptionsView>,
    components: Vec<Component>,
    order: Reorder,
    builds: Builds,
    _subscriptions: [Subscription; 3],
}

impl SettingsTab {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = &shell.read(cx).state;
        let seen = state.files_revision;
        let automatic = state.t("settings.window_auto");
        let inst = state.instance(&id).cloned();
        let settings = inst.as_ref().and_then(|inst| backend::launcher(cx).settings(inst).ok());
        let settings = settings.unwrap_or_default();
        let components = inst.as_ref().and_then(|inst| backend::launcher(cx).components(inst).ok());
        let components = components.unwrap_or_default();
        let texts = [
            inst.map(|inst| inst.name).unwrap_or_default(),
            settings.sync_group.clone().unwrap_or_default(),
        ];
        let [name, sync_group] =
            texts.map(|text| cx.new(|cx| InputState::new(window, cx).default_value(text)));
        let notes =
            cx.new(|cx| TextareaState::new(window, cx).default_value(settings.notes.clone()));
        // Written while the user types, so nothing is lost when the tab closes.
        let save = |this: &mut Self, event: &InputEvent, cx: &mut Context<Self>| {
            if matches!(event, InputEvent::Change) {
                this.save_fields(cx);
            }
        };
        let subscriptions = [
            cx.subscribe(&name, move |this, _, event, cx| save(this, event, cx)),
            cx.subscribe(&sync_group, move |this, _, event, cx| save(this, event, cx)),
            cx.subscribe(&notes, move |this, _, event, cx| save(this, event, cx)),
        ];
        let (handle, instance) = (shell.clone(), Some(id.clone()));
        let options = cx.new(|cx| GameOptionsView::new(handle, automatic, instance, window, cx));
        Self {
            shell,
            id,
            section: Section::General,
            settings,
            seen,
            name,
            sync_group,
            notes,
            options,
            components,
            order: Reorder::new("components"),
            builds: Builds::default(),
            _subscriptions: subscriptions,
        }
    }

    // ---- Data -------------------------------------------------------------------------------

    /// Change the settings on the disk and read them back.
    fn edit(&mut self, edit: impl FnOnce(&mut InstanceSettings), cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.shell.update(cx, |shell, cx| {
            shell.state.edit_settings(&id, edit);
            cx.notify();
        });
        self.reload(cx);
        cx.notify();
    }

    fn reload(&mut self, cx: &Context<Self>) {
        let state = &self.shell.read(cx).state;
        self.seen = state.files_revision;
        let (launcher, inst) = (backend::launcher(cx), state.instance(&self.id));
        if let Some(settings) = inst.and_then(|inst| launcher.settings(inst).ok()) {
            self.settings = settings;
        }
        if let Some(components) = inst.and_then(|inst| launcher.components(inst).ok()) {
            self.components = components;
        }
    }

    fn save_fields(&mut self, cx: &mut Context<Self>) {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let (name, group) = (text(&self.name), text(&self.sync_group));
        let group = Some(group).filter(|name| !name.is_empty());
        let state = &self.shell.read(cx).state;
        if state.instance(&self.id).is_some_and(|inst| inst.name != name) {
            let id = self.id.clone();
            self.shell.update(cx, |shell, cx| {
                shell.state.rename_instance(&id, &name);
                cx.notify();
            });
        }
        let notes = self.notes.read(cx).value().trim_end().to_string();
        if (&group, &notes) != (&self.settings.sync_group, &self.settings.notes) {
            self.edit(|settings| (settings.sync_group, settings.notes) = (group, notes), cx);
        }
    }

    // ---- Sections ---------------------------------------------------------------------------

    fn general(&self, state: &LauncherState, inst: &InstanceRecord) -> AnyElement {
        let p = state.palette;
        let (for_icon, for_category, for_graphics, for_delete) =
            (self.shell.clone(), self.shell.clone(), self.shell.clone(), self.shell.clone());
        let ids: [String; 4] = std::array::from_fn(|_| self.id.clone());
        let [icon_id, category_id, graphics_id, delete_id] = ids;
        let icon = h_flex()
            .gap(u(12.0))
            .child(icon_plate(&inst.icon_key, &inst.plate, 44.0, p))
            .child(button("change-icon").label(state.t("action.change")).on_click(
                move |_, window, cx| {
                    dialogs::look::open(&for_icon, &icon_id, window, cx);
                },
            ));
        let category = category_choice(state, &inst.group_name, move |name, cx| {
            for_category.update(cx, |shell, cx| {
                shell.state.move_instance(&category_id, &name, None);
                cx.notify();
            });
        });
        // Older versions only know OpenGL.
        let has_backends =
            inst.mc_version.parse::<McVersion>().is_ok_and(|v| v.supports_vulkan_backend());
        let graphics = has_backends.then(|| {
            let selected =
                GRAPHICS_OPTIONS.iter().position(|(backend, _)| *backend == inst.graphics_backend);
            let options = GRAPHICS_OPTIONS.map(|(_, key)| state.t(key));
            let control = segmented("graphics", options, selected, p, move |ix, _, cx| {
                for_graphics.update(cx, |shell, cx| {
                    shell.state.set_instance_graphics(&graphics_id, GRAPHICS_OPTIONS[*ix].0);
                    cx.notify();
                });
            });
            let explanation = Some(state.t("instance.settings_graphics_hint"));
            setting_row(state.t("instance.settings_graphics"), explanation, control, p)
        });
        let folder = state.game_dir(inst);
        let shown = folder.display().to_string();
        let open = button("open-folder")
            .label(state.t("instance.open_folder"))
            .on_click(move |_, _, cx| open_folder(&folder, cx));
        let delete = button("delete-instance")
            .danger()
            .label(state.t("instance.delete"))
            .disabled(state.is_active(&self.id) || state.is_changing(&self.id))
            .on_click(move |_, window, cx| {
                dialogs::confirm_delete_instances(&for_delete, vec![delete_id.clone()], window, cx);
            });
        v_flex()
            .gap(u(20.0))
            .child(
                card(p)
                    .child(input_row(
                        state.t("instance.settings_name"),
                        SharedString::default(),
                        &self.name,
                        300.0,
                        p,
                    ))
                    .child(setting_row(state.t("instance.settings_icon"), None, icon, p))
                    .child(setting_row(state.t("instance.settings_category"), None, category, p))
                    .children(graphics)
                    .child(setting_row(
                        state.t("instance.settings_folder"),
                        Some(shown.into()),
                        open,
                        p,
                    )),
            )
            .child(v_flex().gap(u(10.0)).child(section_title(state.t("instance.notes"), p)).child(
                Textarea::new(&self.notes).aria_label(state.t("instance.notes")).h(u(120.0)),
            ))
            .child(card(p).child(setting_row(
                state.t("instance.delete"),
                Some(state.t("instance.settings_delete_hint")),
                delete,
                p,
            )))
            .into_any_element()
    }

    /// Options every instance can have on its own.
    fn game_options(&self, section: GameSection, cx: &mut Context<Self>) -> AnyElement {
        self.options.update(cx, |view, _| view.show(section));
        self.options.clone().into_any_element()
    }

    fn advanced(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let project = self.settings.dev_project.as_ref();
        let dev_project = {
            let this = cx.entity();
            let pick = button("dev-project").label(state.t("action.select")).on_click(
                move |_, window, cx| {
                    let this = this.clone();
                    pick_folder(window, cx, move |folder, _, cx| {
                        this.update(cx, |this, cx| {
                            this.edit(|settings| settings.dev_project = Some(folder), cx);
                        });
                    });
                },
            );
            let clear = project.is_some().then(|| {
                icon_button("clear-project", state.t("action.remove"), IconName::X, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.edit(|settings| settings.dev_project = None, cx);
                    }),
                )
            });
            h_flex().gap(u(6.0)).children(clear).child(pick)
        };
        let project_hint = match project {
            Some(folder) => folder.display().to_string().into(),
            None => state.t("instance.dev_project_hint"),
        };
        let sharing = card(p)
            .child(input_row(
                state.t("instance.sync_group"),
                state.t("instance.sync_group_hint"),
                &self.sync_group,
                320.0,
                p,
            ))
            .when(inst.loader != LoaderKind::Vanilla, |el| {
                el.child(setting_row(
                    state.t("instance.dev_project"),
                    Some(project_hint),
                    dev_project,
                    p,
                ))
            });

        sharing.into_any_element()
    }
}

impl Render for SettingsTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.seen != self.shell.read(cx).state.files_revision {
            self.reload(cx);
        }
        if self.section == Section::Version {
            self.load_builds(cx);
        }
        let options = match self.section {
            Section::Java => Some(self.game_options(GameSection::Java, cx)),
            Section::Game => Some(self.game_options(GameSection::Game, cx)),
            Section::Advanced => Some(self.game_options(GameSection::Advanced, cx)),
            Section::General | Section::Version => None,
        };
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let Some(inst) = state.instance(&self.id) else {
            return div().into_any_element();
        };
        let nav =
            v_flex().flex_none().w(u(204.0)).h_full().pl(u(28.0)).pt(u(8.0)).gap(u(2.0)).children(
                SECTIONS.map(|(section, key, icon)| {
                    section_entry(key, state.t(key), icon, section == self.section, p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.section = section;
                            cx.notify();
                        }),
                    )
                }),
            );
        let body = match self.section {
            Section::General => self.general(state, inst),
            Section::Version => self.version(state, inst, cx),
            Section::Java | Section::Game => v_flex().children(options).into_any_element(),
            Section::Advanced => v_flex()
                .gap(u(20.0))
                .children(options)
                .child(self.advanced(state, inst, cx))
                .into_any_element(),
        };
        let id = SECTIONS.iter().find(|(s, ..)| *s == self.section).map_or("", |(_, key, _)| key);
        div()
            .flex()
            .size_full()
            .child(nav)
            .child(v_flex().flex_1().min_w_0().h_full().overflow_y_scrollbar().id(id).child(
                div().w_full().max_w(u(800.0)).px(u(24.0)).pt(u(8.0)).pb(u(40.0)).child(body),
            ))
            .into_any_element()
    }
}
