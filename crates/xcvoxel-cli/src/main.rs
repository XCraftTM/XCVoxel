//! Look after Minecraft instances and start them without a window.

mod actions;
mod mcp;
mod tools;

use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use xcvoxel_app::stores::StoreProblem;
use xcvoxel_app::{
    AppResult, Assistant, Deletion, LaunchRequest, Launcher, Part, set_in_terminals,
};
use xcvoxel_core::{LauncherPaths, StoreTrustTier};
use xcvoxel_instance::JarUse;
use xcvoxel_launch::{LaunchEvent, LogStream, QuickPlay};
use xcvoxel_net::DownloadProgress;
use xcvoxel_pack::ExportFormat;

use crate::actions::{Configure, Create, Install, Search, error};

#[derive(Parser)]
#[command(name = "xcvoxel-cli", version, about, arg_required_else_help = true)]
struct Cli {
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    /// Use another data folder.
    #[arg(long, global = true, value_name = "FOLDER")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List all instances.
    List,
    /// Show settings, content and problems of an instance.
    Show { instance: String },
    /// Create an instance.
    Create(CreateArgs),
    /// Change versions or settings of an instance.
    Set(SetArgs),
    /// Start an instance and print its log until it ends.
    Launch(LaunchArgs),
    /// Take an instance out of the library.
    Delete {
        instance: String,
        /// Also move its folder to the recycle bin.
        #[arg(long)]
        files: bool,
    },
    /// List mods, resource packs, shaders and data packs.
    Content {
        instance: String,
        /// Only mod, resource_pack, shader or data_pack.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Search the stores.
    Search(SearchArgs),
    /// Install a mod or pack with everything it needs.
    Install(InstallArgs),
    /// Update content of an instance.
    Update {
        instance: String,
        /// Only these files; everything when left out.
        files: Vec<String>,
        /// Only show what is newer.
        #[arg(long)]
        check: bool,
    },
    /// Switch mods or packs on.
    Enable { instance: String, files: Vec<String> },
    /// Switch mods or packs off without deleting them.
    Disable { instance: String, files: Vec<String> },
    /// Move mods or packs to the recycle bin.
    Remove { instance: String, files: Vec<String> },
    /// Manage what an instance is put together from besides Minecraft and its loader.
    #[command(subcommand)]
    Component(ComponentCommand),
    /// Create an instance from a modpack.
    Import {
        /// File, folder, address of a pack.toml, or store:project.
        source: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long, default_value = "")]
        category: String,
    },
    /// Write an instance to a modpack file.
    Export {
        instance: String,
        target: PathBuf,
        #[arg(long, value_enum, default_value_t = Format::Mrpack)]
        format: Format,
        #[arg(long, default_value = "1.0.0")]
        version: String,
    },
    /// List singleplayer worlds.
    Worlds { instance: String },
    /// Pack a world into a ZIP file.
    Backup { instance: String, world: String, target: Option<PathBuf> },
    /// Show the end of a log and the likely cause of a crash.
    Log {
        instance: String,
        /// Name of a log, the newest when left out.
        file: Option<String>,
        #[arg(long, default_value_t = 60)]
        lines: usize,
    },
    /// Find and install Java.
    #[command(subcommand)]
    Java(JavaCommand),
    /// Manage accounts.
    #[command(subcommand)]
    Account(AccountCommand),
    /// Manage stores.
    #[command(subcommand)]
    Store(StoreCommand),
    /// Serve AI assistants over the Model Context Protocol on standard input and output.
    Mcp,
    /// Take the launcher out of AI assistants and terminals. The uninstaller does this.
    #[command(hide = true)]
    Disconnect,
}

