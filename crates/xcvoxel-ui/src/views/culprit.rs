//! The search for the mod behind a problem, above all tabs of an instance while it goes on.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::h_flex;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Context, Entity, Window};
use xcvoxel_app::{CulpritSearch, CulpritStep};
use xcvoxel_core::InstanceRecord;

use crate::backend;
use crate::components::{Disableable as _, button, hint, icon_button, notice_box, small_icon, u};
use crate::dialogs::confirm_harmless;
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, NoticeKind};

/// Mods that get a button of their own at the end.
const MAX_BUTTONS: usize = 3;

impl XcVoxelShell {
    /// Ask whether to look for the mod behind a problem, and start with it.
    pub fn find_culprit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inst) = self.state.instance(id).cloned() else {
            return;
        };
        let (launcher, for_plan) = (backend::launcher(cx), inst.clone());
        let plan = async move { launcher.plan_culprit_search(&for_plan).await };
        backend::run_in(window, cx, plan, move |shell: &mut Self, plan, window, cx| {
            let state = &mut shell.state;
            let plan = match plan {
                Ok(plan) => plan,
                Err(err) => return state.notify_error("notice.job_failed", &err),
            };
            let CulpritStep::Test { left, .. } = plan.step() else {
                let title = state.t("culprit.no_mods");
                return state.notify(NoticeKind::Info, title, None);
            };
            let (mods, tests) = (plan.len().to_string(), left.to_string());
            let body = state.tf("culprit.start_body", &[("mods", &mods), ("tests", &tests)]);
            let texts = ["culprit.start_title", "culprit.start", "action.cancel"];
            let [title, ok, cancel] = texts.map(|key| state.t(key));
            let shell = cx.entity();
            window.defer(cx, move |window, cx| {
                let start = move |_: &mut Window, cx: &mut App| {
                    shell.update(cx, |shell, cx| shell.search_culprit(&inst, plan.clone(), cx));
                };
                confirm_harmless(title, body, ok, cancel, start, window, cx);
            });
        })
        .detach();
    }

    /// Go on with a search, whose next test decides which mods are on.
    fn search_culprit(
        &mut self,
        inst: &InstanceRecord,
        search: CulpritSearch,
        cx: &mut Context<Self>,
    ) {
        let (launcher, inst) = (backend::launcher(cx), inst.clone());
        let id = inst.id.clone();
        let work = async move { launcher.go_on_with_culprit_search(&inst, search).await };
        backend::run(cx, work, move |shell: &mut Self, result, cx| {
            if let Some(search) = shell.state.check(result) {
                shell.state.culprit_searches.insert(id, search);
            }
            shell.files_changed(cx);
        })
        .detach();
    }

    /// Switch all mods on again, except for `without` and those that need it.
    fn end_culprit_search(
        &mut self,
        inst: &InstanceRecord,
        search: CulpritSearch,
        without: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let (launcher, inst, for_work) = (backend::launcher(cx), inst.clone(), search.clone());
        let id = inst.id.clone();
        let work = async move { launcher.end_culprit_search(&inst, for_work, without).await };
        backend::run(cx, work, move |shell: &mut Self, result, cx| {
            if let Some(problems) = shell.state.check(result) {
                shell.state.culprit_searches.remove(&id);
                if !problems.is_empty() {
                    let title = shell.state.t("culprit.not_switched");
                    let problems = problems.join("\n");
                    shell.state.notify(NoticeKind::Error, title, Some(problems));
                }
                if let Some(culprit) = without {
                    let mut off = search.depending_on(culprit);
                    off.sort_by_key(|ix| *ix != culprit);
                    let names = off.into_iter().map(|ix| search.name(ix));
                    let names = shell.state.first_and_more(names);
                    let title = shell.state.tf("culprit.switched_off", &[("mods", &names)]);
                    shell.state.notify(NoticeKind::Success, title, None);
                }
            }
            shell.files_changed(cx);
        })
        .detach();
    }
}

/// Says what the next test is, or which mods it was. `None` while there is no search.
pub fn culprit_bar(
    state: &LauncherState,
    inst: &InstanceRecord,
    shell: &Entity<XcVoxelShell>,
) -> Option<AnyElement> {
    let p = state.palette;
    let search = state.culprit_searches.get(&inst.id)?;
    // The files of a running game cannot be changed.
    let blocked = state.is_active(&inst.id) || state.is_changing(&inst.id);
    let go_on = |next: CulpritSearch| {
        let (shell, inst) = (shell.clone(), inst.clone());
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            shell.update(cx, |shell, cx| shell.search_culprit(&inst, next.clone(), cx));
        }
    };
    let end = |without: Option<usize>| {
        let (shell, inst, search) = (shell.clone(), inst.clone(), search.clone());
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            shell.update(cx, |shell, cx| {
                shell.end_culprit_search(&inst, search.clone(), without, cx);
            });
        }
    };
    let undo = (search.tests() > 0 && !blocked).then(|| {
        icon_button("culprit-undo", state.t("culprit.undo"), IconName::Undo2, p)
            .on_click(go_on(search.clone().undone()))
    });

    let (icon, title, explanation, buttons) = match search.step() {
        CulpritStep::Test { on, left } => {
            let (on, mods) = (on.len().to_string(), search.len().to_string());
            let title = state.tf("culprit.testing", &[("on", &on), ("mods", &mods)]);
            let (n, all) = (search.tests() + 1, search.tests() + left);
            let numbers = [("n", &*n.to_string()), ("all", &*all.to_string())];
            let answer = |id: &'static str, key: &str, is_there: bool| {
                button(id)
                    .label(state.t(key))
                    .disabled(blocked)
                    .on_click(go_on(search.clone().answered(is_there)))
            };
            let buttons = h_flex()
                .gap(u(8.0))
                .child(answer("culprit-gone", "culprit.gone", false))
                .child(answer("culprit-there", "culprit.still_there", true))
                .child(
                    button("culprit-end")
                        .ghost()
                        .icon(small_icon(IconName::X))
                        .tooltip(state.t("culprit.end"))
                        .disabled(blocked)
                        .on_click(end(None)),
                );
            (IconName::Search, title, state.tf("culprit.progress", &numbers), buttons)
        }
        CulpritStep::Found(culprits) => {
            let names: Vec<&str> = culprits.iter().map(|ix| search.name(*ix)).collect();
            let title = match names.as_slice() {
                [] => state.t("culprit.none"),
                [one] => state.tf("culprit.found", &[("mod", one)]),
                several => state.tf("culprit.found_several", &[("mods", &several.join(", "))]),
            };
            let off = culprits.iter().take(MAX_BUTTONS).map(|ix| {
                button(("culprit-off", *ix))
                    .primary()
                    .label(state.tf("culprit.switch_off", &[("mod", search.name(*ix))]))
                    .disabled(blocked)
                    .on_click(end(Some(*ix)))
            });
            let done = if culprits.is_empty() { "culprit.done" } else { "culprit.keep" };
            let buttons = h_flex().gap(u(8.0)).children(off).child(
                button("culprit-keep").label(state.t(done)).disabled(blocked).on_click(end(None)),
            );
            (IconName::SearchCheck, title, state.t("culprit.all_on"), buttons)
        }
    };
    let text = v_flex().child(title).child(hint(explanation, p));
    let buttons = buttons.when_some(undo, |row, undo| h_flex().gap(u(8.0)).child(undo).child(row));
    Some(
        notice_box(icon, p.accent_aqua, text, Some(buttons.into_any_element()), p)
            .into_any_element(),
    )
}
