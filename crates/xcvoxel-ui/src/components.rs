//! Small building blocks shared by all pages.

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::base::ObservedElement;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{
    ContextMenu, ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem,
};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::{ScrollableElement, ScrollbarAxis, ScrollbarHandle};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{self, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, ClickEvent, Context, Corners, Div,
    ElementId, Entity, FontWeight, Hsla, ImageSource, ObjectFit, Pixels, Rems, SharedString,
    Stateful, StyleRefinement, TestSupportExt as _, Window, div, img, linear_color_stop,
    linear_gradient, px, relative, rems, transparent_black,
};
use xcvoxel_app::InstanceStorage;
use xcvoxel_auth::AccountRecord;
use xcvoxel_core::StoreConfigRecord;
use xcvoxel_store::Side;
use xcvoxel_store_builtin::icon_url;

use crate::assets::{backdrop, instance_icon, is_complete};
use crate::chrome::RAIL_WIDTH;
use crate::format;
use crate::motion;
use crate::plates::Backdrop;
use crate::state::LauncherState;
use crate::theme_bridge::{XcPalette, parse_hsla};
use crate::web_image::{player_head, web_image};

/// Design length at normal interface size. All lengths scale with the interface size setting.
pub fn u(length: f32) -> Rems {
    rems(length / 16.0)
}

/// Margin on both sides of a page, as a length for [`u`].
pub const PAGE_PADDING: f32 = 28.0;

/// Room between the margins of a page, as a length for [`u`].
pub fn page_width(window: &Window) -> f32 {
    // Some desktops on Linux let programs draw the shadow of their windows.
    let shadow = component::window_paddings(window);
    let width = window.viewport_size().width - shadow.left - shadow.right;
    width / window.rem_size() * 16.0 - RAIL_WIDTH - 2.0 * PAGE_PADDING
}

/// How many tiles fit next to each other.
pub fn tiles_per_line(width: f32, tile: f32, gap: f32) -> usize {
    ((width + gap) / (tile + gap)).max(1.0) as usize
}

/// Lists that do their own scrolling.
pub trait ListScroll: ScrollableElement {
    /// Bars for the list inside. Scrolling ends here if the list has room for it, which is how
    /// [`MiddleScroll`](crate::middle_scroll::MiddleScroll) finds out what it can scroll.
    #[expect(clippy::disallowed_methods, reason = "the one place for it")]
    #[track_caller]
    fn list_scrollbar<H: ScrollbarHandle + Clone>(self, list: &H, axis: ScrollbarAxis) -> Self {
        let handle = list.clone();
        self.scrollbar(list, axis).on_scroll(move |_, _, cx| {
            let (content, shown) = (handle.content_size(), handle.viewport_bounds().size);
            if content.height > shown.height || content.width > shown.width {
                cx.stop_propagation();
            }
        })
    }
}

impl<E: ScrollableElement> ListScroll for E {}

/// Element behind [`pressable`]; the UI driver can find it by its label.
pub type Pressable = ObservedElement<Stateful<Div>>;

/// Highlight under the mouse for one of several things to choose from.
pub trait HoverUnless: InteractiveElement {
    /// The selected one looks different anyway. It still has to notice the mouse, or it would
    /// stay highlighted after another one was chosen.
    fn hover_unless(
        self,
        selected: bool,
        style: impl FnOnce(StyleRefinement) -> StyleRefinement,
    ) -> Self {
        self.hover(|s| if selected { s } else { style(s) })
    }
}

impl<E: InteractiveElement> HoverUnless for E {}

/// Focusable, named button surface without any look of its own except the focus ring.
pub fn pressable(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: XcPalette,
) -> Pressable {
    div()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .cursor_pointer()
        .border_1()
        .border_color(transparent_black())
        .focus_visible(move |s| s.border_color(p.accent_aqua))
}

/// Entry of a list in which several can be marked. A click anywhere on it does that.
///
/// The keyboard moves through such lists with [`ListKeys`](crate::list_keys::ListKeys), so the
/// entry does not take the focus itself.
pub fn pickable_entry(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    marked: bool,
    highlighted: bool,
    p: XcPalette,
) -> Pressable {
    div()
        .id(id)
        .test_support()
        .role(Role::ListBoxOption)
        .aria_label(label)
        .aria_selected(marked)
        .group(PICKABLE)
        .cursor_pointer()
        .border_1()
        .border_color(if highlighted { p.accent_aqua } else { transparent_black() })
        .when(highlighted, |el| el.aria_active_descendant())
}

const PICKABLE: &str = "pickable";

