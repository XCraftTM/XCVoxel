//! A look at everything that gets installed before it happens: what else is needed, what does not
//! get along, and what the user would rather leave out.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, KeyDownEvent, ScrollHandle, SharedString, Task, Window, div,
    px,
};
use xcvoxel_app::{AppResult, Launcher};
use xcvoxel_core::InstanceRecord;
use xcvoxel_store::{InstallPlan, PlannedItem};

use super::install::install_items;
use crate::backend;
use crate::components::{
    Disableable as _, ListScroll as _, NeedsInternet as _, bar, button, hint, local_icon, pick_box,
    pickable_entry, remote_icon, section_title, small_icon, u,
};
use crate::format;
use crate::list_keys::{ListKey, ListKeys};
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::LauncherState;
use crate::views::project::open_changelog;

struct Review {
    shell: Entity<XcVoxelShell>,
    /// Instance everything goes into.
    id: String,
    plan: Option<AppResult<InstallPlan>>,
    pictures: Pictures,
    /// Places in the plan of what the user does not want.
    left_out: HashSet<usize>,
    keys: ListKeys,
    scroll: ScrollHandle,
    _task: Task<()>,
}

/// Pictures of installed files by the ids of their projects.
pub type Pictures = HashMap<String, PathBuf>;

/// Make a plan and let the user decide.
pub fn open<F>(
    shell: &Entity<XcVoxelShell>,
    id: &str,
    title: &str,
    pictures: Pictures,
    window: &mut Window,
    cx: &mut App,
    make_plan: impl FnOnce(Launcher, InstanceRecord) -> F,
) where
    F: Future<Output = AppResult<InstallPlan>> + Send + 'static,
{
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id).cloned() else {
        return;
    };
    let title = state.tf(title, &[("instance", &inst.name)]);
    let work = make_plan(backend::launcher(cx), inst);
    let view = cx.new(|cx| Review {
        shell: shell.clone(),
        id: id.to_string(),
        plan: None,
        pictures,
        left_out: HashSet::new(),
        keys: ListKeys::new(cx),
        scroll: ScrollHandle::new(),
        _task: backend::run_in(window, cx, work, |this: &mut Review, plan, window, cx| {
            this.plan = Some(plan);
            this.keys.focus.focus(window, cx);
        }),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(600.0)).child(view.clone())
    });
}

