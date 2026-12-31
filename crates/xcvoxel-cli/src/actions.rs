//! What the command line and the MCP server can do. Everything answers in JSON; the command line
//! turns it into text.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use xcvoxel_app::{
    AppError, AppResult, Change, Deletion, Launcher, LogToRead, ModChange, NewInstance,
    PackOptions, Suspect,
};
use xcvoxel_core::{
    ContentType, GraphicsBackend, InstanceRecord, LoaderKind, MemoryOptions, local_time,
};
use xcvoxel_instance::index::enabled_name;
use xcvoxel_instance::{
    ContentItem, ContentKind, ContentProblem, WorldInfo, find_problems_for, logs, worlds,
};
use xcvoxel_launch::{CrashHint, CrashKind, MessageGroup, scrub_log};
use xcvoxel_net::DownloadProgress;
use xcvoxel_pack::{ExportFormat, ExportOptions, suggested_files};
use xcvoxel_store::{
    FormattedText, ManualDownload, PlannedItem, ProjectSummary, SearchQuery, StoreError, Version,
};

/// Enough of a description to understand a project.
const MAX_DESCRIPTION: usize = 6000;
const MAX_VERSIONS: usize = 20;

pub fn error(message: impl Into<String>) -> AppError {
    AppError::Other(message.into())
}

fn date(unix: i64) -> String {
    local_time(unix, "%Y-%m-%d")
}

/// Run something that reads many files without holding up other work.
async fn blocking<T: Send + 'static>(
    launcher: &Launcher,
    work: impl FnOnce(&Launcher) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let launcher = launcher.clone();
    tokio::task::spawn_blocking(move || work(&launcher))
        .await
        .map_err(|err| error(err.to_string()))?
}

// ---- Names -------------------------------------------------------------------------------------

pub fn loader(name: &str) -> AppResult<LoaderKind> {
    let wanted = name.trim().to_lowercase().replace(['-', ' '], "_");
    LoaderKind::ALL
        .into_iter()
        .find(|loader| loader.as_str() == wanted)
        .ok_or_else(|| error(format!("unknown mod loader '{name}'")))
}

pub fn content_type(name: &str) -> AppResult<ContentType> {
    let wanted = name.trim().to_lowercase().replace(['-', ' '], "_");
    ContentType::ALL
        .into_iter()
        .find(|kind| kind.as_str() == wanted.trim_end_matches('s'))
        .ok_or_else(|| error(format!("unknown kind of content '{name}'")))
}

pub fn content_kind(name: &str) -> AppResult<ContentKind> {
    ContentKind::from_content_type(content_type(name)?)
        .ok_or_else(|| error(format!("instances contain no {name}")))
}

pub fn graphics(name: &str) -> AppResult<GraphicsBackend> {
    match name.to_lowercase().as_str() {
        "auto" => Ok(GraphicsBackend::Auto),
        "vulkan" => Ok(GraphicsBackend::Vulkan),
        "opengl" => Ok(GraphicsBackend::OpenGl),
        _ => Err(error(format!("unknown graphics '{name}'"))),
    }
}

// ---- Instances ---------------------------------------------------------------------------------

fn instance_json(launcher: &Launcher, inst: &InstanceRecord) -> Value {
    json!({
        "id": inst.id,
        "name": inst.name,
        "category": inst.group_name,
        "minecraft": inst.mc_version,
        "loader": inst.loader.as_str(),
        "loaderVersion": inst.loader_version,
        "folder": launcher.game_dir(inst),
        "lastPlayed": inst.last_played_at.map(date),
        "playedMinutes": inst.playtime_secs / 60,
    })
}

pub fn list_instances(launcher: &Launcher) -> AppResult<Value> {
    let instances = launcher.instances()?;
    Ok(instances.iter().map(|inst| instance_json(launcher, inst)).collect())
}

