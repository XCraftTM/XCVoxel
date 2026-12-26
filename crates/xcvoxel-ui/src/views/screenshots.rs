//! Screenshot gallery of an instance.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    VirtualListScrollHandle, WindowExt as _, h_flex, v_flex, v_virtual_list,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Entity, Image, ImageFormat, Rems,
    ScrollStrategy, SharedString, Subscription, Task, Window, div, point, px, size,
};
use xcvoxel_core::{
    InstanceOverview, Screenshot, ScreenshotGroups, ScreenshotOrder, ScreenshotsConfig, local_time,
    unix_now,
};
use xcvoxel_instance::screenshots;

use crate::backend;
use crate::components::{
    ListScroll as _, PAGE_PADDING, Pressable, button, checkbox, choice, cover, empty_state, hint,
    icon_button, page_width, pressable, reverse_button, section_title, small_icon, tiles_per_line,
    u,
};
use crate::dialogs::lightbox::{self, Picture};
use crate::dialogs::prompt::{self, Prompt};
use crate::dialogs::{confirm, pick_folder};
use crate::format;
use crate::shell::XcVoxelShell;
use crate::state::{FocusTarget, LauncherState, NoticeKind};
use crate::views::instance_actions::open_folder;
use crate::web_image::thumbnail;

/// Pictures always have the same size, in the shape of most screens. Wider windows show more of
/// them next to each other.
const TILE_WIDTH: f32 = 278.0;
const TILE_HEIGHT: f32 = 156.0;
pub const GAP: f32 = 14.0;
const HEADING_HEIGHT: f32 = 40.0;

const DAY: i64 = 24 * 60 * 60;
/// How many days back pictures are shown.
const PERIODS: [(Option<i64>, &str); 4] = [
    (None, "screenshots.any_time"),
    (Some(7), "screenshots.last_week"),
    (Some(30), "screenshots.last_month"),
    (Some(365), "screenshots.last_year"),
];
const GROUPS: [(ScreenshotGroups, &str); 4] = [
    (ScreenshotGroups::Day, "screenshots.by_day"),
    (ScreenshotGroups::Month, "screenshots.by_month"),
    (ScreenshotGroups::Year, "screenshots.by_year"),
    (ScreenshotGroups::None, "screenshots.no_groups"),
];
const ORDERS: [(ScreenshotOrder, &str); 3] = [
    (ScreenshotOrder::Taken, "screenshots.sort_taken"),
    (ScreenshotOrder::Name, "screenshots.sort_name"),
    (ScreenshotOrder::Size, "screenshots.sort_size"),
];
pub const MONTHS: [&str; 12] = [
    "month.january",
    "month.february",
    "month.march",
    "month.april",
    "month.may",
    "month.june",
    "month.july",
    "month.august",
    "month.september",
    "month.october",
    "month.november",
    "month.december",
];

/// How many pictures fit next to each other.
pub fn pictures_per_line(window: &Window) -> usize {
    tiles_per_line(page_width(window), TILE_WIDTH, GAP)
}

pub fn screenshot_tile(ix: usize, shot: &Screenshot, state: &LauncherState) -> Pressable {
    let p = state.palette;
    let (name, size) = (shot.name(), format::bytes(shot.size));
    let facts = format!("{name}\n{} · {size}", state.date_time(shot.taken_at));
    pressable(("screenshot", ix), name, p)
        .relative()
        .flex_none()
        .w(u(TILE_WIDTH))
        .h(u(TILE_HEIGHT))
        .rounded(p.radius_md)
        .overflow_hidden()
        .bg(p.bg_surface)
        .hover(move |s| s.border_color(p.border_strong))
        .tooltip(move |window, cx| Tooltip::new(facts.clone()).build(window, cx))
        .child(cover(thumbnail(shot.path.clone()), p.radius_md))
}

/// A line of the gallery.
enum Row {
    /// Name of a group and how many pictures are in it.
    Heading(SharedString, usize),
    Pictures(Range<usize>),
}