impl Review {
    fn install(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(plan)) = &self.plan else {
            return;
        };
        let rest = plan.without(&self.left_out);
        let items: Vec<_> = rest.into_iter().map(|ix| plan.items[ix].clone()).collect();
        self.shell.update(cx, |shell, _| {
            shell.state.keep_picked(|project| {
                !self.left_out.iter().any(|ix| plan.items[*ix].project.is(project))
            });
        });
        window.close_dialog(cx);
        install_items(&self.shell, &self.id, items, window, cx);
    }

    /// Leave something out, or take it back in.
    fn toggle(&mut self, ix: usize) {
        if !self.left_out.remove(&ix) {
            self.left_out.insert(ix);
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(plan)) = &self.plan else {
            return;
        };
        let [asked_for, needed] = groups(plan);
        let order: Vec<usize> = asked_for.iter().chain(&needed).copied().collect();
        match self.keys.press(event, order.len(), 1, window, cx) {
            // There is a title above the second group.
            Some(ListKey::Moved(row)) => {
                self.scroll.scroll_to_item(row + usize::from(row >= asked_for.len()));
            }
            Some(ListKey::Pressed(row)) if !is_idle(plan, order[row], &self.left_out) => {
                self.toggle(order[row]);
            }
            Some(_) => {}
            None => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn row(
        &self,
        plan: &InstallPlan,
        ix: usize,
        rest: &[usize],
        highlighted: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let item = &plan.items[ix];
        let on = rest.contains(&ix);
        let idle = !on && !self.left_out.contains(&ix);
        let name = &item.version.name;
        let mut facts = match &item.replaces {
            Some(old) => vec![format!("{old} → {name}")],
            None => vec![name.clone()],
        };
        if item.replaces.as_ref() == Some(name) {
            // Some authors give the files for all Minecraft versions the same number.
            facts.extend(item.version.files.first().map(|file| file.file_name.clone()));
        }
        if item.switch_on.is_some() {
            facts.push(state.t("install.switch_on").to_string());
        }
        facts.retain(|fact| !fact.is_empty());
        if !item.needed_by.is_empty() {
            let names = item.needed_by.iter().map(|by| plan.items[*by].project.title.as_str());
            let names = state.first_and_more(names);
            facts.push(state.tf("install.needed_by", &[("name", &names)]).to_string());
        }
        let size = item.version.files.first().and_then(|file| file.size).map(format::bytes);
        let changelog = item.replaces.is_some().then(|| {
            let (shell, version) = (self.shell.clone(), item.version.clone());
            button(("changelog", ix))
                .ghost()
                .small()
                .icon(small_icon(IconName::ScrollText))
                .tooltip(state.t("install.changelog"))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    open_changelog(&shell, &version, window, cx);
                })
        });
        let entry = pickable_entry(("item", ix), item.project.title.clone(), on, highlighted, p);
        bar(entry, false, p)
            .flex_none()
            .h(u(50.0))
            .map(|row| match idle {
                true => row.opacity(0.5).cursor_default(),
                false => row.on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle(ix);
                    cx.notify();
                })),
            })
            .child(pick_box(on, p))
            .child(match self.pictures.get(&item.project.id) {
                Some(file) => local_icon(Some(file), IconName::Package, 34.0, p),
                None => remote_icon(item.project.icon_url.as_deref(), &item.project.title, 34.0, p),
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(item.project.title.clone()))
                    .child(hint(facts.join(" · "), p).truncate()),
            )
            .children(changelog)
            .children(size.map(|size| hint(size, p).flex_none()))
            .into_any_element()
    }

    fn plan(&self, plan: &InstallPlan, at: Option<usize>, cx: &Context<Self>) -> AnyElement {
        let state = &self.shell.read(cx).state;
        let rest = plan.without(&self.left_out);
        let [asked_for, needed] = groups(plan);
        let rows = |list: &[usize], first: usize| {
            let row = |(row, ix): (usize, &usize)| {
                self.row(plan, *ix, &rest, at == Some(first + row), cx)
            };
            list.iter().enumerate().map(row).collect::<Vec<_>>()
        };
        let size: u64 = rest.iter().filter_map(|ix| file_size(&plan.items[*ix])).sum();
        let count = rest.len();
        let is_busy = state.is_active(&self.id) || state.is_changing(&self.id);
        let only_updates = rest.iter().all(|ix| plan.items[*ix].replaces.is_some());
        let button = button("install-all")
            .primary()
            .label(match count {
                0 => state.t("action.install"),
                n if only_updates => state.tn("install.update_count", n),
                n => state.tn("install.count", n),
            })
            .needs_internet(state)
            .disabled(count == 0 || is_busy)
            .on_click(cx.listener(|this, _, window, cx| this.install(window, cx)));
        v_flex()
            .gap(u(16.0))
            .children(problems(state, plan))
            .child(
                div()
                    .id("plan")
                    .role(Role::ListBox)
                    .aria_label(state.t("discover.review"))
                    .track_focus(&self.keys.focus)
                    .tab_index(0)
                    .on_key_down(cx.listener(Self::on_key))
                    .relative()
                    // The boxes line up with the title, not the bars around them.
                    .mx(u(-10.0))
                    .child(
                        v_flex()
                            .id("rows")
                            .max_h(u(440.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(rows(&asked_for, 0))
                            .when(!needed.is_empty(), |list| {
                                let title = section_title(state.t("install.needed"), state.palette);
                                let title = title.flex_none().px(u(10.0)).pt(u(14.0)).pb(u(4.0));
                                list.child(title).children(rows(&needed, asked_for.len()))
                            }),
                    )
                    .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(hint(format::bytes(size), state.palette))
                    .child(h_flex().gap(u(8.0)).child(close_button(state)).child(button)),
            )
            .into_any_element()
    }
}

/// What the user asked for, and what else that needs.
fn groups(plan: &InstallPlan) -> [Vec<usize>; 2] {
    let is_asked_for = |ix: &usize| plan.items[*ix].needed_by.is_empty();
    (0..plan.items.len()).partition::<Vec<_>, _>(is_asked_for).into()
}

/// Whether nothing the user wants needs an item any more.
fn is_idle(plan: &InstallPlan, ix: usize, left_out: &HashSet<usize>) -> bool {
    !left_out.contains(&ix) && !plan.without(left_out).contains(&ix)
}

fn file_size(item: &PlannedItem) -> Option<u64> {
    item.version.files.first()?.size
}

fn close_button(state: &LauncherState) -> Button {
    button("cancel")
        .ghost()
        .label(state.t("action.cancel"))
        .on_click(|_, window, cx| window.close_dialog(cx))
}

/// What is missing or does not get along.
fn problems(state: &LauncherState, plan: &InstallPlan) -> Option<AnyElement> {
    if plan.conflicts.is_empty() && plan.unresolved.is_empty() {
        return None;
    }
    let p = state.palette;
    let line = |icon: IconName, color, text: SharedString| {
        h_flex()
            .items_start()
            .gap(u(12.0))
            .child(div().pt(u(2.0)).child(small_icon(icon).text_color(color)))
            .child(div().min_w_0().child(text))
    };
    let conflicts = plan.conflicts.iter().map(|(new, other)| {
        let text = state.tf("install.conflict", &[("new", new), ("other", other)]);
        line(IconName::TriangleAlert, p.status_danger, text)
    });
    let unresolved = plan.unresolved.iter().map(|missing| {
        let args = [("name", missing.name.as_str()), ("needed_by", missing.needed_by.as_str())];
        let key = match missing.needed_by.is_empty() {
            true => "install.no_version",
            false => "install.unresolved",
        };
        line(IconName::CircleAlert, p.status_warn, state.tf(key, &args))
    });
    Some(v_flex().gap(u(8.0)).children(conflicts).children(unresolved).into_any_element())
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let at = self.keys.highlighted(window);
        let state = &self.shell.read(cx).state;
        let body = match &self.plan {
            None => v_flex()
                .gap(u(12.0))
                .child(hint(state.t("install.planning"), state.palette))
                .child(skeleton::rows(4, 56.0, 36.0, state.palette))
                .into_any_element(),
            Some(Err(err)) => v_flex()
                .gap(u(16.0))
                .child(state.explain(err))
                .child(h_flex().justify_end().child(close_button(state)))
                .into_any_element(),
            Some(Ok(plan)) => self.plan(plan, at, cx),
        };
        div().pt(u(6.0)).child(body)
    }
}