fn problem_text(problem: &ContentProblem) -> String {
    match problem {
        ContentProblem::MissingDependency { id, needed_by, versions } => {
            format!("{needed_by} needs {id} {}, which is missing", versions.join(" or "))
        }
        ContentProblem::WrongVersion { id, needed_by, installed, versions } => {
            format!("{needed_by} needs {id} {}, installed is {installed}", versions.join(" or "))
        }
        ContentProblem::Conflict { first, second } => {
            format!("{first} does not work together with {second}")
        }
        ContentProblem::Duplicate { name, files } => {
            format!("{name} is there more than once: {}", files.join(", "))
        }
        ContentProblem::WrongLoader { name, file } => {
            format!("{name} ({file}) is made for another mod loader")
        }
        ContentProblem::WrongMinecraft { name, file, required } => {
            if required.is_empty() {
                format!("{name} ({file}) is made for another Minecraft version")
            } else {
                format!("{name} ({file}) requires Minecraft {required}")
            }
        }
    }
}

/// Everything about one instance: versions, settings, content and known problems.
pub async fn show_instance(launcher: &Launcher, name: &str) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let settings = launcher.settings(&inst)?;
    let options = settings.game.over(&launcher.config().game);
    let mut out = instance_json(launcher, &inst);
    let more = json!({
        "graphics": inst.graphics_backend.as_str(),
        "memoryMb": options.memory.max_mb,
        "java": options.java.path,
        "jvmArguments": options.arguments.java,
        "gameArguments": options.arguments.game,
        "modpack": settings.pack.map(|pack| json!({
            "name": pack.name, "version": pack.version, "store": pack.store_id,
        })),
    });
    merge(&mut out, more);
    let scanned = inst.clone();
    let content = blocking(launcher, move |launcher| {
        let counts: Map<String, Value> = ContentKind::ALL
            .into_iter()
            .map(|kind| {
                (kind.dir_name().to_string(), launcher.scan_content(&scanned, kind).len().into())
            })
            .collect();
        let mods = launcher.scan_content(&scanned, ContentKind::Mod);
        let accepted = launcher
            .settings(&scanned)
            .ok()
            .unwrap_or_default()
            .accepted_mc_versions(&scanned.mc_version);
        let problems = find_problems_for(&mods, scanned.loader, &accepted);
        let manual = launcher.manual_downloads(&scanned);
        let missing_local = launcher.missing_tracked_count(&scanned);
        Ok(json!({
            "content": counts,
            "missingLocalFiles": missing_local,
            "problems": problems.iter().map(problem_text).collect::<Vec<_>>(),
            "browserDownloads": in_browser(&manual),
        }))
    })
    .await?;
    merge(&mut out, content);
    Ok(out)
}

fn merge(into: &mut Value, more: Value) {
    if let (Some(into), Value::Object(more)) = (into.as_object_mut(), more) {
        into.extend(more);
    }
}

/// The version a name stands for. Whether it exists is checked later.
async fn minecraft(launcher: &Launcher, name: &str) -> AppResult<String> {
    Ok(match name.trim() {
        "latest" => launcher.minecraft_versions().await?.latest.release,
        version => version.to_string(),
    })
}

#[derive(Debug, Clone, Default)]
pub struct Create {
    pub name: String,
    /// Empty for the newest release.
    pub minecraft: String,
    pub loader: String,
    pub loader_version: Option<String>,
    pub category: String,
}

pub async fn create_instance(launcher: &Launcher, create: Create) -> AppResult<Value> {
    let loader = match create.loader.as_str() {
        "" => LoaderKind::Vanilla,
        name => loader(name)?,
    };
    let mc_version = match create.minecraft.trim() {
        "" => minecraft(launcher, "latest").await?,
        name => minecraft(launcher, name).await?,
    };
    launcher.check_versions(&mc_version, loader, create.loader_version.as_deref()).await?;
    let inst = launcher.create_instance(NewInstance {
        name: create.name,
        mc_version,
        loader,
        loader_version: create.loader_version,
        group: create.category,
        ..NewInstance::default()
    })?;
    Ok(instance_json(launcher, &inst))
}

