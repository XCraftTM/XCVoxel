//! Installing and updating modpacks.

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, SharedString, Subscription, Task, Window, div, px,
};
use xcvoxel_app::{AppResult, PackOptions};
use xcvoxel_core::DEFAULT_GROUP_NAME;
use xcvoxel_instance::ContentKind;
use xcvoxel_pack::{Notice, PackError, PreparedPack};
use xcvoxel_store::{ProjectSummary, ReleaseChannel, Version};

use super::install::Wanted;
use super::new_instance::category_choice;
use super::{confirm_harmless, form_body, pick_files};
use crate::backend;
use crate::components::{
    Disableable as _, NeedsInternet as _, badge, button, checkbox, choice, hint, labeled_input,
    list_item, notice_box, time_ago, u,
};
use crate::format;
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::{InstanceTab, LauncherState, NoticeKind};
use crate::views::library;

// ---- Install -----------------------------------------------------------------------------------

enum Source {
    Store {
        project: Box<ProjectSummary>,
        versions: Vec<Version>,
        selected: usize,
    },
    /// Path of a file or folder, or the address of a `pack.toml`.
    File(String),
}

struct PackForm {
    shell: Entity<XcVoxelShell>,
    source: Source,
    name: Entity<InputState>,
    group: String,
    pack: Option<PreparedPack>,
    declined: HashSet<String>,
    error: Option<SharedString>,
    /// Page to download the pack from when its author only allows that.
    browser_page: Option<String>,
    loading: Option<Task<()>>,
}

/// Install a modpack from a store.
pub fn open_project(
    shell: &Entity<XcVoxelShell>,
    Wanted { project, version, .. }: Wanted,
    window: &mut Window,
    cx: &mut App,
) {
    let title = SharedString::from(project.title.clone());
    let has_version = version.is_some();
    let versions = version.into_iter().collect();
    let source = Source::Store { project: Box::new(project), versions, selected: 0 };
    open_form(shell, title, source, window, cx, move |form, window, cx| {
        if has_version {
            form.prepare(window, cx);
        } else {
            form.load_versions(window, cx);
        }
    });
}

/// Show what is in the pack behind a path or an address.
pub fn open_file(shell: &Entity<XcVoxelShell>, path: String, window: &mut Window, cx: &mut App) {
    let title = shell.read(cx).state.t("library.import_pack");
    open_form(shell, title, Source::File(path), window, cx, PackForm::prepare);
}

fn open_form(
    shell: &Entity<XcVoxelShell>,
    title: SharedString,
    source: Source,
    window: &mut Window,
    cx: &mut App,
    begin: impl FnOnce(&mut PackForm, &mut Window, &mut Context<PackForm>),
) {
    let state = &shell.read(cx).state;
    let group = state.groups.first().map_or(DEFAULT_GROUP_NAME.into(), |group| group.name.clone());
    let name = cx.new(|cx| InputState::new(window, cx));
    let form = cx.new(|_| PackForm {
        shell: shell.clone(),
        source,
        name,
        group,
        pack: None,
        declined: HashSet::new(),
        error: None,
        browser_page: None,
        loading: None,
    });
    form.update(cx, |form, cx| begin(form, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(560.0))
            .on_ok(move |_, window, cx| submit.update(cx, |form, cx| form.submit(window, cx)))
            .child(form.clone())
    });
}

