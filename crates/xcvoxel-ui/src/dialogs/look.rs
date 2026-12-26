//! How an instance looks: its icon, what is behind it and the top of its page.

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FontWeight, RenderImage, Rgba, ScrollStrategy,
    SharedString, Subscription, Task, UniformListScrollHandle, Window, div, img, px, uniform_list,
};
use xcvoxel_app::{AppError, AppResult};
use xcvoxel_core::{InstanceRecord, LoaderKind};

use super::{form_body, pick_files};
use crate::assets::{backdrop, instance_icon, reload_pictures};
use crate::backend::{self, ProgressSender};
use crate::components::{
    HoverUnless as _, ListScroll as _, appear_late, banner, button, empty_state, hint, icon_plate,
    pressable, progress_bar, segmented, small_icon, u,
};
use crate::plates::Backdrop;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::theme_bridge::{XcPalette, parse_hsla};
use crate::web_image::to_picture;

const WIDTH: f32 = 720.0;
const COLUMNS: usize = 12;
const TILE: f32 = 54.0;
/// Pixels per side of pictures the user adds, for icons and for banners.
const ICON_SIZE: u32 = 256;
const BANNER_SIZE: u32 = 1600;

const LOGOS: [LoaderKind; 5] = [
    LoaderKind::Fabric,
    LoaderKind::NeoForge,
    LoaderKind::Forge,
    LoaderKind::Quilt,
    LoaderKind::LiteLoader,
];
const COLORS: [&str; 8] =
    ["#189cc4", "#4c7cce", "#8a52cc", "#d0508c", "#d64434", "#e88a30", "#e2b93a", "#55a648"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub icon: String,
    pub plate: String,
    pub banner: String,
}

impl From<&InstanceRecord> for Look {
    fn from(inst: &InstanceRecord) -> Self {
        Self { icon: inst.icon_key.clone(), plate: inst.plate.clone(), banner: inst.banner.clone() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Icon,
    Plate,
    Banner,
}

const PARTS: [(Part, &str); 3] =
    [(Part::Icon, "look.icon"), (Part::Plate, "look.plate"), (Part::Banner, "look.banner")];

/// A picture of the game, ready to be drawn.
struct Picture {
    key: String,
    name: SharedString,
    image: Arc<RenderImage>,
}

type OnChange = Rc<dyn Fn(&Look, &mut App)>;

struct LookPicker {
    shell: Entity<XcVoxelShell>,
    /// Name and version below it, for the preview.
    title: [SharedString; 2],
    look: Look,
    /// Only the icon can be chosen, because the instance does not exist yet.
    icon_only: bool,
    part: Part,
    own: Vec<String>,
    pictures: Option<AppResult<Vec<Picture>>>,
    progress: Option<f32>,
    search: Entity<InputState>,
    color: Entity<ColorPickerState>,
    scroll: UniformListScrollHandle,
    on_change: OnChange,
    loading: Task<()>,
    _subscriptions: [Subscription; 3],
}

/// Change the look of an instance.
pub fn open(shell: &Entity<XcVoxelShell>, id: &str, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id) else {
        return;
    };
    let look = Look::from(inst);
    let title = [
        inst.name.clone().into(),
        crate::views::library::version_label(inst.loader, &inst.mc_version),
    ];
    let (for_change, id) = (shell.clone(), id.to_string());
    let save = move |look: &Look, cx: &mut App| {
        for_change.update(cx, |shell, cx| {
            shell.state.edit_instance(&id, |inst| {
                inst.icon_key.clone_from(&look.icon);
                inst.plate.clone_from(&look.plate);
                inst.banner.clone_from(&look.banner);
            });
            cx.notify();
        });
    };
    show(shell, title, look, false, Rc::new(save), window, cx);
}

/// Choose the icon of an instance that is about to be created.
pub fn open_for_new(
    shell: &Entity<XcVoxelShell>,
    icon: String,
    on_pick: impl Fn(String, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let look = Look { icon, plate: String::new(), banner: String::new() };
    let title = [shell.read(cx).state.t("create.title"), "".into()];
    let on_change = move |look: &Look, cx: &mut App| on_pick(look.icon.clone(), cx);
    show(shell, title, look, true, Rc::new(on_change), window, cx);
}

fn show(
    shell: &Entity<XcVoxelShell>,
    title: [SharedString; 2],
    look: Look,
    icon_only: bool,
    on_change: OnChange,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let (dialog_title, placeholder) = (state.t("look.title"), state.t("look.search"));
    let shell = shell.clone();
    let view = cx.new(|cx| {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let color = cx.new(|cx| ColorPickerState::new(window, cx));
        let _subscriptions = [
            cx.subscribe(&search, |this: &mut LookPicker, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                }
            }),
            cx.subscribe(&color, |this: &mut LookPicker, _, event, cx| {
                let ColorPickerEvent::Change(Some(color)) = event else {
                    return;
                };
                let Rgba { r, g, b, .. } = Rgba::from(*color);
                let [r, g, b] = [r, g, b].map(|part| (part * 255.0).round() as u8);
                this.set(format!("#{r:02x}{g:02x}{b:02x}"), cx);
            }),
            cx.on_release(|this: &mut LookPicker, cx| {
                for picture in this.pictures.iter().flatten().flatten() {
                    cx.drop_image(picture.image.clone(), None);
                }
            }),
        ];
        let mut picker = LookPicker {
            shell,
            title,
            look,
            icon_only,
            part: Part::Icon,
            own: backend::launcher(cx).own_pictures(),
            pictures: None,
            progress: None,
            search,
            color,
            scroll: UniformListScrollHandle::new(),
            on_change,
            loading: Task::ready(()),
            _subscriptions,
        };
        picker.load(cx);
        picker
    });
    window.open_dialog(cx, move |dialog, window, _| {
        // The pictures of a line do not get narrower.
        let width = u(WIDTH).to_pixels(window.rem_size());
        dialog.title(dialog_title.clone()).w(width).child(view.clone())
    });
}

