//! What a log says about a crash and other problems, in the place of its text.

use gpui_kit::assets::IconName;
use gpui_kit::base::{ElementExt as _, SelectableText};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Div, Entity, SharedString, div};
use xcvoxel_app::{Change, Diagnosis, Fact, ModChange, Reason, Suspect};
use xcvoxel_launch::{CrashAction, CrashKind, Level, MessageGroup};

use super::content::{has_page, open_project_of};
use super::log::{LogTab, crash_text, fix_button};
use crate::components::{
    Disableable as _, badge, button, card, card_row, dot, hint, list_card, list_item, local_icon,
    notice_box, section_title, small_icon, switch, title_link, u,
};
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;

/// Kinds of messages shown at once.
const MAX_MESSAGES: usize = 40;

/// Everything the view needs besides the diagnosis.
pub struct Shown<'a> {
    /// Name of the log. Each one is scrolled on its own.
    pub log: SharedString,
    pub state: &'a LauncherState,
    pub shell: &'a Entity<XcVoxelShell>,
    pub id: &'a str,
    /// Whether games clean up memory with ZGC already.
    pub uses_zgc: bool,
    pub with_harmless: bool,
}

pub fn render(found: &Diagnosis, shown: &Shown<'_>, cx: &Context<LogTab>) -> AnyElement {
    let sections = [
        Some(headline(found, shown)),
        advice(found, shown.state),
        suspects(found, shown),
        changes(found, shown.state),
        error(found, shown.state, cx),
        messages(found, shown, cx),
        facts(found, shown.state),
    ];
    v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .id(shown.log.clone())
        .child(v_flex().w_full().pb(u(8.0)).gap(u(26.0)).children(sections.into_iter().flatten()))
        .into_any_element()
}

fn section(title: SharedString, content: impl IntoElement, state: &LauncherState) -> AnyElement {
    let title = section_title(title, state.palette);
    v_flex().gap(u(12.0)).child(title).child(content).into_any_element()
}

/// The most likely cause and what helps, or that there is nothing to worry about.
fn headline(found: &Diagnosis, shown: &Shown<'_>) -> AnyElement {
    let (state, p) = (shown.state, shown.state.palette);
    if !found.crashed {
        let count = |level| {
            let messages = found.messages.iter().map(|(message, _)| message);
            messages.filter(|one| one.level == level && !one.is_harmless).count().to_string()
        };
        let (errors, warnings) = (count(Level::Error), count(Level::Warning));
        let numbers = [("errors", errors.as_str()), ("warnings", warnings.as_str())];
        let text = v_flex()
            .child(state.t("diagnosis.no_crash"))
            .child(hint(state.tf("diagnosis.counts", &numbers), p));
        return notice_box(IconName::CircleCheck, p.accent_aqua, text, None, p).into_any_element();
    }
    let cause = found.causes.first();
    let title = match cause {
        Some(cause) => crash_text(state, &cause.kind),
        None => state.t("diagnosis.unknown"),
    };
    let during = found.activity.as_ref();
    let during = during.map(|what| state.tf("diagnosis.during", &[("what", what)]));
    let others = found.causes.iter().skip(1).map(|cause| {
        let text = crash_text(state, &cause.kind);
        state.tf("diagnosis.also", &[("cause", &text)])
    });
    let text =
        v_flex().child(title).children(during.into_iter().chain(others).map(|line| hint(line, p)));
    let action = cause.and_then(|cause| cause.action()).filter(|action| match action {
        // They are further down.
        CrashAction::ShowMods => found.suspects.is_empty(),
        CrashAction::UseZgc => !shown.uses_zgc,
        _ => true,
    });
    let action = action.map(|action| {
        fix_button(action, state, shown.id, shown.shell).primary().into_any_element()
    });
    notice_box(IconName::TriangleAlert, p.status_danger, text, action, p).into_any_element()
}

/// What Fabric's loader proposes.
fn advice(found: &Diagnosis, state: &LauncherState) -> Option<AnyElement> {
    let lines = found.causes.iter().find_map(|cause| match &cause.kind {
        CrashKind::IncompatibleMods { advice } if !advice.is_empty() => Some(advice),
        _ => None,
    })?;
    let p = state.palette;
    let rows = lines.iter().map(|line| card_row(p).child(div().flex_1().child(line.clone())));
    Some(section(state.t("diagnosis.advice"), card(p).children(rows), state))
}