/// Changes to an instance. What is `None` stays as it is.
#[derive(Debug, Clone, Default)]
pub struct Configure {
    pub name: Option<String>,
    pub minecraft: Option<String>,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    pub graphics: Option<String>,
    pub memory_mb: Option<u32>,
    /// Path of a Java executable, or empty for the automatic choice.
    pub java: Option<String>,
    pub jvm_arguments: Option<String>,
    pub game_arguments: Option<String>,
}

pub async fn configure(launcher: &Launcher, name: &str, change: Configure) -> AppResult<Value> {
    let mut inst = launcher.find_instance(name)?;
    // Everything is checked before anything is saved.
    let name = change.name.map(|name| name.trim().to_string()).filter(|name| !name.is_empty());
    let backend = change.graphics.as_deref().map(graphics).transpose()?;
    let new_loader = change.loader.as_deref().map_or(Ok(inst.loader), loader)?;
    let mc_version = match &change.minecraft {
        Some(name) => minecraft(launcher, name).await?,
        None => inst.mc_version.clone(),
    };
    // A build belongs to one loader and one Minecraft version.
    let same = new_loader == inst.loader && mc_version == inst.mc_version;
    let build = change.loader_version.or_else(|| inst.loader_version.clone().filter(|_| same));
    let mut switched_off = Vec::new();
    if !same || build != inst.loader_version {
        launcher.check_versions(&mc_version, new_loader, build.as_deref()).await?;
        (inst, switched_off) = launcher.change_version(&inst.id, &mc_version, new_loader, build)?;
    }
    let guard = launcher.hold(&inst.id)?;
    if name.is_some() || backend.is_some() {
        inst = launcher.edit_instance(&inst.id, |inst| {
            inst.name = name.unwrap_or_else(|| inst.name.clone());
            inst.graphics_backend = backend.unwrap_or(inst.graphics_backend);
        })?;
    }
    let mut settings = launcher.settings(&inst)?;
    let before = settings.clone();
    // An instance only gets its own copy of what is changed.
    let mut options = settings.game.over(&launcher.config().game);
    if let Some(memory) = change.memory_mb {
        options.memory = MemoryOptions::up_to(memory);
        settings.game.memory = (memory > 0).then(Default::default);
    }
    if let Some(java) = change.java {
        options.java.path = Some(PathBuf::from(&java));
        settings.game.java = (!java.is_empty()).then(Default::default);
    }
    if change.jvm_arguments.is_some() || change.game_arguments.is_some() {
        settings.game.arguments.get_or_insert_default();
    }
    if let Some(arguments) = change.jvm_arguments {
        options.arguments.java = arguments;
    }
    if let Some(arguments) = change.game_arguments {
        options.arguments.game = arguments;
    }
    settings.game.store(&options);
    if settings != before {
        launcher.save_settings(&inst, &settings)?;
    }
    drop(guard);
    let mut out = show_instance(launcher, &inst.id).await?;
    if !switched_off.is_empty() {
        merge(&mut out, json!({ "switchedOffComponents": switched_off }));
    }
    Ok(out)
}

// ---- Content -----------------------------------------------------------------------------------

fn item_json(item: &ContentItem) -> Value {
    let tracked = item.tracked.as_ref();
    json!({
        "kind": item.kind.content_type().as_str(),
        "name": item.title(),
        "version": item.version(),
        "enabled": item.enabled,
        "file": item.file_name,
        "modId": item.meta.as_ref().map(|meta| &meta.id),
        "store": tracked.map(|file| &file.store_id),
        "project": tracked.map(|file| &file.project_id),
        "keepsVersion": tracked.is_some_and(|file| file.pinned),
    })
}

