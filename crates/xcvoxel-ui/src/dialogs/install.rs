//! Installing mods, packs and worlds from the stores.

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Window, div, px};
use xcvoxel_core::{ContentType, InstanceRecord, LoaderKind};
use xcvoxel_instance::{ContentKind, worlds};
use xcvoxel_store::{InstallPlan, InstallReport, PlannedItem, ProjectSummary, Target, Version};

use super::{modpack, review};
use crate::backend;
use crate::components::{hint, icon_plate, list_item, local_icon, u};
use crate::shell::{Job, XcVoxelShell};
use crate::state::{InstanceTab, LauncherState, NoticeKind};
use crate::views::library::version_line;

/// Something from a store the user wants to have.
#[derive(Clone)]
pub struct Wanted {
    pub project: ProjectSummary,
    /// `None` for the newest version that fits.
    pub version: Option<Version>,
    /// Optional fallback target when installing from an unlocked Discover filter.
    pub fallback: Option<Target>,
}

impl Wanted {
    pub fn project(project: ProjectSummary) -> Self {
        Self { project, version: None, fallback: None }
    }

    pub fn version(project: ProjectSummary, version: Version) -> Self {
        Self { project, version: Some(version), fallback: None }
    }
}

/// Install a project. Asks for an instance or a world first where that is needed.
pub fn start(
    shell: &Entity<XcVoxelShell>,
    wanted: Wanted,
    instance: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) {
    match (wanted.project.content_type, instance) {
        (ContentType::Modpack, _) => modpack::open_project(shell, wanted, window, cx),
        (_, None) => {
            let (then, project) = (shell.clone(), wanted.clone());
            pick_instance(shell, vec![wanted], window, cx, move |id, window, cx| {
                start(&then, project.clone(), Some(id), window, cx);
            });
        }
        (ContentType::World, Some(id)) => install_world(shell, wanted, id, window, cx),
        (ContentType::DataPack, Some(id)) => pick_world(shell, wanted, id, window, cx),
        (_, Some(id)) => install(shell, wanted, id, window, cx),
    }
}

/// Install several projects, after the user has seen everything that comes with them.
pub fn start_all(
    shell: &Entity<XcVoxelShell>,
    projects: Vec<ProjectSummary>,
    instance: Option<&str>,
    fallback: Option<Target>,
    window: &mut Window,
    cx: &mut App,
) {
    let wanted = |project: &ProjectSummary| Wanted {
        project: project.clone(),
        version: None,
        fallback: fallback.clone(),
    };
    let Some(id) = instance else {
        let (then, all) = (shell.clone(), projects.iter().map(wanted).collect());
        pick_instance(shell, all, window, cx, move |id, window, cx| {
            start_all(&then, projects.clone(), Some(id), fallback.clone(), window, cx);
        });
        return;
    };
    let newest = projects.into_iter().map(|project| (project, None)).collect();
    let no_pictures = review::Pictures::new();
    review::open(
        shell,
        id,
        "install.review",
        no_pictures,
        window,
        cx,
        |launcher, inst| async move {
            launcher.plan_content_with_fallback(&inst, newest, fallback).await
        },
    );
}

// ---- Where to ----------------------------------------------------------------------------------

/// Whether something could run in the instance, as far as that is known without asking a store.
fn could_fit(inst: &InstanceRecord, state: &LauncherState, wanted: &Wanted) -> bool {
    let content = wanted.project.content_type;
    let runs_on = inst.loader.compatible_mod_loaders();
    let made_for = &wanted.project.loaders;
    let loader_fits = content != ContentType::Mod
        || (!runs_on.is_empty()
            && (made_for.is_empty() || runs_on.iter().any(|loader| made_for.contains(loader))));
    loader_fits
        && wanted
            .version
            .as_ref()
            .is_none_or(|version| state.target_of(inst).accepts(version, content))
}

/// Ask for the instance everything in `wanted` goes into.
fn pick_instance(
    shell: &Entity<XcVoxelShell>,
    wanted: Vec<Wanted>,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(&str, &mut Window, &mut App) + 'static,
) {
    let titles = wanted.iter().map(|one| one.project.title.as_str());
    let name = shell.read(cx).state.first_and_more(titles);
    let title = shell.read(cx).state.tf("install.where_title", &[("name", &name)]);
    let (shell, then) = (shell.clone(), Rc::new(then));
    window.open_dialog(cx, move |dialog, _, cx| {
        let state = &shell.read(cx).state;
        let p = state.palette;
        let fits = |inst: &&InstanceRecord| wanted.iter().all(|one| could_fit(inst, state, one));
        let fitting: Vec<_> = state.instances.iter().filter(fits).collect();
        let body = if fitting.is_empty() {
            hint(state.t("install.no_instance"), p).into_any_element()
        } else {
            v_flex()
                .id("instances")
                .max_h(u(420.0))
                .overflow_y_scrollbar()
                .children(fitting.into_iter().map(|inst| {
                    let (then, id) = (then.clone(), inst.id.clone());
                    list_item(SharedString::from(format!("into-{id}")), inst.name.clone(), p)
                        .py(u(7.0))
                        .child(icon_plate(&inst.icon_key, &inst.plate, 38.0, p))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().truncate().child(inst.name.clone()))
                                .child(hint(version_line(inst), p)),
                        )
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            then(&id, window, cx);
                        })
                }))
                .into_any_element()
        };
        dialog.title(title.clone()).w(px(480.0)).child(div().pt(u(6.0)).child(body))
    });
}

