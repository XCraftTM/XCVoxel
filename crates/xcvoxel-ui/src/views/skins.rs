//! Skins and capes of the player.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, Context, Div, Entity, ExternalPaths, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, RenderImage, SharedString, Task, Window, div, img,
};
use image::RgbaImage;
use xcvoxel_app::default_skins::{DEFAULT_SKINS, DefaultSkin, default_skin};
use xcvoxel_app::skins::SavedSkin;
use xcvoxel_app::{AppError, AppResult};
use xcvoxel_app::{render_player, render_player_posed};
use xcvoxel_auth::{AuthError, PlayerProfile};
use xcvoxel_core::Motion;

use crate::backend;
use crate::components::{
    Disableable as _, HoverUnless as _, Menu, MenuItem, NeedsInternet as _, Pressable, badge,
    button, hint, more_button, notice_box, page_title, pressable, section_title, segmented,
    small_icon, u,
};
use crate::dialogs::prompt::{self, Prompt};
use crate::dialogs::{confirm, pick_files};
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, NoticeKind, Page, SettingsSection};
use crate::theme_bridge::XcPalette;
use crate::web_image::to_picture;

const PREVIEW: (u32, u32) = (520, 760);
const THUMBNAIL: (u32, u32) = (200, 300);
/// The player looks a bit to the side at first.
const START_ANGLE: f32 = 0.45;
/// How long to wait after a texture could not be loaded.
const TRY_AGAIN: Duration = Duration::from_secs(10);

/// Where a skin comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Look {
    /// What the account wears right now, as `(address, slim arms)`.
    Worn(String, bool),
    /// File in the library.
    Saved(String, bool),
    /// Comes with Minecraft, as `(position in the list, slim arms)`.
    Original(usize, bool),
}

impl Look {
    fn texture(&self) -> String {
        match self {
            Self::Worn(source, _) | Self::Saved(source, _) => source.clone(),
            Self::Original(ix, slim) => DEFAULT_SKINS[*ix].url(*slim),
        }
    }

    fn slim(&self) -> bool {
        match self {
            Self::Worn(_, slim) | Self::Saved(_, slim) | Self::Original(_, slim) => *slim,
        }
    }
}

/// The best known characters first.
const ORIGINALS: [usize; 9] = [6, 0, 1, 2, 3, 4, 5, 7, 8];

/// Everything the large preview depends on.
#[derive(Debug, Clone, PartialEq)]
struct PreviewKey {
    look: Look,
    cape: Option<String>,
    angle: f32,
    walk_step: i32,
}

pub struct SkinsPage {
    shell: Entity<XcVoxelShell>,
    /// Account the profile belongs to.
    account: Option<String>,
    saved: Vec<SavedSkin>,
    profile: Option<AppResult<PlayerProfile>>,
    selected: Option<Look>,
    /// Address of the cape in the preview.
    cape: Option<String>,
    /// Pixels of skins and capes by address or file name.
    textures: HashMap<String, Arc<RgbaImage>>,
    requested: HashSet<String>,
    thumbnails: HashMap<Look, Arc<RenderImage>>,
    preview: Option<(PreviewKey, Arc<RenderImage>)>,
    angle: f32,
    walk_phase: f32,
    animating: bool,
    animation_task: Option<Task<()>>,
    /// Position of the mouse while the player is turned.
    drag: Option<Pixels>,
    saving: bool,
    importing: bool,
    profile_task: Option<Task<()>>,
}

/// The outside of a cape.
fn cape_front(cape: &RgbaImage) -> RgbaImage {
    let detail = (cape.width() / 64).max(1);
    let cut = image::imageops::crop_imm(cape, detail, detail, 10 * detail, 16 * detail).to_image();
    image::imageops::resize(&cut, 80, 128, image::imageops::FilterType::Nearest)
}

impl SkinsPage {
    pub fn new(shell: Entity<XcVoxelShell>, cx: &mut Context<Self>) -> Self {
        let saved = backend::launcher(cx).saved_skins();
        let mut page = Self {
            shell,
            account: None,
            saved,
            profile: None,
            selected: None,
            cape: None,
            textures: HashMap::new(),
            requested: HashSet::new(),
            thumbnails: HashMap::new(),
            preview: None,
            angle: START_ANGLE,
            walk_phase: 0.0,
            animating: false,
            animation_task: None,
            drag: None,
            saving: false,
            importing: false,
            profile_task: None,
        };
        page.load_profile(cx);
        page
    }