fn reason_text(reason: &Reason, state: &LauncherState) -> SharedString {
    match reason {
        Reason::Named => state.t("reason.named"),
        Reason::Mixin => state.t("reason.mixin"),
        Reason::Running => state.t("reason.running"),
        Reason::Involved => state.t("reason.involved"),
        Reason::DoesNotFit => state.t("reason.does_not_fit"),
        Reason::Changed(Change::Added) => state.t("reason.new"),
        Reason::Changed(Change::Removed) => state.t("reason.removed"),
        Reason::Changed(Change::Updated { from, .. }) => {
            state.tf("reason.updated", &[("from", from)])
        }
    }
}

fn suspects(found: &Diagnosis, shown: &Shown<'_>) -> Option<AnyElement> {
    let (state, p) = (shown.state, shown.state.palette);
    if found.suspects.is_empty() && !may_search(found) {
        return None;
    }
    let is_searching = state.culprit_searches.contains_key(shown.id);
    let search = (may_search(found) && !is_searching).then(|| {
        let (shell, id) = (shown.shell.clone(), shown.id.to_string());
        button("find-culprit")
            .ghost()
            .small()
            .icon(small_icon(IconName::Bug))
            .label(state.t("culprit.find"))
            .disabled(state.is_active(shown.id))
            .on_click(move |_, window, cx| {
                shell.update(cx, |shell, cx| shell.find_culprit(&id, window, cx));
            })
    });
    let rows = found.suspects.iter().enumerate();
    let rows: Vec<Div> = rows.map(|(ix, one)| suspect_row(ix, one, shown)).collect();
    let content = match rows.is_empty() {
        true => card(p).child(card_row(p).child(hint(state.t("diagnosis.no_suspects"), p))),
        false => card(p).children(rows),
    };
    let title = section_title(state.t("diagnosis.suspects"), p);
    let title = h_flex().min_h(u(28.0)).justify_between().child(title).children(search);
    Some(v_flex().gap(u(8.0)).child(title).child(content).into_any_element())
}

/// Whether trying out mods can help.
fn may_search(found: &Diagnosis) -> bool {
    let has_mods = found.facts.iter().any(|(fact, _)| *fact == Fact::Mods);
    has_mods && found.crashed && found.causes.first().is_none_or(|cause| cause.may_be_a_mod())
}

fn suspect_row(ix: usize, one: &Suspect, shown: &Shown<'_>) -> Div {
    let (state, p) = (shown.state, shown.state.palette);
    let item = one.item.as_ref();
    let blocked = state.is_active(shown.id)
        || state.is_changing(shown.id)
        || state.culprit_searches.contains_key(shown.id);
    let name = SharedString::from(one.name.clone());
    let title = match item.filter(|item| has_page(item, state)).cloned() {
        Some(item) => {
            let (shell, id) = (shown.shell.clone(), shown.id.to_string());
            title_link(("suspect", ix), name.clone(), p)
                .on_click(move |_, _, cx| open_project_of(&shell, &id, &item, cx))
                .into_any_element()
        }
        None => div().truncate().child(name.clone()).into_any_element(),
    };
    let reasons: Vec<_> = one.reasons.iter().map(|reason| reason_text(reason, state)).collect();
    let back = one.previous.as_ref().zip(item).map(|(version, item)| {
        let (shell, id, item) = (shown.shell.clone(), shown.id.to_string(), item.clone());
        button(("suspect-back", ix))
            .icon(small_icon(IconName::Undo2))
            .label(state.tf("content.go_back", &[("version", version)]))
            .disabled(blocked)
            .on_click(move |_, _, cx| {
                shell.update(cx, |shell, cx| shell.go_back(&id, vec![item.clone()], cx));
            })
    });
    let toggle = item.map(|item| {
        let (shell, item) = (shown.shell.clone(), item.clone());
        switch(("suspect-on", ix))
            .accessibility_label(name.clone())
            .checked(item.enabled)
            .disabled(blocked)
            .on_click(move |on: &bool, _, cx| {
                shell.update(cx, |shell, cx| shell.switch_content(vec![item.clone()], *on, cx));
            })
    });
    let icon = item.and_then(|item| item.icon.as_deref());
    card_row(p)
        .child(local_icon(icon, IconName::Puzzle, 36.0, p))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(h_flex().gap(u(8.0)).child(title).when(one.is_likely, |line| {
                    line.child(badge(state.t("diagnosis.likely"), p.status_warn))
                }))
                .child(hint(reasons.join(" · "), p)),
        )
        .children(back)
        .children(toggle)
}