impl LookPicker {
    fn load(&mut self, cx: &mut Context<Self>) {
        self.pictures = None;
        let launcher = backend::launcher(cx);
        let (progress, mut updates) = ProgressSender::new();
        let work = async move {
            let pictures = launcher.game_pictures(progress.callback()).await?;
            let drawn = launcher.draw_missing_pictures();
            let convert = |picture: xcvoxel_app::GamePicture| Picture {
                key: picture.key,
                name: picture.name.into(),
                image: to_picture(picture.picture),
            };
            Ok((pictures.into_iter().map(convert).collect(), drawn))
        };
        self.loading = backend::run(cx, work, |this, loaded: AppResult<_>, cx| {
            this.pictures = Some(loaded.map(|(pictures, drawn)| {
                reload_pictures(&drawn, cx);
                pictures
            }));
        });
        cx.spawn(async move |this, cx| {
            while updates.changed().await.is_ok() {
                let state = updates.borrow_and_update().clone();
                let share = state.downloaded_bytes as f32 / state.total_bytes.max(1) as f32;
                let shown = this.update(cx, |this, cx| {
                    this.progress = Some(share * 100.0);
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn chosen(&self) -> &str {
        match self.part {
            Part::Icon => &self.look.icon,
            Part::Plate => &self.look.plate,
            Part::Banner => &self.look.banner,
        }
    }

    fn set(&mut self, key: String, cx: &mut Context<Self>) {
        match self.part {
            Part::Icon => self.look.icon = key,
            Part::Plate => self.look.plate = key,
            Part::Banner => self.look.banner = key,
        }
        (self.on_change)(&self.look, cx);
        cx.notify();
    }

    /// Take a picture of the game, which has to be saved first.
    fn take(&mut self, key: String, cx: &mut Context<Self>) {
        let for_saving = key.clone();
        let save = move |launcher: xcvoxel_app::Launcher| launcher.keep_game_picture(&for_saving);
        self.loading = backend::run_blocking(cx, save, |this, saved, cx| match saved {
            Ok(()) => {
                reload_pictures(std::slice::from_ref(&key), cx);
                this.set(key, cx);
            }
            Err(err) => this.report(&err, cx),
        });
    }

    fn report(&mut self, err: &AppError, cx: &mut Context<Self>) {
        self.shell.update(cx, |shell, cx| {
            shell.state.notify_error("look.unreadable", err);
            cx.notify();
        });
    }

    /// Add a picture from the user's disk.
    fn add_own(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let size = if self.part == Part::Banner { BANNER_SIZE } else { ICON_SIZE };
        pick_files(false, window, cx, move |mut paths, _, cx| {
            let Some(path) = paths.pop() else {
                return;
            };
            let key = std::fs::read(&path)
                .map_err(|source| AppError::Io { path, source })
                .and_then(|bytes| backend::launcher(cx).add_picture(&bytes, size));
            this.update(cx, |this, cx| match key {
                Ok(key) => {
                    if !this.own.contains(&key) {
                        this.own.push(key.clone());
                    }
                    this.set(key, cx);
                }
                Err(err) => this.report(&err, cx),
            });
        });
    }

    // ---- Interface --------------------------------------------------------------------------

    fn tile(&self, id: SharedString, name: SharedString, key: &str, p: XcPalette) -> Tile {
        let chosen = self.chosen() == key;
        let label = name.clone();
        pressable(id, name, p)
            .aria_selected(chosen)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(u(TILE))
            .rounded(p.radius_md)
            .when(chosen, |el| el.border_color(p.accent_aqua).bg(p.accent_aqua_soft))
            .hover_unless(chosen, move |s| s.bg(p.bg_elevated))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
    }

    /// Choices that are always there, above the pictures of the game.
    fn special(&self, state: &LauncherState, cx: &Context<Self>) -> Div {
        let p = state.palette;
        let sample = || div().relative().size(u(42.0)).rounded(p.radius_sm).overflow_hidden();
        let mut tiles: Vec<Tile> = Vec::new();
        if self.part == Part::Icon {
            tiles.extend(LOGOS.map(|loader| {
                let key = loader.default_icon_key();
                self.tile(key.into(), loader.display_name().into(), key, p)
                    .child(instance_icon(key, u(38.0)))
                    .on_click(cx.listener(move |this, _, _, cx| this.set(key.into(), cx)))
            }));
        } else {
            for (key, name) in [("", "look.automatic"), ("none", "look.none")] {
                let none = Icon::new(IconName::Ban).size(u(20.0)).text_color(p.text_muted);
                let sample = match key {
                    "" => sample()
                        .child(backdrop(Backdrop::Plate, "", &self.look.icon, p.radius_sm))
                        .into_any_element(),
                    _ => none.into_any_element(),
                };
                let id = format!("fill-{key}").into();
                tiles.push(
                    self.tile(id, state.t(name), key, p)
                        .child(sample)
                        .on_click(cx.listener(move |this, _, _, cx| this.set(key.into(), cx))),
                );
            }
            tiles.extend(COLORS.map(|color| {
                self.tile(color.into(), color.into(), color, p)
                    .child(sample().bg(parse_hsla(color)))
                    .on_click(cx.listener(move |this, _, _, cx| this.set(color.into(), cx)))
            }));
        }
        for key in &self.own {
            let picked = key.clone();
            tiles.push(
                self.tile(key.clone().into(), state.t("look.own"), key, p)
                    .child(icon_plate(key, "none", 42.0, p))
                    .on_click(cx.listener(move |this, _, _, cx| this.set(picked.clone(), cx))),
            );
        }
        let add = self
            .tile("add".into(), state.t("look.own"), "add", p)
            .bg(p.bg_elevated)
            .child(Icon::new(IconName::ImagePlus).size(u(20.0)).text_color(p.text_secondary))
            .on_click(cx.listener(|this, _, window, cx| this.add_own(window, cx)));
        let any_color = (self.part != Part::Icon).then(|| {
            let label = state.t("look.color");
            h_flex().size(u(TILE)).justify_center().child(
                ColorPicker::new(&self.color)
                    .cursor_pointer()
                    .accessibility_label(label)
                    .icon(IconName::Pipette),
            )
        });
        h_flex().flex_wrap().gap(u(2.0)).children(tiles).children(any_color).child(add)
    }

    /// Pictures of the game that fit the open part and the search, as indices.
    fn matching(&self, cx: &App) -> Vec<usize> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let kind = if self.part == Part::Icon { "minecraft:" } else { "texture:" };
        let pictures = self.pictures.iter().flatten().flatten().enumerate();
        let fits = |picture: &Picture| {
            picture.key.strip_prefix(kind).is_some_and(|id| {
                query.is_empty()
                    || picture.name.to_lowercase().contains(&query)
                    || id.replace('_', " ").contains(&query)
            })
        };
        pictures.filter(|(_, picture)| fits(picture)).map(|(ix, _)| ix).collect()
    }

    fn pictures(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        match &self.pictures {
            None => {
                let loading = v_flex()
                    .size_full()
                    .justify_center()
                    .items_center()
                    .gap(u(14.0))
                    .child(hint(state.t("look.loading"), p))
                    .child(div().w(u(280.0)).child(progress_bar("pictures", self.progress)));
                return appear_late(loading).into_any_element();
            }
            Some(Err(_)) => {
                let retry = button("retry")
                    .label(state.t("action.retry"))
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx)));
                let (title, body) = (state.t("look.offline"), state.t("look.offline_body"));
                let retry = Some(retry.into_any_element());
                return empty_state(IconName::WifiOff, title, Some(body), retry, p)
                    .into_any_element();
            }
            Some(Ok(_)) => {}
        }
        let shown = self.matching(cx);
        if shown.is_empty() {
            let title = state.t("look.nothing");
            return empty_state(IconName::SearchX, title, None, None, p).into_any_element();
        }
        let rows = shown.len().div_ceil(COLUMNS);
        let draw = cx.processor(move |this, range: Range<usize>, _, cx| {
            let row = |row: usize| {
                let tiles = shown.iter().skip(row * COLUMNS).take(COLUMNS);
                h_flex()
                    .gap(u(2.0))
                    .pb(u(2.0))
                    .children(tiles.filter_map(|ix| this.picture(*ix, cx)))
            };
            range.map(row).collect::<Vec<_>>()
        });
        div()
            .relative()
            .size_full()
            .child(uniform_list("pictures", rows, draw).track_scroll(&self.scroll).size_full())
            .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical)
            .into_any_element()
    }

    fn picture(&self, ix: usize, cx: &Context<Self>) -> Option<Tile> {
        let picture = self.pictures.as_ref()?.as_ref().ok()?.get(ix)?;
        let p = self.shell.read(cx).state.palette;
        let key = picture.key.clone();
        Some(
            self.tile(key.clone().into(), picture.name.clone(), &key, p)
                .child(img(picture.image.clone()).size(u(40.0)).rounded(px(2.0)))
                .on_click(cx.listener(move |this, _, _, cx| this.take(key.clone(), cx))),
        )
    }
}

type Tile = crate::components::Pressable;

impl Render for LookPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let preview = div()
            .relative()
            .flex_none()
            .rounded(p.radius_md)
            .bg(p.bg_base)
            .overflow_hidden()
            .children(banner(&self.look.banner, &self.look.icon, p.bg_base, p.radius_md))
            .child(
                h_flex()
                    .relative()
                    .p(u(20.0))
                    .gap(u(18.0))
                    .child(icon_plate(&self.look.icon, &self.look.plate, 80.0, p))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(u(20.0))
                                    .line_height(u(28.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title[0].clone()),
                            )
                            .child(hint(self.title[1].clone(), p)),
                    ),
            );
        let selected = PARTS.iter().position(|(part, _)| *part == self.part);
        let this = cx.entity();
        let parts = segmented(
            "look-part",
            PARTS.map(|(_, label)| state.t(label)),
            selected,
            p,
            move |ix, _, cx| {
                this.update(cx, |this, cx| {
                    this.part = PARTS[*ix].0;
                    this.scroll = UniformListScrollHandle::new();
                    cx.notify();
                });
            },
        );
        let search = Input::new(&self.search)
            .prefix(small_icon(IconName::Search).text_color(p.text_muted))
            .cleanable(true);
        form_body()
            .gap(u(14.0))
            .child(preview)
            .child(
                h_flex()
                    .justify_between()
                    .gap(u(12.0))
                    .when(!self.icon_only, |row| row.child(parts))
                    .child(div().flex_1().max_w(u(280.0)).child(search)),
            )
            .child(self.special(state, cx))
            .child(div().h(u(284.0)).child(self.pictures(state, cx)))
    }
}