    // ---- Data -------------------------------------------------------------------------------

    fn active_account(&self, cx: &gpui_kit::App) -> Option<String> {
        self.shell.read(cx).state.active_account().map(|account| account.id.clone())
    }

    fn load_profile(&mut self, cx: &mut Context<Self>) {
        self.account = self.active_account(cx);
        self.profile = None;
        self.selected = Some(self.given_look(cx));
        self.cape = None;
        self.profile_task = None;
        if self.account.is_none() {
            return;
        }
        let launcher = backend::launcher(cx);
        self.profile_task = Some(backend::run(
            cx,
            async move { launcher.player_profile().await },
            |this, profile, _| {
                if let Ok(profile) = &profile {
                    this.show_worn(profile);
                }
                this.profile = Some(profile);
            },
        ));
    }

    /// What the game gives to a player who has no skin.
    fn given_look(&self, cx: &gpui_kit::App) -> Look {
        let account = self.shell.read(cx).state.active_account();
        let (ix, slim) = account
            .and_then(|account| account.uuid.parse().ok())
            .map_or((ORIGINALS[0], false), default_skin);
        Look::Original(ix, slim)
    }

    /// What other players see, unless the profile still loads.
    fn current_look(&self, cx: &gpui_kit::App) -> Option<Look> {
        match &self.profile {
            Some(Ok(profile)) => Some(worn(profile).unwrap_or_else(|| self.given_look(cx))),
            Some(Err(_)) => None,
            None => self.account.is_none().then(|| self.given_look(cx)),
        }
    }

    fn show_worn(&mut self, profile: &PlayerProfile) {
        self.cape = profile.active_cape().map(|cape| cape.url.clone());
        if let Some(worn) = worn(profile) {
            self.selected = Some(worn);
        }
    }

    /// Pixels of a texture; loads them if they are not there yet.
    fn texture(&mut self, key: &str, cx: &mut Context<Self>) -> Option<Arc<RgbaImage>> {
        if let Some(texture) = self.textures.get(key) {
            return Some(texture.clone());
        }
        if self.requested.insert(key.to_string()) {
            let (launcher, key) = (backend::launcher(cx), key.to_string());
            let name = key.clone();
            let work = async move {
                let texture = launcher.texture(&key).await;
                if texture.is_err() {
                    tokio::time::sleep(TRY_AGAIN).await;
                }
                texture
            };
            backend::run(cx, work, move |this: &mut Self, texture, _| match texture {
                Ok(texture) => {
                    this.textures.insert(name, Arc::new(texture));
                }
                // The page is drawn now and asks for it again.
                Err(_) => {
                    this.requested.remove(&name);
                }
            })
            .detach();
        }
        None
    }

    fn thumbnail(&mut self, look: &Look, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if let Some(picture) = self.thumbnails.get(look) {
            return Some(picture.clone());
        }
        let skin = self.texture(&look.texture(), cx)?;
        let picture = render_player(&skin, None, look.slim(), START_ANGLE, THUMBNAIL);
        let picture = to_picture(picture);
        self.thumbnails.insert(look.clone(), picture.clone());
        Some(picture)
    }