/// Files the user has to fetch.
fn in_browser(files: &[ManualDownload]) -> Value {
    files.iter().map(|file| json!({ "file": file.file_name, "page": file.page_url })).collect()
}

fn kinds(kind: Option<&str>) -> AppResult<Vec<ContentKind>> {
    Ok(match kind {
        Some(kind) => vec![content_kind(kind)?],
        None => ContentKind::ALL.to_vec(),
    })
}

async fn items_of(
    launcher: &Launcher,
    inst: &InstanceRecord,
    kind: Option<&str>,
) -> AppResult<Vec<ContentItem>> {
    let (kinds, inst) = (kinds(kind)?, inst.clone());
    blocking(launcher, move |launcher| {
        Ok(kinds.into_iter().flat_map(|kind| launcher.scan_content(&inst, kind)).collect())
    })
    .await
}

pub async fn list_content(launcher: &Launcher, name: &str, kind: Option<&str>) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let items = items_of(launcher, &inst, kind).await?;
    Ok(items.iter().map(item_json).collect())
}

/// Find installed files by file name, mod id or title.
fn pick_items(items: Vec<ContentItem>, wanted: &[String]) -> AppResult<Vec<ContentItem>> {
    let mut picked: Vec<ContentItem> = Vec::new();
    for name in wanted {
        let plain = name.trim_end_matches(".disabled");
        let is_wanted = |item: &&ContentItem| {
            item.file_name.trim_end_matches(".disabled").eq_ignore_ascii_case(plain)
                || item.title().eq_ignore_ascii_case(plain)
                || item.meta.as_ref().is_some_and(|meta| meta.id.eq_ignore_ascii_case(plain))
        };
        let item = items
            .iter()
            .find(is_wanted)
            .ok_or_else(|| error(format!("'{name}' is not installed")))?;
        if picked.iter().all(|known| known.path != item.path) {
            picked.push(item.clone());
        }
    }
    Ok(picked)
}

pub async fn set_enabled(
    launcher: &Launcher,
    name: &str,
    files: &[String],
    enabled: bool,
) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let items = pick_items(items_of(launcher, &inst, None).await?, files)?;
    let changed: Vec<_> = items.iter().map(|item| enabled_name(&item.file_name).into()).collect();
    launcher.switch_content(&inst, items, enabled).await?;
    Ok(json!({ "files": Value::Array(changed), "enabled": enabled }))
}

pub async fn remove_content(launcher: &Launcher, name: &str, files: &[String]) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let items = pick_items(items_of(launcher, &inst, None).await?, files)?;
    let removed: Vec<_> = items.iter().map(|item| item.file_name.clone()).collect();
    launcher.remove_content(&inst, items, Deletion::Recycle).await?;
    Ok(json!({ "movedToRecycleBin": removed }))
}

pub async fn check_updates(
    launcher: &Launcher,
    name: &str,
    kind: Option<&str>,
) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let (mut updates, mut held_back, mut errors) = (Vec::new(), Map::new(), Vec::new());
    for kind in kinds(kind)? {
        let found = launcher.check_updates(&inst, kind).await?;
        updates.extend(found.updates.iter().map(|update| {
            json!({
                "name": update.tracked.name,
                "file": update.file_name,
                "installed": update.tracked.version_name,
                "newest": update.version.name,
            })
        }));
        held_back.extend(found.held_back.into_iter().map(|(file, other)| (file, other.into())));
        errors.extend(found.errors);
    }
    let pack = launcher.pack_update(&inst).await.ok().flatten().map(|version| version.name);
    Ok(json!({
        "updates": updates,
        "heldBackFor": held_back,
        "modpackUpdate": pack,
        "errors": errors,
    }))
}