/// Box that shows whether a [`pickable_entry`] is marked.
pub fn pick_box(marked: bool, p: XcPalette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(22.0))
        .rounded(u(6.0))
        .border_1()
        .map(|el| match marked {
            true => el
                .bg(p.accent_aqua)
                .border_color(p.accent_aqua)
                .text_color(p.text_on_accent)
                .child(Icon::new(IconName::Check).size(u(15.0))),
            false => el
                .bg(p.bg_input)
                .border_color(p.border_strong)
                .group_hover(PICKABLE, move |s| s.border_color(p.accent_aqua)),
        })
}

/// Name of something that has a page. A click opens it.
pub fn title_link(
    id: impl Into<ElementId>,
    title: impl Into<SharedString>,
    p: XcPalette,
) -> Pressable {
    let title = title.into();
    pressable(id, title.clone(), p)
        .role(Role::Link)
        .min_w_0()
        // In line with text around it in spite of the border.
        .m(px(-1.0))
        .rounded(u(4.0))
        .hover(|s| s.underline())
        .child(div().truncate().child(title))
}

/// Button with the pointing hand, which the library only gives to those that look like links.
#[expect(clippy::disallowed_methods, reason = "the one place for it")]
pub fn button(id: impl Into<ElementId>) -> Button {
    Button::new(id).cursor_pointer()
}

/// Switch with the pointing hand.
#[expect(clippy::disallowed_methods, reason = "the one place for it")]
pub fn switch(id: impl Into<ElementId>) -> Switch {
    Switch::new(id).cursor_pointer()
}

/// Checkbox with the pointing hand.
#[expect(clippy::disallowed_methods, reason = "the one place for it")]
pub fn checkbox(id: impl Into<ElementId>) -> Checkbox {
    Checkbox::new(id).cursor_pointer()
}

/// Turns a control off. Unlike the library's trait of this name, it also takes the pointing hand
/// away.
pub trait Disableable: component::Disableable + Styled + Sized {
    fn disabled(self, disabled: bool) -> Self {
        let control = component::Disableable::disabled(self, disabled);
        if disabled { control.cursor_default() } else { control }
    }
}

impl Disableable for Button {}
impl Disableable for Switch {}
impl Disableable for Checkbox {}

/// Entry of a menu with the pointing hand.
///
/// The library's own entries have none and offer no way to set one. Those with own content can
/// have it: something invisible on top of the whole entry shows the hand.
#[derive(Default)]
pub struct MenuItem {
    label: SharedString,
    icon: Option<Icon>,
    leading: Option<Box<dyn Fn() -> AnyElement>>,
    height: Option<f32>,
    color: Option<Hsla>,
    checked: bool,
    disabled: bool,
    on_click: Option<OnClick>,
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Minimum width of a popup menu, scaled with the interface size.
pub fn menu_width(px_at_normal: f32, window: &Window) -> Pixels {
    u(px_at_normal).to_pixels(window.rem_size())
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into(), ..Self::default() }
    }

    pub fn icon(self, icon: impl Into<Icon>) -> Self {
        Self { icon: Some(icon.into()), ..self }
    }

    /// Custom leading visual inside the entry (for example a player head or aligned icon box).
    pub fn leading(self, build: impl Fn() -> AnyElement + 'static) -> Self {
        Self { leading: Some(Box::new(build)), ..self }
    }

    /// Row height at normal interface size (defaults to 34px).
    pub fn height(self, px_at_normal: f32) -> Self {
        Self { height: Some(px_at_normal), ..self }
    }

    pub fn checked(self, checked: bool) -> Self {
        Self { checked, ..self }
    }

    /// For something that takes away more than it brings.
    pub fn danger(self, p: XcPalette) -> Self {
        Self { color: Some(p.status_danger), ..self }
    }

    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    pub fn on_click(self, run: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self { on_click: Some(Box::new(run)), ..self }
    }
}