fn change_text(change: &Change, state: &LauncherState) -> SharedString {
    match change {
        Change::Added => state.t("change.added"),
        Change::Removed => state.t("change.removed"),
        Change::Updated { from, to } => format!("{from} → {to}").into(),
    }
}

fn changes(found: &Diagnosis, state: &LauncherState) -> Option<AnyElement> {
    let p = state.palette;
    let row = |one: &ModChange| {
        card_row(p)
            .min_h(u(44.0))
            .py(u(8.0))
            .child(div().flex_1().min_w_0().truncate().child(one.name.clone()))
            .child(hint(change_text(&one.change, state), p).flex_none())
    };
    let rows = card(p).children(found.changes.iter().map(row));
    (!found.changes.is_empty()).then(|| section(state.t("diagnosis.changes"), rows, state))
}

/// The exception it began with and what the game was doing, for those who want to know exactly.
fn error(found: &Diagnosis, state: &LauncherState, cx: &App) -> Option<AnyElement> {
    let p = state.palette;
    let first = found.chain.last()?;
    let mut order: u64 = 0;
    let mut next_line = |text: SharedString| {
        let id = order;
        order += 1;
        div().w_full().cursor_text().child(
            SelectableText::new(("diag-err", id as usize), text)
                .document_order(id)
                .selection_color(p.accent_aqua.alpha(0.32)),
        )
    };
    let head =
        next_line(with_message(first.name(), &first.message).into()).text_color(p.status_danger);
    let calls: Vec<_> = found
        .calls
        .iter()
        .map(|(call, owner)| {
            h_flex()
                .w_full()
                .gap(u(12.0))
                .text_color(p.text_secondary)
                .child(div().flex_1().min_w_0().truncate().child(next_line(call.clone().into())))
                .children(owner.clone().map(|name| {
                    div().flex_none().text_color(p.accent_aqua).child(SharedString::from(name))
                }))
        })
        .collect();
    let led_to: Vec<_> = found
        .chain
        .iter()
        .rev()
        .skip(1)
        .map(|error| {
            let message = error.message.lines().next().unwrap_or_default();
            let text =
                state.tf("diagnosis.led_to", &[("error", &with_message(error.name(), message))]);
            next_line(text).text_color(p.text_muted)
        })
        .collect();
    let content = v_flex()
        .p(u(16.0))
        .gap(u(4.0))
        .rounded(p.radius_md)
        .bg(p.bg_void)
        .cursor_text()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(u(12.5))
        .line_height(u(20.0))
        .child(head)
        .children(calls)
        .children(led_to)
        .contain_text_selection("diagnosis-error-selection");
    Some(section(state.t("diagnosis.error"), content, state))
}

fn with_message(name: &str, message: &str) -> String {
    match message {
        "" => name.to_string(),
        message => format!("{name}: {message}"),
    }
}

fn messages(found: &Diagnosis, shown: &Shown<'_>, cx: &Context<LogTab>) -> Option<AnyElement> {
    let (state, p) = (shown.state, shown.state.palette);
    let harmless = found.messages.iter().filter(|(message, _)| message.is_harmless).count();
    let worth = found.messages.iter();
    let worth = worth.filter(|(message, _)| shown.with_harmless || !message.is_harmless);
    let row = |(ix, (message, owner)): (usize, &(MessageGroup, Option<String>))| {
        let color = if message.level == Level::Error { p.status_danger } else { p.status_warn };
        let line = message.line;
        let detail = message.details.iter().find(|line| !line.trim().is_empty());
        list_item(("message", ix), message.text.clone(), p)
            .py(u(8.0))
            .child(dot(color))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().line_clamp(2).child(message.text.clone()))
                    .children(detail.map(|text| hint(text.trim().to_string(), p).truncate())),
            )
            .children(
                owner.clone().map(|name| hint(name, p).flex_none().max_w(u(180.0)).truncate()),
            )
            .when(message.count > 1, |row| {
                row.child(badge(format!("×{}", message.count), p.text_secondary))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.show_line(line, window, cx)))
    };
    let rows: Vec<_> = worth.take(MAX_MESSAGES).enumerate().map(row).collect();
    let toggle = (harmless > 0).then(|| {
        let label = match shown.with_harmless {
            true => state.t("diagnosis.hide_harmless"),
            false => state.tf("diagnosis.harmless", &[("n", &harmless.to_string())]),
        };
        button("harmless")
            .ghost()
            .small()
            .label(label)
            .on_click(cx.listener(|this, _, _, cx| this.toggle_harmless(cx)))
    });
    if found.messages.is_empty() {
        return None;
    }
    let content = match rows.is_empty() {
        true => card(p).child(card_row(p).child(hint(state.t("diagnosis.nothing"), p))),
        false => list_card(p).children(rows),
    };
    let title = section_title(state.t("diagnosis.messages"), p);
    let title = h_flex().min_h(u(28.0)).justify_between().child(title).children(toggle);
    Some(v_flex().gap(u(8.0)).child(title).child(content).into_any_element())
}