impl PackForm {
    fn load_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Source::Store { project, .. } = &self.source else {
            return;
        };
        let (launcher, project) = (backend::launcher(cx), project.clone());
        let work = async move {
            let registry = launcher.registry();
            let store = registry.get(&project.store_id)?;
            let content = project.content_type;
            AppResult::Ok(store.versions(&project.id, content, &Default::default()).await?)
        };
        self.loading =
            Some(backend::run_in(window, cx, work, |this, result, window, cx| match result {
                Ok(found) => {
                    if let Source::Store { versions, selected, .. } = &mut this.source {
                        *selected = found
                            .iter()
                            .position(|version| version.channel == ReleaseChannel::Release)
                            .unwrap_or_default();
                        *versions = found;
                    }
                    this.prepare(window, cx);
                }
                Err(err) => {
                    this.loading = None;
                    this.error = Some(this.shell.read(cx).state.explain(&err).into());
                }
            }));
    }

    /// Read what is in the pack. Nothing is installed yet.
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pack = None;
        self.error = None;
        self.browser_page = None;
        self.declined.clear();
        let launcher = backend::launcher(cx);
        let source = match &self.source {
            Source::File(path) => Err(path.clone()),
            Source::Store { project, versions, selected } => match versions.get(*selected) {
                Some(version) => {
                    Ok((project.store_id.clone(), project.id.clone(), version.id.clone()))
                }
                None => {
                    self.loading = None;
                    self.error = Some(self.shell.read(cx).state.t("pack.no_versions"));
                    return;
                }
            },
        };
        let work = async move {
            match source {
                Ok((store, project, version)) => {
                    launcher.prepare_store_pack(&store, &project, &version).await
                }
                Err(path) => launcher.read_pack(&path).await,
            }
        };
        self.loading = Some(backend::run_in(window, cx, work, |this, result, window, cx| {
            this.loading = None;
            match result {
                Ok(pack) => {
                    let name = pack.plan.name.clone();
                    this.name.update(cx, |input, cx| input.set_placeholder(name, window, cx));
                    let optional = pack.plan.files.iter().filter(|f| f.optional && !f.enabled);
                    this.declined = optional.map(|file| file.path.clone()).collect();
                    this.pack = Some(pack);
                }
                Err(err) => {
                    if let xcvoxel_app::AppError::Pack(PackError::ManualDownload { page_url }) =
                        &err
                    {
                        this.browser_page = Some(page_url.clone());
                    }
                    this.error = Some(this.shell.read(cx).state.explain(&err).into());
                }
            }
        }));
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(pack) = self.pack.take() else {
            return false;
        };
        let options = PackOptions {
            name: self.name.read(cx).value().trim().to_string(),
            group: self.group.clone(),
            declined: std::mem::take(&mut self.declined),
        };
        let name =
            if options.name.is_empty() { pack.plan.name.clone() } else { options.name.clone() };
        let projects = match &self.source {
            Source::Store { project, .. } => vec![(project.store_id.clone(), project.id.clone())],
            Source::File(_) => Vec::new(),
        };
        self.shell.update(cx, |shell, cx| {
            let mut job = shell.new_job(name.clone(), None);
            job.projects = projects;
            job.error_title = shell.state.tf("install.failed", &[("name", &name)]);
            shell.start_job(
                job,
                |launcher, progress| async move {
                    launcher.install_pack(pack, options, progress.callback()).await
                },
                move |shell, (inst, installed), _, cx| {
                    let n = installed.manual.len();
                    if n > 0 {
                        let title = shell.state.tn("install.browser_needed", n);
                        shell.state.notify(NoticeKind::Info, title, None);
                        shell.open_instance(&inst.id, InstanceTab::Content(ContentKind::Mod), cx);
                    } else {
                        let title = shell.state.tf("install.done", &[("name", &inst.name)]);
                        shell.state.notify(NoticeKind::Success, title, None);
                    }
                },
                window,
                cx,
            );
        });
        true
    }

    fn version_row(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let Source::Store { versions, selected, .. } = &self.source else {
            return None;
        };
        if versions.len() < 2 {
            return None;
        }
        let state = &self.shell.read(cx).state;
        let options = versions.iter().map(version_label).collect();
        let form = cx.entity();
        let pick = move |ix, window: &mut Window, cx: &mut App| {
            form.update(cx, |form, cx| {
                if let Source::Store { selected, .. } = &mut form.source {
                    *selected = ix;
                }
                form.prepare(window, cx);
            });
        };
        Some(
            h_flex()
                .justify_between()
                .child(
                    div().text_color(state.palette.text_secondary).child(state.t("pack.version")),
                )
                .child(choice("pack-version", options, Some(*selected), "", pick))
                .into_any_element(),
        )
    }

    fn contents(&self, pack: &PreparedPack, cx: &Context<Self>) -> impl IntoElement + use<> {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let plan = &pack.plan;
        let label = |key: &str| div().text_color(p.text_secondary).child(state.t(key));
        let form = cx.entity();
        let category = category_choice(state, &self.group, move |name, cx| {
            form.update(cx, |form, cx| {
                form.group = name;
                cx.notify();
            });
        });

        let mut facts = vec![library::version_label(plan.loader, &plan.mc_version).to_string()];
        facts.push(state.tn("pack.files", plan.files.len()).to_string());
        let size: u64 = plan.files.iter().filter_map(|file| file.file.size).sum();
        if size > 0 {
            facts.push(format::bytes(size));
        }

        let optional: Vec<_> = plan.files.iter().filter(|file| file.optional).collect();
        let choices = (!optional.is_empty()).then(|| {
            v_flex().gap(u(8.0)).child(label("pack.optional")).child(
                v_flex()
                    .id("optional-files")
                    .max_h(u(190.0))
                    .overflow_y_scrollbar()
                    .p(u(12.0))
                    .gap(u(10.0))
                    .rounded(p.radius_md)
                    .bg(p.bg_base)
                    .children(optional.into_iter().enumerate().map(|(ix, file)| {
                        let title = file.title.clone().unwrap_or_else(|| {
                            file.path.rsplit('/').next().unwrap_or_default().to_string()
                        });
                        let path = file.path.clone();
                        checkbox(("optional", ix))
                            .w_full()
                            .label(title)
                            .checked(!self.declined.contains(&path))
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                if *on {
                                    this.declined.remove(&path);
                                } else {
                                    this.declined.insert(path.clone());
                                }
                                cx.notify();
                            }))
                    })),
            )
        });

        v_flex()
            .gap(u(18.0))
            .child(hint(facts.join(" · "), p))
            .children(pack.notices.iter().map(|notice| {
                let text = match notice {
                    Notice::CommandsRemoved => state.t("pack.commands_removed"),
                    Notice::MissingFiles(files) => {
                        state.tf("pack.missing_files", &[("files", &files.join(", "))])
                    }
                };
                notice_box(IconName::TriangleAlert, p.status_warn, text, None, p)
            }))
            .child(labeled_input(state.t("create.name"), Input::new(&self.name), p))
            .child(h_flex().justify_between().child(label("create.category")).child(category))
            .children(choices)
    }
}