impl Row {
    fn height(&self) -> Rems {
        match self {
            Self::Heading(..) => u(HEADING_HEIGHT),
            Self::Pictures(_) => u(TILE_HEIGHT + GAP),
        }
    }
}

pub struct ScreenshotsTab {
    shell: Entity<XcVoxelShell>,
    id: String,
    seen: Option<u64>,
    files: Option<Vec<Screenshot>>,
    search: Entity<InputState>,
    /// Days back that are shown.
    period: Option<i64>,
    /// What is left of the files, in the order of the rows.
    shown: Vec<Screenshot>,
    rows: Vec<Row>,
    /// Pictures per row.
    columns: usize,
    selected: HashSet<PathBuf>,
    scroll: VirtualListScrollHandle,
    scan: Option<Task<()>>,
    _subscription: Subscription,
}

/// "Today", "23.12.2026", "December 2026" or "2026".
fn group_name(groups: ScreenshotGroups, at: i64, state: &LauncherState) -> Option<SharedString> {
    let day = |at| local_time(at, "%Y-%m-%d");
    let year = local_time(at, "%Y");
    Some(match groups {
        ScreenshotGroups::None => return None,
        ScreenshotGroups::Day if day(at) == day(unix_now()) => state.t("screenshots.today"),
        ScreenshotGroups::Day if day(at) == day(unix_now() - DAY) => {
            state.t("screenshots.yesterday")
        }
        ScreenshotGroups::Day => state.date(at),
        ScreenshotGroups::Month => {
            let month = local_time(at, "%m").parse::<usize>().ok()?;
            format!("{} {year}", state.t(MONTHS.get(month - 1)?)).into()
        }
        ScreenshotGroups::Year => year.into(),
    })
}