pub async fn update_content<P>(
    launcher: &Launcher,
    name: &str,
    files: &[String],
    on_progress: P,
) -> AppResult<Value>
where
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let inst = launcher.find_instance(name)?;
    // Nobody has to wait for the stores to hear that it does not work now.
    drop(launcher.hold(&inst.id)?);
    let wanted = pick_items(items_of(launcher, &inst, None).await?, files)?;
    let mut items: Vec<PlannedItem> = Vec::new();
    let mut errors = Vec::new();
    for kind in ContentKind::ALL {
        let found = launcher.check_updates(&inst, kind).await?;
        errors.extend(found.errors);
        let mut updates = found.updates;
        if !files.is_empty() {
            updates.retain(|update| wanted.iter().any(|item| item.file_name == update.file_name));
        }
        if updates.is_empty() {
            continue;
        }
        let plan = launcher.plan_updates(&inst, kind.content_type(), updates).await?;
        for item in plan.items {
            let version = &item.version;
            let is_same = |known: &PlannedItem| {
                known.version.store_id == version.store_id
                    && known.version.project_id == version.project_id
            };
            // Things of two kinds can need the same mod.
            if !items.iter().any(is_same) {
                items.push(item);
            }
        }
    }
    let report = launcher.install_content(&inst, &items, on_progress).await?;
    Ok(json!({
        "installed": report.installed.iter().map(|(_, file)| file).collect::<Vec<_>>(),
        "downloadInBrowser": in_browser(&report.manual),
        "notInstalled": report.left_out.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "errors": errors,
    }))
}

// ---- Stores ------------------------------------------------------------------------------------

fn project_json(project: &ProjectSummary) -> Value {
    json!({
        "store": project.store_id,
        "project": project.id,
        "slug": project.slug,
        "title": project.title,
        "author": project.author,
        "kind": project.content_type.as_str(),
        "summary": project.summary,
        "downloads": project.downloads,
        "updated": project.updated.map(date),
        "page": project.page_url,
    })
}

#[derive(Debug, Clone, Default)]
pub struct Search {
    pub text: String,
    /// Empty for mods.
    pub kind: String,
    pub minecraft: Option<String>,
    pub loader: Option<String>,
    /// Only show what works with this instance.
    pub instance: Option<String>,
    pub store: Option<String>,
    pub limit: usize,
}

pub async fn search(launcher: &Launcher, search: Search) -> AppResult<Value> {
    let kind = if search.kind.is_empty() { ContentType::Mod } else { content_type(&search.kind)? };
    let mut query = SearchQuery::new(kind);
    query.text = search.text;
    query.limit = search.limit.clamp(1, 50);
    if let Some(name) = &search.instance {
        let target = launcher.target_of(&launcher.find_instance(name)?);
        query.mc_versions = target.all_mc_versions().into_iter().map(str::to_string).collect();
        query.loaders = target.loaders;
    }
    if let Some(version) = search.minecraft {
        query.mc_versions = vec![version];
    }
    if let Some(name) = &search.loader {
        query.loaders = vec![loader(name)?];
    }
    let registry = launcher.registry();
    if let Some(store) = &search.store {
        registry.get(store)?;
    }
    let found = registry.search(&query, search.store.as_deref()).await;
    if found.hits.is_empty()
        && let Some(failed) = found.stores.into_iter().find_map(|store| store.error)
    {
        return Err(failed.into());
    }
    Ok(found.hits.iter().map(|hit| project_json(&hit.project)).collect())
}

fn version_json(version: &Version) -> Value {
    json!({
        "version": version.id,
        "name": version.name,
        "minecraft": version.mc_versions,
        "loaders": version.loaders.iter().map(|loader| loader.as_str()).collect::<Vec<_>>(),
        "published": version.published.map(date),
    })
}

/// The store that was named, or the first one that knows the project.
async fn find_project(
    launcher: &Launcher,
    store: Option<&str>,
    project: &str,
) -> AppResult<xcvoxel_store::ProjectDetails> {
    let registry = launcher.registry();
    if let Some(store) = store {
        return Ok(registry.get(store)?.project(project).await?);
    }
    let mut last = error(format!("no store knows '{project}'"));
    for store in registry.all() {
        match store.project(project).await {
            Ok(details) => return Ok(details),
            Err(StoreError::NotFound(_) | StoreError::Unsupported(_)) => {}
            Err(err) => last = err.into(),
        }
    }
    Err(last)
}