impl From<MenuItem> for PopupMenuItem {
    fn from(item: MenuItem) -> Self {
        let MenuItem { label, icon, leading, height, color, checked, disabled, on_click } = item;
        let shown = label.clone();
        let color = color.filter(|_| !disabled);
        let icon = icon.map(|icon| icon.when_some(color, |icon, color| icon.text_color(color)));
        let has_leading = leading.is_some();
        let row_height = height.unwrap_or(if has_leading { 38.0 } else { 34.0 });
        let entry = PopupMenuItem::element(move |_, _| {
            // Reaches over the icon, padding and checkmark of the entry.
            let hand = div().absolute().inset_0().left(rems(-2.25)).right(rems(-2.25));
            h_flex()
                .flex_1()
                .h(u(row_height))
                .when(has_leading, |el| el.pl(u(4.0)))
                .pr(u(10.0))
                .gap(u(10.0))
                .text_size(u(14.5))
                .when(checked && has_leading, |el| el.font_weight(FontWeight::MEDIUM))
                .when_some(color, |el, color| el.text_color(color))
                .children(leading.as_ref().map(|build| build()))
                .child(div().min_w_0().truncate().child(shown.clone()))
                .when(!disabled, |el| el.child(hand.cursor_pointer()))
        });
        entry
            .accessibility_label(label)
            .checked(checked)
            .disabled(disabled)
            .when_some(icon, |entry, icon| entry.icon(icon))
            .when_some(on_click, |entry, run| entry.on_click(run))
    }
}

/// What a menu offers. It opens behind a button with three dots, and with a right click anywhere
/// on the element that has the button.
#[derive(Clone)]
pub struct Menu(Rc<BuildMenu>);

type BuildMenu = dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu;

impl Menu {
    /// Nothing opens while `build` adds no entries.
    pub fn new(
        build: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        Self(Rc::new(build))
    }

    /// Open the menu behind a button, usually a [`more_button`]. It starts at the given corner.
    pub fn behind(&self, button: Button, corner: Anchor) -> AnyElement {
        let build = self.0.clone();
        let menu = button.dropdown_menu_with_anchor(corner, move |menu, window, cx| {
            build(menu.min_w(menu_width(216.0, window)), window, cx)
        });
        menu.into_any_element()
    }

    /// Open the menu with a right click on an element.
    pub fn on<E>(self, element: E) -> ContextMenu<E>
    where
        E: InteractiveElement + ParentElement + Styled,
    {
        element.context_menu(move |menu, window, cx| {
            (self.0)(menu.min_w(menu_width(216.0, window)), window, cx)
        })
    }
}

/// The three dots at the end of an element that has a [`Menu`].
pub fn more_button(id: impl Into<ElementId>, state: &LauncherState) -> Button {
    button(id).ghost().icon(small_icon(IconName::Ellipsis)).tooltip(state.t("action.more"))
}

/// Icon-only button with a tooltip that doubles as its accessible name.
pub fn icon_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: IconName,
    p: XcPalette,
) -> Pressable {
    icon_surface(id, label, icon, p)
        .text_color(p.text_secondary)
        .hover(move |s| s.bg(p.bg_input).text_color(p.text_primary))
        .active(move |s| s.bg(p.bg_elevated))
}

/// Button that turns the order of a sorted list around.
pub fn reverse_button(reversed: bool, state: &LauncherState) -> Pressable {
    let p = state.palette;
    let icon = match reversed {
        true => IconName::ArrowUpNarrowWide,
        false => IconName::ArrowDownWideNarrow,
    };
    icon_button("reverse", state.t("action.reverse"), icon, p)
        .aria_selected(reversed)
        .when(reversed, |el| el.text_color(p.accent_aqua))
}

/// Marks buttons whose action does not work without the internet, while there is none.
pub trait NeedsInternet {
    fn needs_internet(self, state: &LauncherState) -> Self;
}

impl NeedsInternet for Button {
    fn needs_internet(self, state: &LauncherState) -> Self {
        if state.is_online() {
            return self;
        }
        self.icon(small_icon(IconName::WifiOff)).tooltip(state.t("offline.needed"))
    }
}

/// Icon-only button that starts a game.
pub fn play_icon_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: XcPalette,
) -> Pressable {
    icon_surface(id, label, IconName::Play, p)
        .text_color(p.status_play)
        .hover(move |s| s.bg(p.status_play).text_color(p.text_on_play))
}

/// Icon-only button without colors.
pub fn icon_surface(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: IconName,
    p: XcPalette,
) -> Pressable {
    let label = label.into();
    pressable(id, label.clone(), p)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(34.0))
        .rounded(p.radius_sm)
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .child(Icon::new(icon).size(u(17.0)))
}

/// Icon of an instance with what is behind it.
pub fn icon_plate(icon_key: &str, plate: &str, size: f32, p: XcPalette) -> Div {
    let radius = if size >= 56.0 { p.radius_md } else { p.radius_sm };
    let icon_size = if is_complete(icon_key) { size } else { size * 0.66 };
    div()
        .relative()
        .flex_none()
        .size(u(size))
        .rounded(radius)
        .overflow_hidden()
        .child(backdrop(Backdrop::Plate, plate, icon_key, radius))
        .child(
            h_flex()
                .absolute()
                .inset_0()
                .justify_center()
                .child(instance_icon(icon_key, u(icon_size))),
        )
}