impl ScreenshotsTab {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = shell.read(cx).state.t("screenshots.search");
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let _subscription = cx.subscribe(&search, |this: &mut Self, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.start_over(cx);
            }
        });
        Self {
            shell,
            id,
            seen: None,
            files: None,
            search,
            period: None,
            shown: Vec::new(),
            rows: Vec::new(),
            columns: 1,
            selected: HashSet::new(),
            scroll: VirtualListScrollHandle::new(),
            scan: None,
            _subscription,
        }
    }

    /// Work out what the rows show.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let wanted = state.config.screenshots;
        let text = self.search.read(cx).value();
        let since = self.period.map_or(i64::MIN, |days| unix_now() - days * DAY);
        let files = self.files.as_deref().unwrap_or_default();
        let groups = screenshots::arrange(files, wanted, text.trim(), since);
        (self.shown, self.rows) = (Vec::new(), Vec::new());
        for group in groups {
            let name = group_name(wanted.groups, group[0].taken_at, state);
            self.rows.extend(name.map(|name| Row::Heading(name, group.len())));
            let (first, end) = (self.shown.len(), self.shown.len() + group.len());
            let lines = (first..end).step_by(self.columns);
            self.rows.extend(lines.map(|ix| Row::Pictures(ix..end.min(ix + self.columns))));
            self.shown.extend(group);
        }
        cx.notify();
    }

    /// Follow the width of the window, and stay at the same pictures.
    fn fit(&mut self, window: &Window, cx: &mut Context<Self>) {
        let columns = pictures_per_line(window);
        if std::mem::replace(&mut self.columns, columns) == columns {
            return;
        }
        let height = |row: &Row| row.height().to_pixels(window.rem_size());
        let mut above = -self.scroll.offset().y;
        let mut rows = self.rows.iter().skip_while(|row| {
            above -= height(row);
            above >= px(0.0)
        });
        let first = rows.find_map(|row| match row {
            Row::Pictures(pictures) => Some(pictures.start),
            Row::Heading(..) => None,
        });
        self.arrange(cx);
        let shows_first = |row: &Row| match row {
            Row::Pictures(pictures) => first.is_some_and(|first| pictures.contains(&first)),
            Row::Heading(..) => false,
        };
        if let Some(row) = self.rows.iter().position(shows_first) {
            // Its heading stays in view, too.
            let above = match &self.rows[..row] {
                [above @ .., Row::Heading(..)] => above,
                above => above,
            };
            let above = above.iter().map(height).fold(px(0.0), |sum, row| sum + row);
            self.scroll.set_offset(point(px(0.0), -above));
        }
    }

    /// Show the pictures another way, now and the next time.
    fn change(&mut self, change: impl FnOnce(&mut ScreenshotsConfig), cx: &mut Context<Self>) {
        self.shell.update(cx, |shell, _| {
            change(&mut shell.state.config.screenshots);
            shell.state.save_config();
        });
        self.start_over(cx);
    }

    /// Arrange other pictures than before, so the place in the list means nothing any more.
    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.arrange(cx);
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.shell.update(cx, |shell, _| shell.state.focus_request.take());
        if wanted == Some(FocusTarget::Search) {
            self.search.update(cx, |search, cx| search.focus(window, cx));
        }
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
            move |launcher| InstanceOverview::scan(&launcher.game_dir(&inst)).screenshots,
            |this, files, cx| {
                this.selected.retain(|path| files.iter().any(|file| file.path == *path));
                this.files = Some(files);
                this.arrange(cx);
            },
        ));
    }

    fn open(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let picture = |shot: &Screenshot| Picture {
            source: shot.path.clone().into(),
            title: shot.name().into(),
        };
        let pictures = self.shown.iter().map(picture).collect();
        let (shell, shown) = (self.shell.clone(), self.shown.clone());
        let actions = move |index: usize, _: &mut Window, cx: &mut App| {
            picture_actions(&shell, &shown[index].path, cx)
        };
        let actions = Some(std::rc::Rc::new(actions) as _);
        lightbox::open(&self.shell, pictures, index, actions, window, cx);
    }

    fn row(&self, row: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let line = h_flex().w_full().px(u(PAGE_PADDING));
        let pictures = match self.rows.get(row)? {
            Row::Heading(name, count) => {
                let line = line.h(u(HEADING_HEIGHT)).gap(u(10.0));
                let count = hint(count.to_string(), p);
                return Some(line.child(section_title(name, p)).child(count).into_any_element());
            }
            Row::Pictures(pictures) => pictures.clone(),
        };
        let select_label = state.t("action.select");
        let selecting = !self.selected.is_empty();
        let tiles = pictures.filter_map(|ix| {
            let shot = self.shown.get(ix)?;
            let selected = self.selected.contains(&shot.path);
            let group = SharedString::from(format!("shot-{ix}"));
            let toggled = shot.path.clone();
            let tile = screenshot_tile(ix, shot, state)
                .group(group.clone())
                .when(selected, |el| el.border_color(p.accent_aqua))
                .child(
                    div()
                        .absolute()
                        .top(u(8.0))
                        .left(u(8.0))
                        .p(u(3.0))
                        .rounded(p.radius_sm)
                        .bg(p.bg_void.alpha(0.7))
                        .when(!selecting, |el| el.invisible().group_hover(group, |s| s.visible()))
                        .child(
                            checkbox(("select-shot", ix))
                                .accessibility_label(select_label.clone())
                                .checked(selected)
                                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                    cx.stop_propagation();
                                    if *checked {
                                        this.selected.insert(toggled.clone());
                                    } else {
                                        this.selected.remove(&toggled);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.open(ix, window, cx)));
            Some(tile.into_any_element())
        });
        Some(line.pb(u(GAP)).gap(u(GAP)).children(tiles).into_any_element())
    }

    fn toolbar(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let wanted = state.config.screenshots;
        let labels = |keys: &[&'static str]| keys.iter().map(|key| state.t(key)).collect();
        let this = cx.entity();
        let period = choice(
            "period",
            labels(&PERIODS.map(|(_, key)| key)),
            PERIODS.iter().position(|(period, _)| *period == self.period),
            "",
            move |ix, _, cx| {
                this.update(cx, |this, cx| {
                    this.period = PERIODS[ix].0;
                    this.start_over(cx);
                });
            },
        );
        let this = cx.entity();
        let groups = choice(
            "groups",
            labels(&GROUPS.map(|(_, key)| key)),
            GROUPS.iter().position(|(groups, _)| *groups == wanted.groups),
            "",
            move |ix, _, cx| {
                this.update(cx, |this, cx| this.change(|view| view.groups = GROUPS[ix].0, cx));
            },
        );
        let this = cx.entity();
        let order = choice(
            "order",
            labels(&ORDERS.map(|(_, key)| key)),
            ORDERS.iter().position(|(order, _)| *order == wanted.order),
            "",
            move |ix, _, cx| {
                this.update(cx, |this, cx| this.change(|view| view.order = ORDERS[ix].0, cx));
            },
        );
        let reverse = cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
            this.change(|view| view.reversed = !view.reversed, cx);
        });
        h_flex()
            .gap(u(8.0))
            .child(
                div().flex_1().max_w(u(300.0)).child(
                    Input::new(&self.search)
                        .prefix(small_icon(IconName::Search).text_color(p.text_muted))
                        .cleanable(true),
                ),
            )
            .child(period)
            .child(div().flex_1())
            .child(groups)
            .child(order)
            .child(reverse_button(wanted.reversed, state).on_click(reverse))
            .into_any_element()
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let images: Vec<PathBuf> = self.selected.iter().cloned().collect();
        let shell = self.shell.clone();
        pick_folder(window, cx, move |folder, _, cx| {
            let result = screenshots::export(&images, &folder);
            shell.update(cx, |shell, cx| {
                if let Some(count) = shell.state.check(result.map_err(Into::into)) {
                    let n = count.to_string();
                    let title = shell.state.tf("screenshots.exported", &[("n", &n)]);
                    shell.state.notify(NoticeKind::Success, title, None);
                    open_folder(&folder, cx);
                }
                cx.notify();
            });
        });
    }

    /// Replaces the search while pictures are marked.
    fn selection_bar(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let n = self.selected.len().to_string();
        let (shell, paths) =
            (self.shell.clone(), self.selected.iter().cloned().collect::<Vec<_>>());
        h_flex()
            .gap(u(6.0))
            .child(
                icon_button("clear-selection", state.t("content.clear"), IconName::X, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.selected.clear();
                        cx.notify();
                    }),
                ),
            )
            .child(div().flex_1().child(state.tf("content.selected", &[("n", &n)])))
            .child(
                button("export-shots")
                    .ghost()
                    .icon(small_icon(IconName::FolderOutput))
                    .label(state.t("screenshots.export"))
                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
            )
            .child(
                button("delete-shots")
                    .ghost()
                    .icon(small_icon(IconName::Trash))
                    .label(state.t("action.delete"))
                    .on_click(move |_, window, cx| {
                        delete_screenshots(&shell, paths.clone(), window, cx);
                    }),
            )
            .into_any_element()
    }

    fn list(&self, state: &LauncherState, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        if self.rows.is_empty() {
            return empty_state(IconName::SearchX, state.t("content.no_match"), None, None, p)
                .into_any_element();
        }
        let heights = self.rows.iter().map(|row| row.height().to_pixels(window.rem_size()));
        let sizes = Rc::new(heights.map(|height| size(px(0.0), height)).collect());
        div()
            .relative()
            .size_full()
            .child(
                v_virtual_list(cx.entity(), "screenshots", sizes, |this, rows, _, cx| {
                    rows.filter_map(|row| this.row(row, cx)).collect()
                })
                .track_scroll(&self.scroll),
            )
            .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical)
            .into_any_element()
    }
}