    fn update_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.animating && self.shell.read(cx).state.config.motion == Motion::None {
            self.stop_animation();
        }
        let Some(look) = self.selected.clone() else {
            return;
        };
        let Some(skin) = self.texture(&look.texture(), cx) else {
            return;
        };
        let cape = self.cape.clone().and_then(|url| self.texture(&url, cx));
        let shown_cape = self.cape.clone().filter(|_| cape.is_some());
        let walk_step = (self.walk_phase * 20.0).round() as i32;
        let key = PreviewKey { look, cape: shown_cape, angle: self.angle, walk_step };
        if self.preview.as_ref().is_some_and(|(shown, _)| *shown == key) {
            return;
        }
        let picture = render_player_posed(
            &skin,
            cape.as_deref(),
            key.look.slim(),
            self.angle,
            self.walk_phase,
            PREVIEW,
        );
        if let Some((_, old)) = self.preview.replace((key, to_picture(picture))) {
            // Turning the player creates many pictures, so free the old ones right away.
            let _ = window.drop_image(old);
        }
    }

    fn stop_animation(&mut self) {
        self.animating = false;
        self.walk_phase = 0.0;
        self.animation_task = None;
    }

    fn toggle_animation(&mut self, cx: &mut Context<Self>) {
        if self.animating {
            self.stop_animation();
            cx.notify();
            return;
        }
        if self.shell.read(cx).state.config.motion == Motion::None {
            return;
        }
        self.animating = true;
        self.animation_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(40)).await;
                let keep = this.update(cx, |this, cx| {
                    let state = &this.shell.read(cx).state;
                    let is_shown = *state.page() == Page::Skins;
                    if !this.animating || !is_shown || state.config.motion == Motion::None {
                        this.stop_animation();
                        return false;
                    }
                    this.walk_phase = (this.walk_phase + 0.16) % std::f32::consts::TAU;
                    if this.drag.is_none() {
                        this.angle = (this.angle + 0.014) % std::f32::consts::TAU;
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true)) {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn import_by_name_or_url(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let prompt = Prompt {
            title: state.t("skins.import_title"),
            explanation: Some(state.t("skins.import_hint")),
            placeholder: state.t("skins.import_placeholder"),
            confirm: state.t("library.import"),
            ..Prompt::default()
        };
        let this = cx.entity();
        prompt::open(
            &self.shell,
            prompt,
            move |value, _, cx| {
                let query = value.trim().to_string();
                this.update(cx, |this, cx| this.run_import(query, cx));
                Ok(())
            },
            window,
            cx,
        );
    }

    fn run_import(&mut self, query: String, cx: &mut Context<Self>) {
        if self.importing || query.is_empty() {
            return;
        }
        self.importing = true;
        let launcher = backend::launcher(cx);
        backend::run(
            cx,
            async move { launcher.import_skin_from_input(&query).await },
            |this, result, cx| {
                this.importing = false;
                match result {
                    Ok(skin) => {
                        this.saved = backend::launcher(cx).saved_skins();
                        this.selected = Some(Look::Saved(skin.file, skin.slim));
                        this.shell.update(cx, |shell, cx| {
                            let msg = shell.state.tf("skins.imported", &[("name", &skin.name)]);
                            shell.state.notify(NoticeKind::Success, msg, None);
                            cx.notify();
                        });
                    }
                    Err(err) => this.shell.update(cx, |shell, cx| {
                        shell.state.notify_error("skins.import_failed", &err);
                        cx.notify();
                    }),
                }
            },
        )
        .detach();
        cx.notify();
    }

    // ---- Actions ----------------------------------------------------------------------------

    fn report(&self, result: AppResult<()>, cx: &mut Context<Self>) {
        self.shell.update(cx, |shell, cx| {
            shell.state.check(result);
            cx.notify();
        });
    }

    fn reload_saved(&mut self, cx: &mut Context<Self>) {
        self.saved = backend::launcher(cx).saved_skins();
        cx.notify();
    }

    fn add_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        for file in files {
            match launcher.add_skin_file(&file) {
                Ok(skin) => self.selected = Some(Look::Saved(skin.file, skin.slim)),
                Err(err) => self.report(Err(err), cx),
            }
        }
        self.reload_saved(cx);
    }

    /// Keep the skin the account wears in the library.
    fn keep_worn(&mut self, url: String, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        let name = match &self.profile {
            Some(Ok(profile)) => profile.name.clone(),
            _ => String::new(),
        };
        let work = async move { launcher.keep_skin(&name, &url).await };
        backend::run(cx, work, |this: &mut Self, result, cx| {
            this.report(result.map(drop), cx);
            this.reload_saved(cx);
        })
        .detach();
    }

    fn set_slim(&mut self, slim: bool, cx: &mut Context<Self>) {
        let file = match &self.selected {
            Some(Look::Saved(file, _)) => file.clone(),
            Some(Look::Original(ix, _)) => {
                self.selected = Some(Look::Original(*ix, slim));
                cx.notify();
                return;
            }
            _ => return,
        };
        let Some(skin) = self.saved.iter().find(|skin| skin.file == file) else {
            return;
        };
        let result = backend::launcher(cx).update_skin(&SavedSkin { slim, ..skin.clone() });
        self.report(result, cx);
        self.selected = Some(Look::Saved(file, slim));
        self.reload_saved(cx);
    }

    fn rename(&self, skin: SavedSkin, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let prompt = Prompt {
            title: state.t("skins.rename"),
            placeholder: state.t("create.name"),
            value: skin.name.clone().into(),
            confirm: state.t("action.rename"),
            ..Prompt::default()
        };
        let this = cx.entity();
        let submit = move |name: &str, _: &mut Window, cx: &mut gpui_kit::App| {
            let renamed = SavedSkin { name: name.to_string(), ..skin.clone() };
            let result = backend::launcher(cx).update_skin(&renamed);
            this.update(cx, |this, cx| this.reload_saved(cx));
            result.map_err(|err| err.to_string().into())
        };
        prompt::open(&self.shell, prompt, submit, window, cx);
    }

    fn delete(&self, skin: SavedSkin, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let title = state.tf("skins.delete_title", &[("name", &skin.name)]);
        let (body, ok, cancel) =
            (state.t("skins.delete_body"), state.t("action.delete"), state.t("action.cancel"));
        let this = cx.entity();
        let start = move |_: &mut Window, cx: &mut gpui_kit::App| {
            let result = backend::launcher(cx).delete_skin(&skin);
            this.update(cx, |this, cx| {
                this.report(result, cx);
                this.saved = backend::launcher(cx).saved_skins();
                if this.selected.as_ref().is_some_and(|look| look.texture() == skin.file) {
                    let current = this.current_look(cx);
                    this.selected = Some(current.unwrap_or_else(|| this.given_look(cx)));
                    this.preview = None;
                }
                cx.notify();
            });
        };
        confirm(title, body, ok, cancel, start, window, cx);
    }

    /// Whether the preview shows something the account does not wear yet, as `(skin, cape)`.
    fn changes(&self) -> (bool, bool) {
        let Some(Ok(profile)) = &self.profile else {
            return (false, false);
        };
        let cape = profile.active_cape().map(|cape| cape.url.clone());
        let new_skin = match &self.selected {
            Some(Look::Saved(..)) => true,
            Some(original @ Look::Original(..)) => worn(profile).as_ref() != Some(original),
            Some(Look::Worn(..)) | None => false,
        };
        (new_skin, cape != self.cape)
    }

    fn wear(&mut self, cx: &mut Context<Self>) {
        let (new_skin, new_cape) = self.changes();
        let skin = self.selected.clone().filter(|_| new_skin);
        let saved = self.saved.clone();
        let cape = match (&self.profile, &self.cape) {
            (Some(Ok(profile)), Some(url)) => {
                profile.capes.iter().find(|cape| cape.url == *url).map(|cape| cape.id.clone())
            }
            _ => None,
        };
        let launcher = backend::launcher(cx);
        let work = async move {
            let mut profile = None;
            match skin {
                Some(Look::Saved(file, _)) => {
                    if let Some(skin) = saved.iter().find(|skin| skin.file == file) {
                        profile = Some(launcher.wear_skin(skin).await?);
                    }
                }
                Some(Look::Original(ix, slim)) => {
                    let skin = &DEFAULT_SKINS[ix];
                    profile = Some(launcher.wear_default_skin(skin, slim).await?);
                }
                Some(Look::Worn(..)) | None => {}
            }
            if new_cape {
                profile = Some(launcher.wear_cape(cape.as_deref()).await?);
            }
            AppResult::Ok(profile)
        };
        self.saving = true;
        backend::run(cx, work, |this: &mut Self, result, cx| {
            this.saving = false;
            match result {
                Ok(Some(profile)) => {
                    this.show_worn(&profile);
                    this.profile = Some(Ok(profile));
                    this.shell.update(cx, |shell, cx| {
                        let title = shell.state.t("skins.changed");
                        shell.state.notify(NoticeKind::Success, title, None);
                        shell.accounts_changed(cx);
                    });
                }
                Ok(None) => {}
                Err(err) => this.report(Err(err), cx),
            }
        })
        .detach();
        cx.notify();
    }

    // ---- Interface --------------------------------------------------------------------------

    fn preview_panel(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let picture = self.preview.as_ref().map(|(_, picture)| {
            img(picture.clone()).h(u(PREVIEW.1 as f32 / 2.0)).w(u(PREVIEW.0 as f32 / 2.0))
        });
        let arms = match &self.selected {
            Some(Look::Saved(_, slim) | Look::Original(_, slim)) => {
                let this = cx.entity();
                let options = [state.t("skins.arms_wide"), state.t("skins.arms_slim")];
                let selected = Some(usize::from(*slim));
                let arms = segmented("arms", options, selected, p, move |ix, _, cx| {
                    this.update(cx, |this, cx| this.set_slim(*ix == 1, cx));
                });
                arms.into_any_element()
            }
            Some(Look::Worn(url, _)) => {
                let url = url.clone();
                button("keep-skin")
                    .ghost()
                    .icon(small_icon(IconName::Save))
                    .label(state.t("skins.keep"))
                    .on_click(cx.listener(move |this, _, _, cx| this.keep_worn(url.clone(), cx)))
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        let changed = self.changes();
        let wear = matches!(self.profile, Some(Ok(_))).then(|| {
            button("wear")
                .primary()
                .label(state.t("skins.wear"))
                .needs_internet(state)
                .loading(self.saving)
                .disabled(self.saving || changed == (false, false))
                .on_click(cx.listener(|this, _, _, cx| this.wear(cx)))
        });
        let animate_toggle = (state.config.motion != Motion::None).then(|| {
            let (icon, key) = if self.animating {
                (IconName::Pause, "skins.animate_stop")
            } else {
                (IconName::Play, "skins.animate_play")
            };
            button("animate-skin")
                .small()
                .ghost()
                .icon(small_icon(icon))
                .label(state.t(key))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_animation(cx)))
        });
        v_flex()
            .flex_none()
            .w(u(300.0))
            .items_center()
            .gap(u(14.0))
            .p(u(20.0))
            .rounded(p.radius_lg)
            .bg(p.bg_surface)
            .child(
                div()
                    .id("turn-player")
                    .flex()
                    .justify_center()
                    .h(u(PREVIEW.1 as f32 / 2.0))
                    .w_full()
                    .cursor_grab()
                    .children(picture)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, _| {
                            this.drag = Some(event.position.x);
                        }),
                    ),
            )
            .child(
                h_flex()
                    .gap(u(10.0))
                    .child(hint(state.t("skins.turn"), p))
                    .children(animate_toggle),
            )
            .child(arms)
            .children(wear)
            .into_any_element()
    }

    fn skin_tile(
        &mut self,
        id: (&'static str, usize),
        look: Look,
        name: SharedString,
        is_current: bool,
        skin: Option<SavedSkin>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picture = self.thumbnail(&look, cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let menu = skin.map(|skin| self.skin_menu(skin, state, cx));
        let more = menu
            .as_ref()
            .map(|menu| menu.behind(more_button(("skin-menu", id.1), state), Anchor::TopRight));
        let selected = self.selected.as_ref() == Some(&look);
        let tile = tile(id, name.clone(), selected, p)
            .h(u(206.0))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .children(picture.map(|picture| img(picture).h(u(150.0)).w(u(100.0)))),
            )
            .child(
                h_flex()
                    .h(u(36.0))
                    .px(u(12.0))
                    .gap(u(4.0))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(is_current, |el| {
                        el.child(badge(state.t("accounts.active"), p.accent_aqua))
                    })
                    .children(more),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = Some(look.clone());
                cx.notify();
            }));
        match menu {
            Some(menu) => menu.on(tile).into_any_element(),
            None => tile.into_any_element(),
        }
    }

    /// The characters that come with Minecraft.
    fn original_tiles(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let current = self.current_look(cx);
        let shown = |look: &Option<Look>, ix: usize| match look {
            Some(Look::Original(shown, slim)) if *shown == ix => Some(*slim),
            _ => None,
        };
        ORIGINALS
            .into_iter()
            .map(|ix| {
                let worn = shown(&current, ix);
                // The tile follows the switch for the arms.
                let slim = shown(&self.selected, ix).or(worn).unwrap_or(DEFAULT_SKINS[ix].slim);
                let look = Look::Original(ix, slim);
                let name = DEFAULT_SKINS[ix].name.into();
                self.skin_tile(("original", ix), look, name, worn.is_some(), None, cx)
            })
            .collect()
    }

    /// The user's own skins.
    fn skin_tiles(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut tiles = Vec::new();
        if let Some(look @ Look::Worn(..)) = self.current_look(cx) {
            let name = self.shell.read(cx).state.t("skins.worn");
            tiles.push(self.skin_tile(("worn", 0), look, name, true, None, cx));
        }
        for (ix, skin) in self.saved.clone().into_iter().enumerate() {
            let look = Look::Saved(skin.file.clone(), skin.slim);
            let name = skin.name.clone().into();
            tiles.push(self.skin_tile(("skin", ix), look, name, false, Some(skin), cx));
        }
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let label = state.t("skins.add");
        let this = cx.entity();
        tiles.push(
            tile("add-skin", label.clone(), false, p)
                .h(u(206.0))
                .items_center()
                .justify_center()
                .gap(u(8.0))
                .text_color(p.text_secondary)
                .child(small_icon(IconName::Plus))
                .child(label)
                .on_click(move |_, window, cx| {
                    let this = this.clone();
                    pick_files(true, window, cx, move |files, _, cx| {
                        this.update(cx, |this, cx| this.add_files(files, cx));
                    });
                })
                .into_any_element(),
        );
        tiles
    }

    fn skin_menu(&self, skin: SavedSkin, state: &LauncherState, cx: &Context<Self>) -> Menu {
        let this = cx.entity();
        let (rename, delete) = (state.t("action.rename"), state.t("action.delete"));
        let p = state.palette;
        Menu::new(move |menu, _, _| {
            let entry =
                |label: &SharedString, icon| MenuItem::new(label.clone()).icon(small_icon(icon));
            let run = |action: fn(&Self, SavedSkin, &mut Window, &mut Context<Self>)| {
                let (this, skin) = (this.clone(), skin.clone());
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
                    this.update(cx, |this, cx| action(this, skin.clone(), window, cx));
                }
            };
            menu.item(entry(&rename, IconName::Pencil).on_click(run(Self::rename)))
                .item(entry(&delete, IconName::Trash).danger(p).on_click(run(Self::delete)))
        })
    }

    fn cape_tiles(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let capes = match &self.profile {
            Some(Ok(profile)) => profile.capes.clone(),
            _ => Vec::new(),
        };
        if capes.is_empty() {
            return Vec::new();
        }
        let mut tiles = Vec::new();
        for (ix, cape) in std::iter::once(None).chain(capes.into_iter().map(Some)).enumerate() {
            let url = cape.as_ref().map(|cape| cape.url.clone());
            let picture = url.as_ref().and_then(|url| self.cape_picture(url, cx));
            let state = &self.shell.read(cx).state;
            let p = state.palette;
            let name = match cape {
                Some(cape) => SharedString::from(cape.alias),
                None => state.t("skins.no_cape"),
            };
            tiles.push(
                tile(("cape", ix), name.clone(), self.cape == url, p)
                    .h(u(134.0))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .children(picture.map(|picture| img(picture).h(u(80.0)).w(u(50.0)))),
                    )
                    .child(div().h(u(32.0)).px(u(12.0)).truncate().text_center().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cape.clone_from(&url);
                        // Capes are only visible from behind.
                        this.angle = std::f32::consts::PI - START_ANGLE;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        tiles
    }

    fn cape_picture(&mut self, url: &str, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        // Capes share the cache of the skins; the arms do not matter for them.
        let key = Look::Worn(format!("cape:{url}"), false);
        if let Some(picture) = self.thumbnails.get(&key) {
            return Some(picture.clone());
        }
        let picture = to_picture(cape_front(&*self.texture(url, cx)?));
        self.thumbnails.insert(key, picture.clone());
        Some(picture)
    }

    fn account_notice(&self, state: &LauncherState, cx: &Context<Self>) -> Option<Div> {
        let p = state.palette;
        let shell = self.shell.clone();
        let manage =
            button("skins-sign-in").label(state.t("accounts.manage")).on_click(move |_, _, cx| {
                shell.update(cx, |shell, cx| {
                    shell.open_page(Page::Settings(SettingsSection::Accounts), cx)
                });
            });
        if let Some(Err(err)) = &self.profile {
            let error = hint(state.explain(err), p);
            let text = v_flex().child(state.t("skins.profile_failed")).child(error);
            let retry = button("retry")
                .label(state.t("action.retry"))
                .on_click(cx.listener(|this, _, _, cx| this.load_profile(cx)));
            let must_sign_in = matches!(err, AppError::Auth(AuthError::ReauthRequired));
            let actions = h_flex()
                .gap(u(8.0))
                .children(must_sign_in.then_some(manage))
                .child(retry)
                .into_any_element();
            return Some(notice_box(IconName::CircleAlert, p.status_warn, text, Some(actions), p));
        }
        if self.account.is_some() {
            return None;
        }
        let text = state.t("skins.account_needed");
        let manage = Some(manage.into_any_element());
        Some(notice_box(IconName::Info, p.accent_aqua, text, manage, p))
    }
}

/// The skin of the account, if it has one.
fn worn(profile: &PlayerProfile) -> Option<Look> {
    let skin = profile.active_skin()?;
    let slim = skin.variant.eq_ignore_ascii_case("slim");
    Some(match DefaultSkin::find(&skin.url) {
        Some((ix, _)) => Look::Original(ix, slim),
        None => Look::Worn(skin.url.clone(), slim),
    })
}

fn tile(
    id: impl Into<gpui_kit::ElementId>,
    label: SharedString,
    selected: bool,
    p: XcPalette,
) -> Pressable {
    pressable(id, label, p)
        .flex()
        .flex_col()
        .flex_none()
        .w(u(198.0))
        .rounded(p.radius_md)
        .bg(p.bg_surface)
        .when(selected, |el| el.border_color(p.accent_aqua))
        .hover_unless(selected, move |s| s.bg(p.bg_elevated))
}

impl Render for SkinsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.account != self.active_account(cx) {
            self.load_profile(cx);
        }
        self.update_preview(window, cx);
        let (skins, capes) = (self.skin_tiles(cx), self.cape_tiles(cx));
        let originals = self.original_tiles(cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let preview = self.preview_panel(state, cx);
        let grid = |tiles: Vec<AnyElement>| div().flex().flex_wrap().gap(u(12.0)).children(tiles);
        v_flex()
            .id("skins")
            .size_full()
            .overflow_y_scrollbar()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent_aqua_soft))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                this.add_files(dropped.paths().to_vec(), cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                match this.drag.filter(|_| event.dragging()) {
                    Some(from) => {
                        this.angle += f32::from(event.position.x - from) * 0.012;
                        this.drag = Some(event.position.x);
                        cx.notify();
                    }
                    None => this.drag = None,
                }
            }))
            .child(
                v_flex()
                    .px(u(28.0))
                    .pt(u(24.0))
                    .pb(u(28.0))
                    .gap(u(18.0))
                    .child(page_title(state.t("nav.skins"), p))
                    .children(self.account_notice(state, cx))
                    .child(
                        div().flex().items_start().gap(u(24.0)).child(preview).child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(u(12.0))
                                .child(
                                    h_flex()
                                        .justify_between()
                                        .gap(u(12.0))
                                        .child(section_title(state.t("skins.library"), p))
                                        .child(
                                            button("import-skin-online")
                                                .small()
                                                .ghost()
                                                .icon(small_icon(IconName::UserPlus))
                                                .label(state.t("skins.import_online"))
                                                .needs_internet(state)
                                                .loading(self.importing)
                                                .disabled(self.importing)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.import_by_name_or_url(window, cx);
                                                })),
                                        ),
                                )
                                .child(grid(skins))
                                .child(section_title(state.t("skins.originals"), p).pt(u(10.0)))
                                .child(grid(originals))
                                .when(!capes.is_empty(), |el| {
                                    el.child(section_title(state.t("skins.capes"), p).pt(u(10.0)))
                                        .child(grid(capes))
                                }),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capes_show_their_outside() {
        let mut cape = RgbaImage::new(64, 32);
        for (x, y) in (1..11).flat_map(|x| (1..17).map(move |y| (x, y))) {
            cape.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
        }
        let front = cape_front(&cape);
        assert_eq!(front.dimensions(), (80, 128));
        assert!(front.pixels().all(|pixel| pixel.0 == [255, 0, 0, 255]));
    }
}