/// Wide picture on the right side of a panel in the color `ground`. It gets darker towards the
/// text on the left.
pub fn banner(
    choice: &str,
    icon_key: &str,
    ground: Hsla,
    corners: impl Into<Corners<Pixels>>,
) -> [AnyElement; 2] {
    let corners = corners.into();
    let stop = |alpha, place| linear_color_stop(ground.alpha(alpha), place);
    let fade = linear_gradient(90.0, stop(0.85, 0.0), stop(0.0, 1.0));
    [
        backdrop(Backdrop::Banner, choice, icon_key, corners),
        div().absolute().inset_0().bg(fade).corner_radii(corners).into_any_element(),
    ]
}

/// Face of an account's player.
pub fn account_head(account: &AccountRecord, size: f32, p: XcPalette) -> Div {
    let nobody = move || {
        let icon = Icon::new(IconName::User).size(u(size * 0.6)).text_color(p.text_muted);
        h_flex().size_full().justify_center().child(icon).into_any_element()
    };
    div().flex_none().size(u(size)).rounded(p.radius_sm).bg(p.bg_input).child(
        img(player_head(account))
            .size_full()
            .rounded(p.radius_sm)
            .with_loading(nobody)
            .with_fallback(nobody),
    )
}

/// Picture of a project, or its first letter while there is none.
pub fn remote_icon(url: Option<&str>, name: &str, size: f32, p: XcPalette) -> Div {
    let radius = if size >= 56.0 { p.radius_md } else { p.radius_sm };
    let initial: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(size))
        .rounded(radius)
        .bg(p.bg_input)
        .text_size(u(size * 0.42))
        .text_color(p.text_muted)
        .font_weight(FontWeight::SEMIBOLD)
        .map(|el| match url {
            // Twice the size keeps it sharp on displays with a high resolution.
            Some(url) => el.child(cover(web_image(url.to_string(), size as u32 * 2), radius)),
            None => el.child(initial),
        })
}

/// Icon of a store, or the first letter of its name while there is none.
pub fn store_icon(store: &StoreConfigRecord, size: f32, p: XcPalette) -> AnyElement {
    let accent = parse_hsla(&store.accent_color);
    let initial: String = store.name.chars().take(1).flat_map(char::to_uppercase).collect();
    let letter = move || {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(u(size))
            .rounded(p.radius_sm)
            .bg(accent.alpha(0.18))
            .text_size(u(size * 0.44))
            .line_height(u(size))
            .text_color(accent)
            .font_weight(FontWeight::SEMIBOLD)
            .child(initial.clone())
            .into_any_element()
    };
    match icon_url(store) {
        Some(url) => img(web_image(url, 96))
            .flex_none()
            .size(u(size))
            .rounded(p.radius_sm)
            .object_fit(ObjectFit::Contain)
            .with_loading(letter.clone())
            .with_fallback(letter)
            .into_any_element(),
        None => letter(),
    }
}

/// Picture from the disk, or an icon while there is none.
pub fn local_icon(path: Option<&Path>, fallback: IconName, size: f32, p: XcPalette) -> Div {
    div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(size))
        .rounded(p.radius_sm)
        .bg(p.bg_input)
        .text_color(p.text_muted)
        .map(|el| match path {
            Some(path) => el.child(cover(path.to_path_buf(), p.radius_sm)),
            None => el.child(Icon::new(fallback).size(u(size * 0.5))),
        })
}

/// Picture that fills its (relative) parent.
///
/// It is positioned itself, not inside a filling div: there the image would keep its own aspect
/// ratio, overflow the parent and lose its rounded bottom corners.
pub fn cover(source: impl Into<ImageSource>, corners: impl Into<Corners<Pixels>>) -> AnyElement {
    let source = source.into();
    let picture = |source: ImageSource| {
        let picture = img(source).absolute().inset_0().size_full().object_fit(ObjectFit::Cover);
        picture.corner_radii(corners.into())
    };
    match source.clone() {
        // These have to be loaded first.
        ImageSource::Custom(load) => motion::arriving(picture(source), load).into_any_element(),
        _ => picture(source).into_any_element(),
    }
}