fn picture_actions(shell: &Entity<XcVoxelShell>, path: &Path, cx: &mut App) -> AnyElement {
    let state = &shell.read(cx).state;
    let p = state.palette;
    let (for_copy, for_rename, for_delete) = (shell.clone(), shell.clone(), shell.clone());
    let [copy, rename, reveal, delete] = std::array::from_fn(|_| path.to_path_buf());
    h_flex()
        .flex_none()
        .gap(u(4.0))
        .child(icon_button("copy-picture", state.t("action.copy"), IconName::Copy, p).on_click(
            move |_, _, cx| {
                copy_picture(&for_copy, copy.clone(), cx);
            },
        ))
        .child(
            icon_button("rename-picture", state.t("action.rename"), IconName::Pencil, p).on_click(
                move |_, window, cx| {
                    window.close_dialog(cx);
                    rename_screenshot(&for_rename, rename.clone(), window, cx);
                },
            ),
        )
        .child(
            icon_button("reveal", state.t("instance.open_folder"), IconName::FolderOpen, p)
                .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
        )
        .child(
            icon_button("delete-picture", state.t("action.delete"), IconName::Trash, p).on_click(
                move |_, window, cx| {
                    window.close_dialog(cx);
                    delete_screenshots(&for_delete, vec![delete.clone()], window, cx);
                },
            ),
        )
        .into_any_element()
}