fn fact_label(fact: Fact) -> &'static str {
    match fact {
        Fact::Minecraft => "fact.minecraft",
        Fact::Loader => "fact.loader",
        Fact::Mods => "fact.mods",
        Fact::Java => "fact.java",
        Fact::Memory => "fact.memory",
        Fact::Graphics => "fact.graphics",
        Fact::System => "fact.system",
    }
}

fn facts(found: &Diagnosis, state: &LauncherState) -> Option<AnyElement> {
    let p = state.palette;
    let row = |(fact, value): &(Fact, String)| {
        card_row(p)
            .min_h(u(40.0))
            .py(u(8.0))
            .child(hint(state.t(fact_label(*fact)), p).flex_none().w(u(230.0)))
            .child(div().flex_1().min_w_0().child(value.clone()))
    };
    let rows = card(p).children(found.facts.iter().map(row));
    (!found.facts.is_empty()).then(|| section(state.t("diagnosis.facts"), rows, state))
}

/// The diagnosis as text, to ask others for help.
pub fn as_text(found: &Diagnosis, state: &LauncherState) -> String {
    let mut lines: Vec<String> = Vec::new();
    match found.causes.as_slice() {
        [] if found.crashed => lines.push(state.t("diagnosis.unknown").into()),
        [] => lines.push(state.t("diagnosis.no_crash").into()),
        causes => lines.extend(causes.iter().map(|one| crash_text(state, &one.kind).into())),
    }
    let mut list = |title: &str, entries: Vec<String>| {
        if !entries.is_empty() {
            lines.push(format!("\n{}", state.t(title)));
            lines.extend(entries.into_iter().map(|entry| format!("- {entry}")));
        }
    };
    let suspects = found.suspects.iter().map(|one| {
        let reasons: Vec<_> = one.reasons.iter().map(|one| reason_text(one, state)).collect();
        let version = one.item.as_ref().and_then(|item| item.version()).unwrap_or_default();
        format!("{} {version} ({})", one.name, reasons.join(", ")).replace("  ", " ")
    });
    list("diagnosis.suspects", suspects.collect());
    let changes = found.changes.iter();
    let changes = changes.map(|one| format!("{}: {}", one.name, change_text(&one.change, state)));
    list("diagnosis.changes", changes.collect());
    let errors = found.chain.iter().rev();
    list(
        "diagnosis.error",
        errors.map(|error| with_message(error.name(), &error.message)).collect(),
    );
    let messages = found.messages.iter().filter(|(message, _)| !message.is_harmless);
    let messages = messages.take(MAX_MESSAGES).map(|(message, _)| match message.count {
        1 => message.text.clone(),
        n => format!("{} (×{n})", message.text),
    });
    list("diagnosis.messages", messages.collect());
    let facts = found.facts.iter();
    let facts = facts.map(|(fact, value)| format!("{}: {value}", state.t(fact_label(*fact))));
    list("diagnosis.facts", facts.collect());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use xcvoxel_launch::group_messages;

    use super::*;
    use crate::state::tests::state;

    #[test]
    fn a_diagnosis_can_be_sent_to_others() {
        let (_tmp, state) = state();
        let log = ["[10:00:00] [main/ERROR]: No sound", "[10:00:01] [main/ERROR]: No sound"];
        let found = Diagnosis {
            suspects: vec![Suspect {
                id: "lamps".into(),
                name: "Lamps".into(),
                item: None,
                previous: None,
                is_likely: true,
                reasons: vec![Reason::Named, Reason::Running],
            }],
            messages: group_messages(log).into_iter().map(|one| (one, None)).collect(),
            facts: vec![(Fact::Java, "25".into())],
            crashed: true,
            ..Diagnosis::default()
        };
        assert_eq!(
            as_text(&found, &state),
            "The cause of this crash is not known.\n\nSuspicious mods\n- Lamps (named in the report, its code was running)\n\nWarnings and errors\n- No sound (×2)\n\nGame and computer\n- Java: 25"
        );
    }
}