pub async fn show_project(
    launcher: &Launcher,
    store: Option<&str>,
    project: &str,
    instance: Option<&str>,
) -> AppResult<Value> {
    let target = match instance {
        Some(name) => launcher.target_of(&launcher.find_instance(name)?),
        None => Default::default(),
    };
    let details = find_project(launcher, store, project).await?;
    let summary = &details.summary;
    let registry = launcher.registry();
    let versions = registry
        .get(&summary.store_id)?
        .versions(&summary.id, summary.content_type, &target)
        .await?;
    let (FormattedText::Markdown(body) | FormattedText::Html(body)) = &details.body;
    let mut out = project_json(summary);
    let more = json!({
        "license": details.license,
        "description": body.chars().take(MAX_DESCRIPTION).collect::<String>(),
        "versions": versions.iter().take(MAX_VERSIONS).map(version_json).collect::<Vec<_>>(),
    });
    merge(&mut out, more);
    Ok(out)
}

#[derive(Debug, Clone, Default)]
pub struct Install {
    pub instance: String,
    pub project: String,
    pub store: Option<String>,
    pub version: Option<String>,
    /// Also install when mods do not get along or a dependency is missing.
    pub force: bool,
}

pub async fn install<P>(launcher: &Launcher, want: Install, on_progress: P) -> AppResult<Value>
where
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let inst = launcher.find_instance(&want.instance)?;
    drop(launcher.hold(&inst.id)?);
    let project = find_project(launcher, want.store.as_deref(), &want.project).await?.summary;
    let version = match &want.version {
        Some(version) => {
            let registry = launcher.registry();
            let store = registry.get(&project.store_id)?;
            Some(store.version(&project.id, project.content_type, version).await?)
        }
        None => None,
    };
    let plan = launcher.plan_content(&inst, vec![(project, version)]).await?;
    let mut warnings: Vec<String> = plan
        .conflicts
        .iter()
        .map(|(new, installed)| format!("{new} does not work together with {installed}"))
        .collect();
    warnings.extend(plan.unresolved.iter().map(|missing| {
        format!("{} needs {}, which has no fitting version", missing.needed_by, missing.name)
    }));
    if !warnings.is_empty() && !want.force {
        return Err(error(format!("nothing was installed: {}", warnings.join("; "))));
    }
    let report = launcher.install_content(&inst, &plan.items, on_progress).await?;
    Ok(json!({
        "installed": report.installed.iter().map(|(_, file)| file).collect::<Vec<_>>(),
        "downloadInBrowser": in_browser(&report.manual),
        "notInstalled": report.left_out.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "warnings": warnings,
    }))
}

// ---- Modpacks ----------------------------------------------------------------------------------

/// Make an instance from a pack file, a folder, the address of a `pack.toml`, or a project of a
/// store written as `store:project`.
pub async fn import_pack<P>(
    launcher: &Launcher,
    source: &str,
    name: String,
    category: String,
    on_progress: P,
) -> AppResult<Value>
where
    P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
{
    let from_store = source
        .split_once(':')
        .filter(|(store, _)| launcher.registry().get(store).is_ok() && !Path::new(source).exists());
    let pack = match from_store {
        Some((store, project)) => {
            let project = find_project(launcher, Some(store), project).await?.summary;
            let version = launcher.newest_version(None, &project).await?;
            launcher.prepare_store_pack(store, &project.id, &version.id).await?
        }
        None => launcher.read_pack(source).await?,
    };
    let options = PackOptions { name, group: category, ..PackOptions::default() };
    let (inst, installed) = launcher.install_pack(pack, options, on_progress).await?;
    let mut out = instance_json(launcher, &inst);
    merge(&mut out, json!({ "downloadInBrowser": in_browser(&installed.manual) }));
    Ok(out)
}