/// Copy the picture itself, so it can be pasted into a chat.
fn copy_picture(shell: &Entity<XcVoxelShell>, path: PathBuf, cx: &mut App) {
    shell.update(cx, |_, cx| {
        backend::run_blocking(
            cx,
            move |_| std::fs::read(path),
            |shell, bytes, cx| {
                let Some(bytes) = shell
                    .state
                    .check(bytes.map_err(|err| xcvoxel_app::AppError::Other(err.to_string())))
                else {
                    return;
                };
                let format = if bytes.starts_with(&[0xFF, 0xD8]) {
                    ImageFormat::Jpeg
                } else {
                    ImageFormat::Png
                };
                cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(format, bytes)));
                let title = shell.state.t("screenshots.copied");
                shell.state.notify(NoticeKind::Success, title, None);
            },
        )
        .detach();
    });
}

fn rename_screenshot(
    shell: &Entity<XcVoxelShell>,
    path: PathBuf,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let prompt = Prompt {
        title: state.t("screenshots.rename"),
        value: path.file_stem().unwrap_or_default().to_string_lossy().into_owned().into(),
        confirm: state.t("action.rename"),
        ..Prompt::default()
    };
    let for_submit = shell.clone();
    prompt::open(
        shell,
        prompt,
        move |name, _, cx| {
            screenshots::rename(&path, name).map_err(|err| SharedString::from(err.to_string()))?;
            for_submit.update(cx, |shell, cx| shell.files_changed(cx));
            Ok(())
        },
        window,
        cx,
    );
}

fn delete_screenshots(
    shell: &Entity<XcVoxelShell>,
    paths: Vec<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let n = paths.len().to_string();
    let title = state.tf("screenshots.delete_title", &[("n", &n)]);
    let name = state.tf("pack.files", &[("n", &n)]);
    let (body, ok, cancel) =
        (state.t("dialog.recycle_body"), state.t("action.delete"), state.t("action.cancel"));
    let shell = shell.clone();
    let on_confirm = move |window: &mut Window, cx: &mut App| {
        let (name, paths) = (name.to_string(), paths.clone());
        shell.update(cx, |shell, cx| shell.delete_files(name, paths, window, cx));
    };
    confirm(title, body, ok, cancel, on_confirm, window, cx);
}

impl Render for ScreenshotsTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(window, cx);
        self.fit(window, cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let Some(files) = &self.files else {
            return div().into_any_element();
        };
        if files.is_empty() {
            return empty_state(
                IconName::Camera,
                state.t("screenshots.empty_title"),
                Some(state.t("instance.screenshots_empty")),
                None,
                p,
            )
            .into_any_element();
        }
        let bar = match self.selected.is_empty() {
            true => self.toolbar(state, cx),
            false => self.selection_bar(state, cx),
        };
        v_flex()
            .size_full()
            .pt(u(8.0))
            .gap(u(8.0))
            .child(div().flex_none().h(u(36.0)).px(u(28.0)).child(bar))
            .child(div().flex_1().min_h_0().child(self.list(state, window, cx)))
            .into_any_element()
    }
}