/// Large heading of a page.
pub fn page_title(text: impl Into<SharedString>, p: XcPalette) -> Div {
    div()
        .text_size(u(22.0))
        .line_height(u(28.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary)
        .child(text.into())
}

/// Heading above a group of rows or cards.
pub fn section_title(text: impl Into<SharedString>, p: XcPalette) -> Div {
    div()
        .text_size(u(15.0))
        .line_height(u(20.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_primary)
        .child(text.into())
}

/// Secondary line of text.
pub fn hint(text: impl Into<SharedString>, p: XcPalette) -> Div {
    div().text_size(u(13.0)).line_height(u(19.0)).text_color(p.text_muted).child(text.into())
}

/// Show the exact date and time of a text such as "3 h ago" under the mouse.
pub fn exact_time(text: Stateful<Div>, at: i64, state: &LauncherState) -> Stateful<Div> {
    let exact = state.date_time(at);
    text.tooltip(move |window, cx| Tooltip::new(exact.clone()).build(window, cx))
}

/// "3 h ago" at the end of a row.
pub fn time_ago(id: impl Into<ElementId>, at: i64, state: &LauncherState) -> Stateful<Div> {
    exact_time(hint(state.relative_time(at), state.palette).id(id).flex_none(), at, state)
}

/// Raised surface for a group of [`card_row`]s.
pub fn card(p: XcPalette) -> Div {
    v_flex().w_full().rounded(p.radius_md).bg(p.bg_surface).overflow_hidden()
}

/// Row of a [`card`]: title and explanation on the left, control on the right.
pub fn setting_row(
    title: impl Into<SharedString>,
    explanation: Option<SharedString>,
    control: impl IntoElement,
    p: XcPalette,
) -> Div {
    // In a narrow window the control moves below the text instead of squeezing it.
    card_row(p)
        .flex_wrap()
        .justify_between()
        .gap_x(u(24.0))
        .gap_y(u(10.0))
        .child(
            v_flex()
                .flex_1()
                .min_w(u(220.0))
                .gap(u(2.0))
                .child(div().text_color(p.text_primary).child(title.into()))
                .children(explanation.map(|text| hint(text, p))),
        )
        .child(div().flex_none().max_w(u(420.0)).child(control))
}

/// Plain padded row of a [`card`]. Its line at the top overlaps the row above, so the card clips
/// the first one and lines only show between rows.
pub fn card_row(p: XcPalette) -> Div {
    h_flex()
        .w_full()
        .min_h(u(56.0))
        .px(u(18.0))
        .py(u(12.0))
        .gap(u(14.0))
        .mt(px(-1.0))
        .border_t_1()
        .border_color(p.border_subtle)
}

/// Clickable entry of a [`list_card`].
pub fn list_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: XcPalette,
) -> Pressable {
    bar(pressable(id, label, p), false, p)
}

/// Shape of a list's entry: a rounded bar that shows whether it is marked.
pub fn bar(entry: Pressable, marked: bool, p: XcPalette) -> Pressable {
    entry
        .flex()
        .items_center()
        .gap(u(12.0))
        .px(u(9.0))
        .rounded(p.radius_sm)
        .when(marked, |el| el.bg(p.accent_aqua_soft))
        .hover_unless(marked, move |s| s.bg(p.bg_elevated))
}

/// Place of an entry in a long list. Entries would only get as wide as their content otherwise.
pub fn list_slot(entry: impl IntoElement) -> AnyElement {
    div().w_full().px(u(4.0)).child(entry).into_any_element()
}

/// Raised surface around clickable entries, which highlight as rounded bars inside of it.
pub fn list_card(p: XcPalette) -> Div {
    card(p).p(u(4.0))
}

/// Primary page or section tabs on a quiet hairline with a single gliding underline indicator.
pub fn nav_tabs(
    id: &'static str,
    tabs: impl IntoIterator<Item = (IconName, SharedString)>,
    selected: Option<usize>,
    p: XcPalette,
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Div {
    let on_select = Rc::new(on_select);
    let items = tabs.into_iter().enumerate().map(move |(ix, (icon, label))| {
        let is_selected = selected == Some(ix);
        let on_select = on_select.clone();
        let text_color = if is_selected { p.text_primary } else { p.text_secondary };
        pressable((id, ix), label.clone(), p)
            .role(Role::Tab)
            .aria_selected(is_selected)
            .flex()
            .items_center()
            .h(u(40.0))
            .px(u(14.0))
            .gap(u(8.0))
            .rounded_t(p.radius_sm)
            .text_size(u(15.0))
            .font_weight(if is_selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
            .text_color(text_color)
            .when(is_selected, |el| el.relative().child(motion::selected(id)))
            .hover_unless(is_selected, move |s| {
                s.bg(p.bg_surface.alpha(0.55)).text_color(p.text_primary)
            })
            .child(Icon::new(icon).size(u(16.0)).flex_none())
            .child(label)
            .on_click(move |_, window, cx| on_select(&ix, window, cx))
    });
    h_flex()
        .relative()
        .w_full()
        .flex_none()
        .gap(u(4.0))
        .border_b_1()
        .border_color(p.border_subtle)
        .child(motion::underline_highlight(id, p.accent_aqua, false))
        .children(items)
}

/// A few exclusive options next to each other, for example sub-filters or setting choices.
pub fn segmented(
    id: &'static str,
    options: impl IntoIterator<Item = SharedString>,
    selected: Option<usize>,
    p: XcPalette,
    on_select: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Div {
    let on_select = Rc::new(on_select);
    let options = options.into_iter().enumerate().map(move |(ix, label)| {
        let is_selected = selected == Some(ix);
        let on_select = on_select.clone();
        pressable((id, ix), label.clone(), p)
            .role(Role::Tab)
            .aria_selected(is_selected)
            .flex()
            .items_center()
            .h(u(32.0))
            .px(u(14.0))
            .rounded(p.radius_sm)
            .text_size(u(14.0))
            .font_weight(if is_selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
            .text_color(if is_selected { p.text_primary } else { p.text_secondary })
            .when(is_selected, |el| el.relative().child(motion::selected(id)))
            .hover_unless(is_selected, move |s| s.text_color(p.text_primary))
            .child(label)
            .on_click(move |_, window, cx| on_select(&ix, window, cx))
    });
    h_flex()
        .relative()
        .flex_none()
        .p(u(3.0))
        .gap(u(2.0))
        .rounded(p.radius_sm + px(3.0))
        .bg(p.bg_void.alpha(0.55))
        .border_1()
        .border_color(p.border_subtle)
        .child(motion::tab_highlight(id, p.bg_elevated, p.border_default, p.radius_sm, false))
        .children(options)
}

/// Button that shows the current choice and lists all of them in a menu.
pub fn choice(
    id: impl Into<ElementId>,
    options: Vec<SharedString>,
    selected: Option<usize>,
    placeholder: impl Into<SharedString>,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_pick = Rc::new(on_pick);
    let label = selected.and_then(|ix| options.get(ix).cloned());
    button(id)
        .label(label.unwrap_or_else(|| placeholder.into()))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, window, _| {
            let menu = menu
                .min_w(menu_width(180.0, window))
                .scrollable(options.len() > 12)
                .max_h(menu_width(420.0, window));
            options.iter().enumerate().fold(menu, |menu, (ix, option)| {
                let on_pick = on_pick.clone();
                menu.item(
                    MenuItem::new(option.clone())
                        .checked(selected == Some(ix))
                        .on_click(move |_, window, cx| on_pick(ix, window, cx)),
                )
            })
        })
}

/// Bar for running work. Without a known amount of work it only shows that something happens.
pub fn progress_bar(id: impl Into<ElementId>, percent: Option<f32>) -> Progress {
    Progress::new(id).loading(percent.is_none()).value(percent.unwrap_or_default())
}

/// Colored box for a problem, with room for a button at the end.
pub fn notice_box(
    icon: IconName,
    color: Hsla,
    text: impl IntoElement,
    action: Option<AnyElement>,
    p: XcPalette,
) -> Div {
    h_flex()
        .flex_none()
        .gap(u(14.0))
        .px(u(16.0))
        .py(u(12.0))
        .rounded(p.radius_md)
        .bg(color.alpha(0.12))
        .child(Icon::new(icon).flex_none().size(u(20.0)).text_color(color))
        .child(div().flex_1().min_w_0().child(text))
        .children(action)
}

/// Show that something is loading only after a moment. Most things are there before, and
/// something that flashes makes them seem slower than they are.
pub fn appear_late(hint: Div) -> impl IntoElement {
    let late = |time: f32| (1.6 * time - 0.6).max(0.0);
    let animation = Animation::new(Duration::from_millis(400)).with_easing(late);
    hint.with_animation("appear-late", animation, |hint, shown| hint.opacity(shown))
}

/// Small colored label such as "Active" or "Snapshot".
pub fn badge(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex_none()
        .px(u(7.0))
        .py(u(1.0))
        .rounded(u(5.0))
        .bg(color.alpha(0.16))
        .text_color(color)
        .text_size(u(12.0))
        .line_height(u(18.0))
        .child(text.into())
}

/// Round label for what something is about or made for.
pub fn tag(icon: Option<AnyElement>, text: impl Into<SharedString>, p: XcPalette) -> Div {
    h_flex()
        .flex_none()
        .h(u(22.0))
        .px(u(8.0))
        .gap(u(5.0))
        .rounded_full()
        .bg(p.bg_input)
        .text_size(u(12.0))
        .text_color(p.text_secondary)
        .children(icon)
        .child(text.into())
}

/// Where a project has to be installed.
pub fn side_look(side: Side) -> (IconName, &'static str) {
    match side {
        Side::Client => (IconName::Monitor, "side.client"),
        Side::Server => (IconName::Server, "side.server"),
        Side::Both => (IconName::Globe, "side.both"),
        Side::Either => (IconName::Globe, "side.either"),
    }
}

/// Status dot, for example for a running game.
pub fn dot(color: Hsla) -> Div {
    div().flex_none().size(u(8.0)).rounded_full().bg(color)
}

/// Text field of a form below its label, which is its name for screen readers too.
pub fn labeled_input(label: SharedString, input: Input, p: XcPalette) -> Div {
    v_flex()
        .gap(u(6.0))
        .child(div().text_color(p.text_secondary).child(label.clone()))
        .child(input.aria_label(label))
}

/// Row of a settings card with a text field.
pub fn input_row(
    title: SharedString,
    explanation: SharedString,
    input: &Entity<InputState>,
    width: f32,
    p: XcPalette,
) -> Div {
    let input = div().w(u(width)).child(Input::new(input).aria_label(title.clone()));
    let explanation = Some(explanation).filter(|text| !text.is_empty());
    setting_row(title, explanation, input, p)
}

/// Holds the entries of the section list next to a page of settings.
pub fn section_list(p: XcPalette) -> Div {
    v_flex().relative().flex_none().h_full().gap(u(2.0)).child(motion::highlight(
        "sections",
        p.bg_surface,
        p.radius_sm,
        false,
    ))
}

/// Entry of a [`section_list`].
pub fn section_entry(
    id: &'static str,
    label: SharedString,
    icon: IconName,
    active: bool,
    p: XcPalette,
) -> Pressable {
    pressable(id, label.clone(), p)
        .aria_selected(active)
        .flex()
        .items_center()
        .h(u(38.0))
        .px(u(12.0))
        .gap(u(12.0))
        .rounded(p.radius_sm)
        .text_color(p.text_secondary)
        .when(active, |el| el.relative().text_color(p.text_primary))
        .when(active, |el| el.child(motion::selected("sections")))
        .hover_unless(active, move |s| s.bg(p.bg_surface.alpha(0.6)))
        .child(Icon::new(icon).size(u(17.0)).when(active, |icon| icon.text_color(p.accent_aqua)))
        .child(label)
}

/// Centered explanation for a page or list without content.
pub fn empty_state(
    icon: IconName,
    title: impl Into<SharedString>,
    body: Option<SharedString>,
    action: Option<AnyElement>,
    p: XcPalette,
) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(u(16.0))
        .px(u(24.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(u(64.0))
                .rounded(p.radius_lg)
                .bg(p.bg_surface)
                .text_color(p.text_secondary)
                .child(Icon::new(icon).size(u(28.0))),
        )
        .child(
            v_flex()
                .items_center()
                .gap(u(6.0))
                .max_w(u(420.0))
                .text_center()
                .child(section_title(title, p))
                .children(body.map(|text| hint(text, p))),
        )
        .children(action)
}

/// Icon in front of a menu entry or label.
pub fn small_icon(icon: IconName) -> Icon {
    Icon::new(icon).small()
}

/// One colored category slice inside a disk-usage bar.
pub struct StorageSegment {
    pub label: SharedString,
    pub bytes: u64,
    pub color: Hsla,
}

/// Category breakdown of an instance's disk usage with distinct, non-Play-green palette colors.
pub fn storage_segments(usage: &InstanceStorage, state: &LauncherState) -> Vec<StorageSegment> {
    let p = state.palette;
    [
        ("storage.mods", usage.mods, parse_hsla("#00D8F0")),
        ("storage.worlds", usage.worlds, parse_hsla("#4DA3FF")),
        ("storage.packs", usage.packs, parse_hsla("#A78BFA")),
        ("storage.screenshots", usage.screenshots, parse_hsla("#F0C64D")),
        ("storage.other", usage.other, p.text_muted),
    ]
    .into_iter()
    .filter(|(_, bytes, _)| *bytes > 0)
    .map(|(key, bytes, color)| StorageSegment { label: state.t(key), bytes, color })
    .collect()
}

/// Proportional widths in `0.0..=1.0` summing to `1.0`, giving tiny non-zero slices a thin
/// minimum share so every present category stays visible in the bar.
pub fn storage_shares(sizes: &[u64]) -> Vec<f32> {
    let total: u64 = sizes.iter().sum();
    if sizes.is_empty() || total == 0 {
        return Vec::new();
    }
    let min_share = (0.025_f64).min(0.8 / sizes.len() as f64);
    let mut fixed = vec![false; sizes.len()];
    loop {
        let fixed_count = fixed.iter().filter(|&&f| f).count();
        let remaining_share = (1.0 - fixed_count as f64 * min_share).max(0.0);
        let free_total: u64 = sizes
            .iter()
            .zip(&fixed)
            .filter_map(|(&bytes, &is_fixed)| (!is_fixed).then_some(bytes))
            .sum();
        if free_total == 0 {
            let share = 1.0 / sizes.len() as f32;
            return vec![share; sizes.len()];
        }
        let mut changed = false;
        for (ix, &bytes) in sizes.iter().enumerate() {
            if !fixed[ix] && remaining_share * (bytes as f64 / free_total as f64) < min_share {
                fixed[ix] = true;
                changed = true;
            }
        }
        if !changed {
            return sizes
                .iter()
                .zip(&fixed)
                .map(|(&bytes, &is_fixed)| {
                    if is_fixed {
                        min_share as f32
                    } else {
                        (remaining_share * (bytes as f64 / free_total as f64)) as f32
                    }
                })
                .collect();
        }
    }
}

/// Segmented horizontal disk-space bar with per-category tooltips.
pub fn storage_bar(
    id: impl Into<SharedString>,
    segments: &[StorageSegment],
    height: f32,
    p: XcPalette,
) -> Div {
    let id = id.into();
    let total: u64 = segments.iter().map(|s| s.bytes).sum();
    let sizes: Vec<u64> = segments.iter().map(|s| s.bytes).collect();
    let shares = storage_shares(&sizes);
    let count = segments.len();

    let mut track = h_flex().w_full().h(u(height)).rounded_full().overflow_hidden().bg(p.bg_input);
    for (ix, (seg, share)) in segments.iter().zip(shares).enumerate() {
        let pct = if total > 0 { (seg.bytes as f64 / total as f64) * 100.0 } else { 0.0 };
        let pct_label = if pct > 0.0 && pct < 1.0 {
            "< 1%".to_string()
        } else {
            format!("{}%", pct.round() as u32)
        };
        let tip: SharedString =
            format!("{}: {} ({pct_label})", seg.label, format::bytes(seg.bytes)).into();
        let slice = div()
            .id(SharedString::from(format!("{id}-seg-{ix}")))
            .h_full()
            .w(relative(share))
            .bg(seg.color)
            .when(ix == 0, |el| el.rounded_l_full())
            .when(ix + 1 == count, |el| el.rounded_r_full())
            .when(ix + 1 < count, |el| el.border_r(px(2.0)).border_color(p.bg_surface))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        track = track.child(slice);
    }
    track
}

/// Colored legend dots paired with category labels and sizes below a [`storage_bar`].
pub fn storage_legend(segments: &[StorageSegment], p: XcPalette) -> Div {
    h_flex().flex_wrap().items_center().gap_x(u(16.0)).gap_y(u(6.0)).children(segments.iter().map(
        |seg| {
            h_flex()
                .items_center()
                .gap(u(6.0))
                .child(div().flex_none().size(u(8.0)).rounded_full().bg(seg.color))
                .child(
                    div().text_size(u(12.5)).text_color(p.text_secondary).child(seg.label.clone()),
                )
                .child(
                    div()
                        .text_size(u(12.5))
                        .text_color(p.text_muted)
                        .child(format::bytes(seg.bytes)),
                )
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wider_page_fits_more_tiles() {
        let pictures = |width| tiles_per_line(width, 278.0, 14.0);
        assert_eq!([100.0, 1154.0, 1153.0, 1789.0].map(pictures), [1, 4, 3, 6]);
    }

    #[test]
    fn storage_shares_keep_tiny_slices_visible_and_sum_to_one() {
        let shares = storage_shares(&[2_048, 657_408, 3_072, 1_024]);
        assert_eq!(shares.len(), 4);
        assert!(shares.iter().all(|&s| s >= 0.024));
        let sum: f32 = shares.iter().sum();
        assert!((sum - 1.0).abs() < 1e-4, "sum was {sum}");
        assert!(shares[1] > 0.9);
        assert!(storage_shares(&[]).is_empty());
        assert!(storage_shares(&[0, 0]).is_empty());
    }
}