pub async fn export(
    launcher: &Launcher,
    name: &str,
    format: ExportFormat,
    version: String,
    target: PathBuf,
) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let files = suggested_files(&launcher.game_dir(&inst));
    let options = ExportOptions {
        format,
        name: inst.name.clone(),
        version,
        summary: String::new(),
        selected: files.into_iter().filter(|(_, wanted)| *wanted).map(|(file, _)| file).collect(),
    };
    launcher.export_instance(&inst, options, target.clone()).await?;
    Ok(json!({ "file": target }))
}

// ---- Worlds and logs ---------------------------------------------------------------------------

pub fn list_worlds(launcher: &Launcher, name: &str) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let worlds = worlds::list_worlds(&launcher.game_dir(&inst));
    Ok(worlds
        .iter()
        .map(|world| {
            json!({
                "folder": world.folder,
                "name": world.name,
                "minecraft": world.mc_version,
                "lastPlayed": world.last_played.map(date),
                "hardcore": world.hardcore,
                "seed": world.seed.map(|seed| seed.to_string()),
            })
        })
        .collect())
}

/// A world by its folder or name.
pub fn find_world(launcher: &Launcher, inst: &InstanceRecord, world: &str) -> AppResult<WorldInfo> {
    worlds::list_worlds(&launcher.game_dir(inst))
        .into_iter()
        .find(|known| known.folder == world || known.name == world)
        .ok_or_else(|| error(format!("there is no world '{world}'")))
}

/// Without a target, the backup is one of those the window shows.
pub async fn back_up_world(
    launcher: &Launcher,
    name: &str,
    world: &str,
    target: Option<PathBuf>,
) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let world = find_world(launcher, &inst, world)?.path;
    let file = match target {
        Some(file) => {
            if let Some(folder) = file.parent() {
                std::fs::create_dir_all(folder).map_err(|err| error(err.to_string()))?;
            }
            launcher.back_up_world_to(&inst.id, world, file.clone()).await?;
            file
        }
        None => launcher.back_up_world(&inst.id, world).await?.path,
    };
    Ok(json!({ "file": file }))
}

pub fn crash_json(hint: &CrashHint) -> Value {
    let cause = match &hint.kind {
        CrashKind::VulkanDriver => {
            "the Vulkan driver crashed; switch the graphics to opengl".into()
        }
        CrashKind::GraphicsDriver => "the graphics driver crashed or offers no OpenGL".into(),
        CrashKind::JavaTooOld { needed } => format!("Java {needed} or newer is needed"),
        CrashKind::OutOfMemory => "the game ran out of memory; raise memoryMb".into(),
        CrashKind::InvalidMemory => "Java could not reserve that much memory".into(),
        CrashKind::InvalidJavaOption { option } => format!("Java does not know '{option}'"),
        CrashKind::MissingNatives => "a system library is missing".into(),
        CrashKind::MissingMods { ids } => format!("mods are missing: {}", ids.join(", ")),
        CrashKind::DuplicateMod { id } => format!("the mod '{id}' is installed twice"),
        CrashKind::IncompatibleMods { advice } if advice.is_empty() => {
            "some mods do not work together".into()
        }
        CrashKind::IncompatibleMods { advice } => {
            format!("some mods do not work together; {}", advice.join("; "))
        }
        CrashKind::MixinFailed { mod_id } => {
            format!("the mod '{mod_id}' could not change the game")
        }
        CrashKind::ModCrashed { name } => format!("the mod '{name}' crashed"),
        CrashKind::WrongVersion { class, used_by, part_of } => {
            let user = used_by.as_deref().unwrap_or("a mod");
            let part = part_of.as_deref().unwrap_or("something else");
            format!("{user} does not fit the installed version of {part}, see {class}")
        }
        CrashKind::BrokenEntity { name, place } | CrashKind::BrokenBlock { name, place } => {
            format!("{name} at {place} crashes the world")
        }
        CrashKind::HungAtExit { threads } => {
            format!("the game hung while closing, still running: {}", threads.join(", "))
        }
        CrashKind::Hung => "the world stood still for too long".into(),
        CrashKind::DiskFull => "the drive is full".into(),
        CrashKind::NoAccess { path } => format!("the game may not use {path}"),
        CrashKind::JavaBroken { in_g1: true } => {
            "Java itself crashed in its garbage collector G1; use ZGC".into()
        }
        CrashKind::JavaBroken { in_g1: false } => "Java itself crashed".into(),
        CrashKind::NativeCode { module } => format!("{module} crashed inside the game"),
        CrashKind::Vanished => "a driver or another program ended the game".into(),
    };
    json!({ "cause": cause, "evidence": hint.evidence })
}