fn version_label(version: &Version) -> SharedString {
    let channel = match version.channel {
        ReleaseChannel::Release => "",
        ReleaseChannel::Beta => " (beta)",
        ReleaseChannel::Alpha => " (alpha)",
    };
    match version.mc_versions.first() {
        Some(mc) if !version.name.contains(mc.as_str()) => {
            format!("{}{channel} · {mc}", version.name).into()
        }
        _ => format!("{}{channel}", version.name).into(),
    }
}

impl Render for PackForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let versions = self.version_row(cx);
        let body = self.pack.as_ref().map(|pack| self.contents(pack, cx).into_any_element());
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let form = cx.entity();
        let open_page = self.browser_page.clone().map(|url| {
            button("open-pack-page")
                .label(state.t("install.open_page"))
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element()
        });
        form_body()
            .children(versions)
            .when(self.loading.is_some(), |el| el.child(skeleton::text(p)))
            .children(body)
            .children(self.error.clone().map(|error| {
                notice_box(IconName::CircleAlert, p.status_danger, error, open_page, p)
            }))
            .child(
                h_flex()
                    .justify_end()
                    .gap(u(8.0))
                    .pt(u(8.0))
                    .child(
                        button("cancel")
                            .ghost()
                            .label(state.t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("confirm")
                            .primary()
                            .label(state.t("action.install"))
                            .needs_internet(state)
                            .disabled(self.pack.is_none())
                            .on_click(move |_, window, cx| {
                                if form.update(cx, |form, cx| form.submit(window, cx)) {
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
    }
}

// ---- From a file or address --------------------------------------------------------------------

struct SourceForm {
    shell: Entity<XcVoxelShell>,
    address: Entity<InputState>,
    _subscription: Subscription,
}

/// Ask for the file or address of a pack.
pub fn open_source(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    let title = shell.read(cx).state.t("library.import_pack");
    let address =
        cx.new(|cx| InputState::new(window, cx).placeholder("https://example.org/pack.toml"));
    let form = cx.new(|cx| SourceForm {
        shell: shell.clone(),
        _subscription: cx.subscribe(&address, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        }),
        address,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(500.0))
            .on_ok(move |_, window, cx| {
                use_address(&submit, window, cx);
                false
            })
            .child(form.clone())
    });
}

fn use_address(form: &Entity<SourceForm>, window: &mut Window, cx: &mut App) {
    let (shell, address) = {
        let form = form.read(cx);
        (form.shell.clone(), form.address.read(cx).value().trim().to_string())
    };
    if address.starts_with("https://") || address.starts_with("http://") {
        window.close_dialog(cx);
        open_file(&shell, address, window, cx);
    }
}

impl Render for SourceForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let (shell, form) = (self.shell.clone(), cx.entity());
        let has_address = !self.address.read(cx).value().trim().is_empty();
        form_body()
            .child(
                v_flex()
                    .items_start()
                    .gap(u(10.0))
                    .child(hint(state.t("pack.file_hint"), p))
                    .child(
                        button("pick-pack").primary().label(state.t("pack.pick_file")).on_click(
                            move |_, window, cx| {
                                let shell = shell.clone();
                                pick_files(false, window, cx, move |mut paths, window, cx| {
                                    if let Some(path) = paths.pop() {
                                        window.close_dialog(cx);
                                        let path = path.display().to_string();
                                        open_file(&shell, path, window, cx);
                                    }
                                });
                            },
                        ),
                    ),
            )
            .child(
                v_flex()
                    .gap(u(6.0))
                    .child(div().text_color(p.text_secondary).child(state.t("pack.from_address")))
                    .child(
                        h_flex()
                            .gap(u(8.0))
                            .child(div().flex_1().child(
                                Input::new(&self.address).aria_label(state.t("pack.from_address")),
                            ))
                            .child(
                                button("use-address")
                                    .label(state.t("action.open"))
                                    .disabled(!has_address)
                                    .on_click(move |_, window, cx| use_address(&form, window, cx)),
                            ),
                    ),
            )
    }
}