#[derive(Subcommand)]
enum ComponentCommand {
    List {
        instance: String,
    },
    /// Add OptiFine, Java agents, JARs that belong inside Minecraft's own, or JSON components.
    Add {
        instance: String,
        file: PathBuf,
        /// Use the JAR instead of Minecraft's own.
        #[arg(long)]
        replace_game: bool,
    },
    /// Copy a published part into the instance, where its file can be changed.
    Customize {
        instance: String,
        #[arg(value_enum)]
        part: GamePart,
    },
    Remove {
        instance: String,
        name: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum GamePart {
    Lwjgl,
    Minecraft,
    Loader,
}

#[derive(Args)]
struct CreateArgs {
    /// Minecraft version, the newest release when left out.
    #[arg(default_value = "latest")]
    minecraft: String,
    #[arg(long, default_value = "")]
    name: String,
    /// fabric, neoforge, forge, quilt, ...
    #[arg(long, default_value = "")]
    loader: String,
    #[arg(long)]
    loader_version: Option<String>,
    #[arg(long, default_value = "")]
    category: String,
}

#[derive(Args)]
struct SetArgs {
    instance: String,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    minecraft: Option<String>,
    #[arg(long)]
    loader: Option<String>,
    #[arg(long)]
    loader_version: Option<String>,
    /// auto, vulkan or opengl.
    #[arg(long)]
    graphics: Option<String>,
    /// Memory in MB, 0 for the launcher's default.
    #[arg(long)]
    memory: Option<u32>,
    /// Path of a Java executable, empty for the automatic choice.
    #[arg(long)]
    java: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    jvm_args: Option<String>,
    #[arg(long, allow_hyphen_values = true)]
    game_args: Option<String>,
}

#[derive(Args)]
struct LaunchArgs {
    instance: String,
    /// Folder name of a world to open right away.
    #[arg(long, conflicts_with = "server")]
    world: Option<String>,
    /// Address of a server to join right away.
    #[arg(long)]
    server: Option<String>,
    /// Name of the account to play with.
    #[arg(long)]
    account: Option<String>,
}

#[derive(Args)]
struct SearchArgs {
    query: Vec<String>,
    /// mod, modpack, resource_pack, shader, data_pack or plugin.
    #[arg(long, default_value = "mod")]
    kind: String,
    #[arg(long)]
    minecraft: Option<String>,
    #[arg(long)]
    loader: Option<String>,
    /// Only show what works with this instance.
    #[arg(long = "for", value_name = "INSTANCE")]
    instance: Option<String>,
    #[arg(long)]
    store: Option<String>,
    #[arg(long, default_value_t = 10)]
    limit: usize,
}

#[derive(Args)]
struct InstallArgs {
    instance: String,
    /// Id or slug of the project.
    project: String,
    /// Store to use; all are asked when left out.
    #[arg(long)]
    store: Option<String>,
    /// Id of a version, the newest fitting one when left out.
    #[arg(long)]
    version: Option<String>,
    /// Install in spite of conflicts or missing dependencies.
    #[arg(long)]
    force: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Mrpack,
    Xcvpack,
    Prism,
    Packwiz,
}

#[derive(Subcommand)]
enum JavaCommand {
    /// List Java versions on this computer.
    List,
    /// Install a Java version for the launcher.
    Install { major: u32 },
}

#[derive(Subcommand)]
enum AccountCommand {
    List,
    /// Sign in with Microsoft.
    Login,
    /// Add an account for singleplayer.
    Offline {
        name: String,
    },
    /// Play with this account from now on.
    Use {
        name: String,
    },
    Remove {
        name: String,
    },
}

#[derive(Subcommand)]
enum StoreCommand {
    List,
    /// Add a store by its address.
    Add {
        address: String,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    /// Remove a store you added.
    Remove {
        id: String,
    },
    /// Save the access key of a store. It is read from standard input.
    Key {
        id: String,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    // Standard output belongs to the result.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    match run(cli).await {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> AppResult<ExitCode> {
    if matches!(cli.command, Command::Disconnect) {
        for assistant in Assistant::all().iter().filter(|assistant| assistant.connected) {
            assistant.connect(false)?;
        }
        set_in_terminals(false).map_err(|err| error(err.to_string()))?;
        return Ok(ExitCode::SUCCESS);
    }
    let paths = match cli.data_dir {
        Some(folder) => LauncherPaths::from_root(folder, false),
        None => LauncherPaths::detect()?,
    };
    let launcher = Launcher::open(paths)?;
    let show = Printer { json: cli.json };
    match cli.command {
        Command::Disconnect => {}
        Command::Mcp => mcp::serve(launcher).await.map_err(|err| error(err.to_string()))?,
        Command::Launch(args) => return launch(&launcher, args).await,
        Command::List => show.table(
            &actions::list_instances(&launcher)?,
            &["name", "minecraft", "loader", "category", "lastPlayed"],
        ),
        Command::Show { instance } => {
            show.facts(&actions::show_instance(&launcher, &instance).await?);
        }
        Command::Create(args) => {
            let create = Create {
                name: args.name,
                minecraft: args.minecraft,
                loader: args.loader,
                loader_version: args.loader_version,
                category: args.category,
            };
            show.facts(&actions::create_instance(&launcher, create).await?);
        }
        Command::Set(args) => {
            let change = Configure {
                name: args.name,
                minecraft: args.minecraft,
                loader: args.loader,
                loader_version: args.loader_version,
                graphics: args.graphics,
                memory_mb: args.memory,
                java: args.java,
                jvm_arguments: args.jvm_args,
                game_arguments: args.game_args,
            };
            show.facts(&actions::configure(&launcher, &args.instance, change).await?);
        }
        Command::Delete { instance, files } => {
            let inst = launcher.find_instance(&instance)?;
            launcher.delete_instance(&inst.id, files.then_some(Deletion::Recycle)).await?;
            show.facts(&json!({ "deleted": inst.name, "filesToo": files }));
        }
        Command::Content { instance, kind } => show.table(
            &actions::list_content(&launcher, &instance, kind.as_deref()).await?,
            &["kind", "name", "version", "enabled", "file"],
        ),
        Command::Search(args) => {
            let search = Search {
                text: args.query.join(" "),
                kind: args.kind,
                minecraft: args.minecraft,
                loader: args.loader,
                instance: args.instance,
                store: args.store,
                limit: args.limit,
            };
            show.table(
                &actions::search(&launcher, search).await?,
                &["slug", "title", "author", "downloads", "store"],
            );
        }
        Command::Install(args) => {
            let install = Install {
                instance: args.instance,
                project: args.project,
                store: args.store,
                version: args.version,
                force: args.force,
            };
            show.facts(&actions::install(&launcher, install, progress()).await?);
        }
        Command::Update { instance, files, check } => {
            if check {
                show.facts(&actions::check_updates(&launcher, &instance, None).await?);
            } else {
                let done = actions::update_content(&launcher, &instance, &files, progress());
                show.facts(&done.await?);
            }
        }
        Command::Enable { instance, files } => {
            show.facts(&actions::set_enabled(&launcher, &instance, &files, true).await?);
        }
        Command::Disable { instance, files } => {
            show.facts(&actions::set_enabled(&launcher, &instance, &files, false).await?);
        }
        Command::Remove { instance, files } => {
            show.facts(&actions::remove_content(&launcher, &instance, &files).await?);
        }
        Command::Import { source, name, category } => {
            let done = actions::import_pack(&launcher, &source, name, category, progress());
            show.facts(&done.await?);
        }
        Command::Export { instance, target, format, version } => {
            let format = match format {
                Format::Mrpack => ExportFormat::Mrpack,
                Format::Xcvpack => ExportFormat::XcvPack,
                Format::Prism => ExportFormat::Prism,
                Format::Packwiz => ExportFormat::Packwiz,
            };
            show.facts(&actions::export(&launcher, &instance, format, version, target).await?);
        }
        Command::Worlds { instance } => show.table(
            &actions::list_worlds(&launcher, &instance)?,
            &["folder", "name", "minecraft", "lastPlayed"],
        ),
        Command::Backup { instance, world, target } => {
            show.facts(&actions::back_up_world(&launcher, &instance, &world, target).await?);
        }
        Command::Log { instance, file, lines } => {
            let log = actions::read_log(&launcher, &instance, file, lines).await?;
            show.log(&log);
        }
        Command::Java(command) => java(&launcher, command, show).await?,
        Command::Account(command) => account(&launcher, command, show).await?,
        Command::Store(command) => store(&launcher, command, show).await?,
        Command::Component(command) => component(&launcher, command, show).await?,
    }
    Ok(ExitCode::SUCCESS)
}

async fn component(launcher: &Launcher, command: ComponentCommand, show: Printer) -> AppResult<()> {
    let (ComponentCommand::List { instance }
    | ComponentCommand::Add { instance, .. }
    | ComponentCommand::Customize { instance, .. }
    | ComponentCommand::Remove { instance, .. }) = &command;
    let inst = launcher.find_instance(instance)?;
    match command {
        ComponentCommand::List { .. } => {}
        ComponentCommand::Add { file, replace_game: true, .. } => {
            launcher.add_jar(&inst, &file, JarUse::InsteadOfGame)?;
        }
        ComponentCommand::Add { file, .. } => {
            launcher.add_component(&inst, file, progress()).await?;
        }
        ComponentCommand::Customize { part, .. } => {
            let part = match part {
                GamePart::Lwjgl => Part::Lwjgl,
                GamePart::Minecraft => Part::Minecraft,
                GamePart::Loader => Part::Loader,
            };
            launcher.customize(&inst, part).await?;
        }
        ComponentCommand::Remove { name, .. } => {
            let all = launcher.components(&inst)?;
            let found = all.iter().find(|component| component.patch.name == name);
            let found = found.ok_or_else(|| error(format!("there is no component '{name}'")))?;
            launcher.remove_component(&inst, &found.patch.file, Deletion::Recycle).await?;
        }
    }
    let all = launcher.components(&inst)?;
    let list: Value = all
        .iter()
        .map(|component| {
            json!({
                "name": component.patch.name,
                "version": component.version,
                "enabled": component.patch.enabled,
                "file": component.patch.file,
            })
        })
        .collect();
    show.table(&list, &["name", "version", "enabled", "file"]);
    Ok(())
}

async fn java(launcher: &Launcher, command: JavaCommand, show: Printer) -> AppResult<()> {
    match command {
        JavaCommand::List => {
            let found = launcher.java_installations().await?;
            let list: Value = found
                .iter()
                .map(|java| {
                    json!({
                        "major": java.major,
                        "version": java.version_string,
                        "vendor": java.vendor,
                        "path": java.path,
                    })
                })
                .collect();
            show.table(&list, &["major", "version", "vendor", "path"]);
        }
        JavaCommand::Install { major } => {
            let java = launcher.install_java(major, progress()).await?;
            show.facts(&json!({ "version": java.version_string, "path": java.path }));
        }
    }
    Ok(())
}

async fn account(launcher: &Launcher, command: AccountCommand, show: Printer) -> AppResult<()> {
    let accounts = launcher.accounts();
    let find = |name: &str| {
        let all = accounts.list_accounts()?;
        let found = all.into_iter().find(|account| account.username.eq_ignore_ascii_case(name));
        found.ok_or_else(|| error(format!("there is no account '{name}'")))
    };
    match command {
        AccountCommand::List => {}
        AccountCommand::Login => {
            launcher
                .sign_in(|prompt| {
                    eprintln!("Open {} and enter {}", prompt.verification_uri, prompt.user_code);
                })
                .await?;
        }
        AccountCommand::Offline { name } => {
            accounts.add_offline_account(&name)?;
        }
        AccountCommand::Use { name } => {
            accounts.set_active_account(&find(&name)?.id)?;
        }
        AccountCommand::Remove { name } => accounts.remove_account(&find(&name)?.id)?,
    }
    let list: Value = accounts
        .list_accounts()?
        .iter()
        .map(|account| {
            json!({
                "name": account.username,
                "kind": account.kind,
                "uuid": account.uuid,
                "active": account.active,
            })
        })
        .collect();
    show.table(&list, &["name", "kind", "active"]);
    Ok(())
}

async fn store(launcher: &Launcher, command: StoreCommand, show: Printer) -> AppResult<()> {
    match command {
        StoreCommand::List => {}
        StoreCommand::Add { address } => {
            let record = launcher.probe_store(&address, None).await?;
            launcher.add_store(&record, None)?;
        }
        StoreCommand::Enable { id } => launcher.set_store_enabled(&id, true)?,
        StoreCommand::Disable { id } => launcher.set_store_enabled(&id, false)?,
        StoreCommand::Remove { id } => launcher.delete_store(&id)?,
        StoreCommand::Key { id } => {
            // Arguments would end up in the history of the shell.
            eprintln!("Enter the access key, or nothing to forget it:");
            let mut key = String::new();
            std::io::stdin().lock().read_line(&mut key).map_err(|err| error(err.to_string()))?;
            launcher.set_store_secret(&id, Some(key.trim()))?;
        }
    }
    let problems = launcher.store_problems();
    let list: Value = launcher
        .db()
        .list_stores()?
        .iter()
        .map(|store| {
            let problem = problems.iter().find(|(id, _)| *id == store.id);
            json!({
                "id": store.id,
                "name": store.name,
                "enabled": store.enabled,
                "origin": match store.trust_tier {
                    StoreTrustTier::UserAdded => "added",
                    StoreTrustTier::Plugin => "plugin",
                    _ => "built in",
                },
                "problem": problem.map(|(_, problem)| match problem {
                    StoreProblem::NeedsSecret => "needs an access key",
                    StoreProblem::Failed(reason) => reason,
                }),
            })
        })
        .collect();
    show.table(&list, &["id", "name", "enabled", "origin", "problem"]);
    Ok(())
}

/// Start a game, print what it writes and end with its exit code.
async fn launch(launcher: &Launcher, args: LaunchArgs) -> AppResult<ExitCode> {
    let inst = launcher.find_instance(&args.instance)?;
    let accounts = launcher.accounts().list_accounts()?;
    let account_id = match &args.account {
        Some(name) => {
            let found = accounts.iter().find(|a| a.username.eq_ignore_ascii_case(name));
            Some(found.ok_or_else(|| error(format!("there is no account '{name}'")))?.id.clone())
        }
        None => None,
    };
    let request = LaunchRequest {
        instance_id: inst.id.clone(),
        quick_play: args.world.map(QuickPlay::World).or(args.server.map(QuickPlay::Server)),
        account_id,
    };
    let ended = Arc::new(Mutex::new(None));
    let result = ended.clone();
    let show_progress = progress();
    let game = launcher.launch(request, move |event| match event {
        LaunchEvent::StageChanged(stage) => eprintln!("{}", stage.label()),
        LaunchEvent::DownloadProgress(done) => show_progress(done),
        LaunchEvent::Started { .. } | LaunchEvent::WindowOpened => {}
        LaunchEvent::LogLine { stream: LogStream::Stderr, line } => eprintln!("{line}"),
        LaunchEvent::LogLine { line, .. } => println!("{line}"),
        LaunchEvent::Exited { exit_code, killed, crash_hint, .. } => {
            if let Some(hint) = &crash_hint {
                let crash = actions::crash_json(hint);
                eprintln!("likely cause: {}", crash["cause"].as_str().unwrap_or_default());
            }
            let code = if killed { Some(0) } else { exit_code };
            *result.lock().unwrap_or_else(PoisonError::into_inner) = code;
        }
    });
    tokio::pin!(game);
    loop {
        tokio::select! {
            done = &mut game => {
                done?;
                break;
            }
            _ = tokio::signal::ctrl_c() => { launcher.stop(&inst.id); }
        }
    }
    let code = ended.lock().unwrap_or_else(PoisonError::into_inner).unwrap_or(1);
    Ok(if code == 0 { ExitCode::SUCCESS } else { ExitCode::from(code.clamp(1, 255) as u8) })
}

/// Shows on a terminal how many files are done.
fn progress() -> impl Fn(DownloadProgress) + Send + Sync + Clone + 'static {
    let last: Arc<Mutex<Option<Instant>>> = Arc::default();
    let terminal = std::io::stderr().is_terminal();
    move |progress| {
        let done = progress.completed_files >= progress.total_files;
        let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
        let is_early = last.is_some_and(|last| last.elapsed() < Duration::from_millis(200));
        if !terminal || (is_early && !done) {
            return;
        }
        *last = Some(Instant::now());
        eprint!("\r{} of {} files ", progress.completed_files, progress.total_files);
        if done {
            eprintln!();
        }
        let _ = std::io::stderr().flush();
    }
}

#[derive(Clone, Copy)]
struct Printer {
    json: bool,
}

impl Printer {
    fn raw(self, value: &Value) -> bool {
        if self.json {
            println!("{value:#}");
        }
        self.json
    }

    /// One row per entry of a list.
    fn table(self, list: &Value, columns: &[&str]) {
        if self.raw(list) {
            return;
        }
        for line in table_lines(list, columns) {
            println!("{line}");
        }
    }

    /// One line per entry of an object, except for empty ones.
    fn facts(self, value: &Value) {
        if self.raw(value) {
            return;
        }
        for (name, value) in value.as_object().into_iter().flatten() {
            match value {
                Value::Array(list) if list.is_empty() => {}
                Value::Object(map) if map.is_empty() => {}
                Value::Null => {}
                Value::Array(list) => {
                    println!("{name}:");
                    list.iter().for_each(|entry| println!("  {}", plain(entry)));
                }
                value => println!("{name}: {}", plain(value)),
            }
        }
    }

    fn log(self, log: &Value) {
        if self.raw(log) {
            return;
        }
        for line in log["lines"].as_array().into_iter().flatten() {
            println!("{}", plain(line));
        }
        if let Some(cause) = log["likelyCrash"]["cause"].as_str() {
            println!("\nlikely cause: {cause}");
        }
        let suspects = log["suspectedMods"].as_array().into_iter().flatten();
        let suspects: Vec<String> = suspects.map(|one| plain(&one["mod"])).collect();
        if !suspects.is_empty() {
            println!("suspected mods: {}", suspects.join(", "));
        }
    }
}

fn plain(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(yes) => if *yes { "yes" } else { "no" }.to_string(),
        Value::Object(map) => {
            let parts = map.iter().filter(|(_, value)| !value.is_null());
            parts
                .map(|(name, value)| format!("{name}: {}", plain(value)))
                .collect::<Vec<_>>()
                .join(", ")
        }
        other => other.to_string(),
    }
}

fn table_lines(list: &Value, columns: &[&str]) -> Vec<String> {
    let mut rows = vec![columns.iter().map(|column| column.to_uppercase()).collect::<Vec<_>>()];
    for entry in list.as_array().into_iter().flatten() {
        rows.push(columns.iter().map(|column| plain(&entry[*column])).collect());
    }
    let width = |column: usize| rows.iter().map(|row| row[column].chars().count()).max();
    let widths: Vec<usize> = (0..columns.len()).filter_map(width).collect();
    rows.iter()
        .map(|row| {
            let cells = row.iter().zip(&widths).map(|(cell, width)| format!("{cell:<width$}"));
            cells.collect::<Vec<_>>().join("  ").trim_end().to_string()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    #[test]
    fn arguments_are_consistent() {
        Cli::command().debug_assert();
        let cli = Cli::parse_from(["xcvoxel-cli", "set", "a", "--jvm-args", "-Xss2m", "--json"]);
        assert!(cli.json);
        assert!(
            matches!(cli.command, Command::Set(args) if args.jvm_args.as_deref() == Some("-Xss2m"))
        );
    }

    #[test]
    fn tables_line_up() {
        let list = json!([{ "a": "Übung", "b": true }, { "a": "x", "b": null }]);
        assert_eq!(table_lines(&list, &["a", "b"]), ["A      B", "Übung  yes", "x"]);
    }
}