/// Take tokens, names of users and addresses out of everything a game wrote.
pub fn without_secrets(value: Value) -> Value {
    match value {
        Value::String(text) => scrub_log(&text, &[]).into(),
        Value::Array(list) => list.into_iter().map(without_secrets).collect(),
        Value::Object(map) => {
            map.into_iter().map(|(key, value)| (key, without_secrets(value))).collect()
        }
        other => other,
    }
}

/// The end of a log, the newest one unless a file is named, and what it says about problems.
pub async fn read_log(
    launcher: &Launcher,
    name: &str,
    file: Option<String>,
    lines: usize,
) -> AppResult<Value> {
    let inst = launcher.find_instance(name)?;
    let game_dir = launcher.game_dir(&inst);
    let (log, names, all) = blocking(launcher, move |_| {
        let logs = logs::list_logs(&game_dir);
        let names: Vec<_> = logs.iter().map(|log| log.name.clone()).take(MAX_VERSIONS).collect();
        let mut logs = logs.into_iter();
        let log = match &file {
            Some(file) => logs.find(|log| log.name == *file),
            None => logs.next(),
        };
        let Some(log) = log else {
            return Err(error(match file {
                Some(file) => format!("there is no log '{file}'"),
                None => "this instance has no log yet".into(),
            }));
        };
        let text = logs::read_log(&log.path)?;
        Ok((log, names, text.lines().map(str::to_string).collect::<Vec<_>>()))
    })
    .await?;
    let tail = all[all.len().saturating_sub(lines)..].to_vec();
    let to_read = LogToRead { lines: all, file: Some(log.clone()), ..LogToRead::default() };
    let found = launcher.diagnose(&inst, to_read).await?;
    let suspect = |one: &Suspect| json!({ "mod": one.name, "id": one.id, "likely": one.is_likely });
    let change = |one: &ModChange| match &one.change {
        Change::Added => format!("{} is new", one.name),
        Change::Removed => format!("{} was removed", one.name),
        Change::Updated { from, to } => format!("{} was updated from {from} to {to}", one.name),
    };
    let messages = found.messages.iter().filter(|(message, _)| !message.is_harmless);
    let message = |(message, owner): &(MessageGroup, Option<String>)| {
        let line = message.line + 1;
        json!({ "text": message.text, "count": message.count, "line": line, "mod": owner })
    };
    Ok(without_secrets(json!({
        "file": log.name,
        "date": date(log.modified),
        "crashed": found.crashed,
        "likelyCrash": found.causes.first().map(crash_json),
        "otherCauses": found.causes.iter().skip(1).map(crash_json).collect::<Vec<_>>(),
        "suspectedMods": found.suspects.iter().map(suspect).collect::<Vec<_>>(),
        "changedSinceLastGoodGame": found.changes.iter().map(change).collect::<Vec<_>>(),
        "problems": messages.take(MAX_VERSIONS).map(message).collect::<Vec<_>>(),
        "otherLogs": names,
        "lines": tail,
    })))
}