// ---- Other versions of an installed pack -------------------------------------------------------

struct VersionsDialog {
    shell: Entity<XcVoxelShell>,
    id: String,
    installed: Option<String>,
    versions: Option<AppResult<Vec<Version>>>,
    _task: Task<()>,
}

/// List the versions of the pack an instance was made from.
pub fn open_versions(shell: &Entity<XcVoxelShell>, id: &str, window: &mut Window, cx: &mut App) {
    let launcher = backend::launcher(cx);
    let state = &shell.read(cx).state;
    let title = state.t("pack.other_version");
    let Some(inst) = state.instance(id).cloned() else {
        return;
    };
    let pack = launcher.settings(&inst).ok().and_then(|settings| settings.pack);
    let (shell, id) = (shell.clone(), id.to_string());
    let view = cx.new(|cx| VersionsDialog {
        shell,
        id,
        installed: pack.map(|pack| pack.version_id),
        versions: None,
        _task: backend::run(
            cx,
            async move { launcher.pack_versions(&inst).await },
            |this: &mut VersionsDialog, versions, _| this.versions = Some(versions),
        ),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(520.0)).child(view.clone())
    });
}

/// Colored label for versions that are not finished.
pub fn channel_badge(
    state: &LauncherState,
    channel: ReleaseChannel,
) -> Option<impl IntoElement + use<>> {
    let p = state.palette;
    match channel {
        ReleaseChannel::Release => None,
        ReleaseChannel::Beta => Some(badge(state.t("versions.beta"), p.status_warn)),
        ReleaseChannel::Alpha => Some(badge(state.t("versions.alpha"), p.status_danger)),
    }
}