/// Data packs belong to a world.
fn pick_world(
    shell: &Entity<XcVoxelShell>,
    wanted: Wanted,
    id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id) else {
        return;
    };
    let title = state.tf("install.where_title", &[("name", &wanted.project.title)]);
    let has_loader = inst.loader != LoaderKind::Vanilla;
    let found = worlds::list_worlds(&state.game_dir(inst));
    let (shell, id) = (shell.clone(), id.to_string());
    window.open_dialog(cx, move |dialog, _, cx| {
        let state = &shell.read(cx).state;
        let p = state.palette;
        let everywhere = has_loader.then(|| {
            let (shell, wanted, id) = (shell.clone(), wanted.clone(), id.clone());
            let label = state.t("install.all_worlds");
            list_item("all-worlds", label.clone(), p)
                .py(u(7.0))
                .child(local_icon(None, IconName::Layers, 38.0, p))
                .child(
                    v_flex()
                        .min_w_0()
                        .child(label)
                        .child(hint(state.t("install.all_worlds_hint"), p)),
                )
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    install(&shell, wanted.clone(), &id, window, cx);
                })
        });
        let rows = found.iter().enumerate().map(|(ix, world)| {
            let (shell, wanted, id) = (shell.clone(), wanted.clone(), id.clone());
            let folder = world.path.join("datapacks");
            list_item(("world", ix), world.name.clone(), p)
                .py(u(7.0))
                .child(local_icon(world.icon.as_deref(), IconName::Globe, 38.0, p))
                .child(div().min_w_0().truncate().child(world.name.clone()))
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    save_into(&shell, wanted.clone(), &id, folder.clone(), window, cx);
                })
        });
        dialog.title(title.clone()).w(px(480.0)).child(
            v_flex()
                .id("worlds")
                .pt(u(6.0))
                .max_h(u(420.0))
                .overflow_y_scrollbar()
                .when(found.is_empty(), |el| {
                    el.child(
                        div()
                            .px(u(9.0))
                            .pb(u(8.0))
                            .child(hint(state.t("instance.worlds_empty"), p)),
                    )
                })
                .children(rows)
                .children(everywhere),
        )
    });
}

// ---- Jobs --------------------------------------------------------------------------------------

/// What became of an installation, with the id of the instance.
enum Outcome {
    Installed(String, InstallReport),
    /// Something is missing or does not get along, so the user decides.
    Ask(String, InstallPlan),
}

/// Install a mod or pack together with everything it needs.
fn install(
    shell: &Entity<XcVoxelShell>,
    Wanted { project, version, fallback }: Wanted,
    id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    shell.update(cx, |shell, cx| {
        let Some(inst) = shell.state.instance(id).cloned() else {
            return;
        };
        let name = project.title.clone();
        let mut job = install_job(shell, &name, &inst);
        job.projects = vec![(project.store_id.clone(), project.id.clone())];
        shell.start_job(
            job,
            |launcher, progress| async move {
                let plan = launcher
                    .plan_content_with_fallback(&inst, vec![(project, version)], fallback)
                    .await?;
                if !plan.conflicts.is_empty() || !plan.unresolved.is_empty() {
                    return Ok(Outcome::Ask(inst.id, plan));
                }
                let on_progress = progress.callback();
                let report = launcher.install_content(&inst, &plan.items, on_progress).await?;
                Ok(Outcome::Installed(inst.id, report))
            },
            move |shell, outcome, window, cx| match outcome {
                Outcome::Installed(id, report) => finished(shell, &id, &name, &report, cx),
                Outcome::Ask(id, plan) => {
                    let shell = cx.entity();
                    window.defer(cx, move |window, cx| {
                        let (title, pictures) = ("install.review", review::Pictures::new());
                        review::open(&shell, &id, title, pictures, window, cx, |_, _| async {
                            Ok(plan)
                        });
                    });
                }
            },
            window,
            cx,
        );
    });
}