impl Render for VersionsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let versions = match &self.versions {
            None => return div().pt(u(6.0)).child(skeleton::rows(4, 56.0, 0.0, p)),
            Some(Err(err)) => {
                let text = state.explain(err);
                return div().pt(u(6.0)).child(notice_box(
                    IconName::CircleAlert,
                    p.status_danger,
                    text,
                    None,
                    p,
                ));
            }
            Some(Ok(versions)) => versions,
        };
        div().pt(u(6.0)).child(
            v_flex().id("pack-versions").max_h(u(440.0)).overflow_y_scrollbar().children(
                versions.iter().map(|version| {
                    let current = self.installed.as_ref() == Some(&version.id);
                    let (shell, id, target) =
                        (self.shell.clone(), self.id.clone(), version.clone());
                    let id_text = SharedString::from(format!("pack-{}", version.id));
                    list_item(id_text, version.name.clone(), p)
                        .min_h(u(42.0))
                        .child(div().min_w_0().truncate().child(version.name.clone()))
                        .children(channel_badge(state, version.channel))
                        .when(current, |row| {
                            row.child(badge(state.t("content.installed"), p.accent_aqua))
                        })
                        .child(div().flex_1())
                        .children(version.published.map(|at| {
                            let id = SharedString::from(format!("published-{}", version.id));
                            time_ago(id, at, state)
                        }))
                        .on_click(move |_, window, cx| {
                            if !current {
                                window.close_dialog(cx);
                                update(&shell, &id, target.clone(), window, cx);
                            }
                        })
                }),
            ),
        )
    }
}

/// Install another version of a pack over an instance.
pub fn update(
    shell: &Entity<XcVoxelShell>,
    id: &str,
    version: Version,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let title = state.tf("pack.update_title", &[("version", &version.name)]);
    let (body, ok, cancel) =
        (state.t("pack.update_body"), state.t("action.install"), state.t("action.cancel"));
    let (shell, id, version) = (shell.clone(), id.to_string(), Rc::new(version));
    let start = move |window: &mut Window, cx: &mut App| {
        shell.update(cx, |shell, cx| {
            let Some(name) = shell.state.instance(&id).map(|inst| inst.name.clone()) else {
                return;
            };
            let (id, version) = (id.clone(), version.as_ref().clone());
            let mut job = shell.new_job(format!("{name} {}", version.name), Some(&id));
            job.error_title = shell.state.tf("install.failed", &[("name", &name)]);
            let for_job = id.clone();
            shell.start_job(
                job,
                |launcher, progress| async move {
                    let pack = launcher
                        .prepare_store_pack(&version.store_id, &version.project_id, &version.id)
                        .await?;
                    launcher.update_pack(&for_job, pack, progress.callback()).await
                },
                move |shell, installed, _, cx| {
                    let n = installed.manual.len();
                    if n > 0 {
                        let title = shell.state.tn("install.browser_needed", n);
                        shell.state.notify(NoticeKind::Info, title, None);
                        shell.open_instance(&id, InstanceTab::Content(ContentKind::Mod), cx);
                    } else {
                        let title = shell.state.tf("install.done", &[("name", &name)]);
                        shell.state.notify(NoticeKind::Success, title, None);
                    }
                },
                window,
                cx,
            );
        });
    };
    confirm_harmless(title, body, ok, cancel, start, window, cx);
}