/// Install a finished plan, for example the mods other mods are missing.
pub fn install_items(
    shell: &Entity<XcVoxelShell>,
    id: &str,
    items: Vec<PlannedItem>,
    window: &mut Window,
    cx: &mut App,
) {
    shell.update(cx, |shell, cx| {
        let Some(inst) = shell.state.instance(id).cloned() else {
            return;
        };
        let asked_for = items.iter().filter(|item| item.needed_by.is_empty());
        let name = shell.state.first_and_more(asked_for.map(|item| item.project.title.as_str()));
        let first = items.first().map(|item| item.project.title.clone()).unwrap_or_default();
        let mut job = install_job(shell, &name, &inst);
        let key = |item: &PlannedItem| (item.project.store_id.clone(), item.project.id.clone());
        job.projects = items.iter().map(key).collect();
        shell.start_job(
            job,
            |launcher, progress| async move {
                let report = launcher.install_content(&inst, &items, progress.callback()).await?;
                Ok((inst.id, items, report))
            },
            move |shell, (id, items, report), _, cx| {
                let is_done =
                    |project: &ProjectSummary| items.iter().any(|item| item.project.is(project));
                shell.state.keep_picked(|project| !is_done(project));
                finished(shell, &id, &first, &report, cx);
            },
            window,
            cx,
        );
    });
}

fn install_job(shell: &mut XcVoxelShell, name: &str, inst: &InstanceRecord) -> Job {
    let title = shell.state.tf("install.job", &[("name", name), ("instance", &inst.name)]);
    let error_title = shell.state.tf("install.failed", &[("name", name)]);
    Job { error_title, ..shell.new_job(title, Some(&inst.id)) }
}

/// Say what happened, and lead the user to files that need the browser.
fn finished(
    shell: &mut XcVoxelShell,
    id: &str,
    name: &str,
    report: &InstallReport,
    cx: &mut Context<XcVoxelShell>,
) {
    let state = &mut shell.state;
    if report.manual.is_empty() {
        let title = match report.installed.len() {
            0 => state.tf("install.already", &[("name", name)]),
            1 => state.tf("install.done", &[("name", name)]),
            n => {
                let n = (n - 1).to_string();
                state.tf("install.done_with", &[("name", name), ("n", &n)])
            }
        };
        state.notify(NoticeKind::Success, title, None);
    } else {
        let title = state.tn("install.browser_needed", report.manual.len());
        state.notify(NoticeKind::Info, title, None);
        shell.open_instance(id, InstanceTab::Content(ContentKind::Mod), cx);
    }
}

fn install_world(
    shell: &Entity<XcVoxelShell>,
    wanted: Wanted,
    id: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let shown = Some((id.to_string(), InstanceTab::Worlds));
    download(
        shell,
        wanted,
        id,
        shown,
        window,
        cx,
        |launcher, inst, version, progress| async move {
            launcher.install_world(&inst, &version, progress.callback()).await
        },
    );
}

/// Save the main file of a project into a folder of an instance.
fn save_into(
    shell: &Entity<XcVoxelShell>,
    wanted: Wanted,
    id: &str,
    folder: PathBuf,
    window: &mut Window,
    cx: &mut App,
) {
    download(
        shell,
        wanted,
        id,
        None,
        window,
        cx,
        move |launcher, _, version, progress| async move {
            launcher.download_file(&version, &folder, progress.callback()).await
        },
    );
}

/// Find the version to use and hand it to `work` in a job. Shows `then` afterwards.
fn download<F>(
    shell: &Entity<XcVoxelShell>,
    Wanted { project, version, fallback }: Wanted,
    id: &str,
    then: Option<(String, InstanceTab)>,
    window: &mut Window,
    cx: &mut App,
    work: impl FnOnce(xcvoxel_app::Launcher, InstanceRecord, Version, backend::ProgressSender) -> F
    + Send
    + 'static,
) where
    F: Future<Output = xcvoxel_app::AppResult<PathBuf>> + Send + 'static,
{
    shell.update(cx, |shell, cx| {
        let Some(inst) = shell.state.instance(id).cloned() else {
            return;
        };
        let name = project.title.clone();
        let title = shell.state.tf("install.download_job", &[("name", &name)]);
        let mut job = shell.new_job(title, Some(id));
        job.projects = vec![(project.store_id.clone(), project.id.clone())];
        job.error_title = shell.state.tf("install.failed", &[("name", &name)]);
        shell.start_job(
            job,
            |launcher, progress| async move {
                let version = match version {
                    Some(version) => version,
                    None => match launcher.newest_version(Some(&inst), &project).await {
                        Ok(version) => version,
                        Err(xcvoxel_app::AppError::NoVersion { .. }) if fallback.is_some() => {
                            launcher
                                .newest_version_for(
                                    fallback.as_ref().expect("checked"),
                                    Some(&inst),
                                    &project,
                                )
                                .await?
                        }
                        Err(err) => return Err(err),
                    },
                };
                work(launcher, inst, version, progress).await
            },
            move |shell, _, _, cx| {
                let title = shell.state.tf("install.done", &[("name", &name)]);
                shell.state.notify(NoticeKind::Success, title, None);
                if let Some((id, tab)) = then {
                    shell.open_instance(&id, tab, cx);
                }
            },
            window,
            cx,
        );
    });
}
