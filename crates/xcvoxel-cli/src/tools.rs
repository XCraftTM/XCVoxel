//! Tools of the MCP server.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use xcvoxel_app::{AppResult, LaunchRequest, Launcher};
use xcvoxel_launch::{LaunchEvent, QuickPlay};

use crate::actions::{self, Configure, Create, Install, Search};
use crate::limits;
use crate::mcp::Progress;

/// Clients give up on slow answers, so a long preparation is reported before it is done.
const LAUNCH_WAIT: Duration = Duration::from_secs(40);
const KEPT_LINES: usize = 400;
const DEFAULT_LINES: usize = 80;

struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    /// Arguments as `(name, type, description)`; a `*` after the name marks required ones.
    arguments: &'static [(&'static str, &'static str, &'static str)],
    effect: Effect,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// Changes nothing.
    Reads,
    Adds,
    /// Replaces or removes something, or brings programs of others to this computer or starts them.
    Changes,
}

const INSTANCE: (&str, &str, &str) = ("instance*", "string", "Id, folder or name of the instance");
const KIND: (&str, &str, &str) =
    ("kind", "string", "mod, resource_pack, shader or data_pack; all when left out");
const FILES: (&str, &str, &str) =
    ("files*", "array", "File names, mod ids or titles as in list_content");

const TOOLS: &[Tool] = &[
    Tool {
        name: "list_instances",
        title: "List instances",
        description: "All Minecraft instances with version, mod loader and play time.",
        arguments: &[],
        effect: Effect::Reads,
    },
    Tool {
        name: "get_instance",
        title: "Show instance",
        description: "Settings of an instance, how much content it has, and known problems such as \
                      missing or conflicting mods.",
        arguments: &[INSTANCE],
        effect: Effect::Reads,
    },
    Tool {
        name: "create_instance",
        title: "Create instance",
        description: "Create an instance. Files are downloaded when it starts for the first time.",
        arguments: &[
            ("name", "string", "Made from the version when left out"),
            ("minecraft", "string", "Minecraft version, the newest release when left out"),
            ("loader", "string", "vanilla, fabric, neoforge, forge, quilt, ..."),
            ("loaderVersion", "string", "Build of the loader, the recommended one when left out"),
            ("category", "string", "Category in the library"),
        ],
        effect: Effect::Adds,
    },
    Tool {
        name: "configure_instance",
        title: "Change instance",
        description: "Change versions or settings of an instance. Only named settings change.",
        arguments: &[
            INSTANCE,
            ("name", "string", "New name"),
            (
                "minecraft",
                "string",
                "Minecraft version. Going back to an older one can break worlds",
            ),
            ("loader", "string", "vanilla, fabric, neoforge, forge, quilt, ..."),
            ("loaderVersion", "string", "Build of the loader"),
            ("graphics", "string", "auto, vulkan or opengl"),
            ("memoryMb", "integer", "Memory for the game, 0 for the launcher's default"),
            (
                "java",
                "string",
                "Path of one of the Java versions the launcher found, empty for the automatic \
                 choice",
            ),
            (
                "jvmArguments",
                "string",
                "Additional Java arguments, only for memory and garbage collection",
            ),
            (
                "gameArguments",
                "string",
                "Additional arguments for the game, only for its window and server",
            ),
        ],
        effect: Effect::Changes,
    },
    Tool {
        name: "list_content",
        title: "List content",
        description: "Installed mods, resource packs, shaders and data packs.",
        arguments: &[INSTANCE, KIND],
        effect: Effect::Reads,
    },
    Tool {
        name: "search_projects",
        title: "Search stores",
        description: "Search Modrinth and the user's other stores.",
        arguments: &[
            ("query", "string", "Search words"),
            (
                "kind",
                "string",
                "mod (default), modpack, resource_pack, shader, data_pack or plugin",
            ),
            ("instance", "string", "Only show what works with this instance"),
            ("minecraft", "string", "Minecraft version"),
            ("loader", "string", "Mod loader"),
            ("store", "string", "Id of a single store, for example modrinth"),
            ("limit", "integer", "At most this many results, 10 when left out"),
        ],
        effect: Effect::Reads,
    },
    Tool {
        name: "get_project",
        title: "Show project",
        description: "Description and newest versions of a project in a store.",
        arguments: &[
            ("project*", "string", "Id or slug of the project"),
            ("store", "string", "Id of the store; all are asked when left out"),
            ("instance", "string", "Only list versions that work with this instance"),
        ],
        effect: Effect::Reads,
    },
    Tool {
        name: "install_project",
        title: "Install content",
        description: "Install a mod or pack into an instance, together with everything it needs.",
        arguments: &[
            INSTANCE,
            ("project*", "string", "Id or slug of the project"),
            ("store", "string", "Id of the store; all are asked when left out"),
            ("version", "string", "Id of a version, the newest fitting one when left out"),
            ("force", "boolean", "Install in spite of conflicts or missing dependencies"),
        ],
        effect: Effect::Changes,
    },
    Tool {
        name: "check_updates",
        title: "Look for updates",
        description: "Newer versions of installed content and of the modpack.",
        arguments: &[INSTANCE, KIND],
        effect: Effect::Reads,
    },
    Tool {
        name: "update_content",
        title: "Update content",
        description: "Install the updates check_updates found.",
        arguments: &[
            INSTANCE,
            ("files", "array", "Only update these files; everything when left out"),
        ],
        effect: Effect::Changes,
    },
    Tool {
        name: "set_content_enabled",
        title: "Enable or disable content",
        description: "Switch mods or packs on or off without deleting them. Useful to find the mod \
                      behind a crash.",
        arguments: &[INSTANCE, FILES, ("enabled*", "boolean", "Whether the files should be used")],
        effect: Effect::Changes,
    },
    Tool {
        name: "remove_content",
        title: "Remove content",
        description: "Move mods or packs to the recycle bin.",
        arguments: &[INSTANCE, FILES],
        effect: Effect::Changes,
    },
    Tool {
        name: "import_modpack",
        title: "Install modpack",
        description: "Create an instance from a modpack.",
        arguments: &[
            (
                "source*",
                "string",
                "store:project such as modrinth:fabulously-optimized, or the full path of a pack \
                 file or folder on this computer",
            ),
            ("name", "string", "Name of the instance, that of the pack when left out"),
            ("category", "string", "Category in the library"),
        ],
        effect: Effect::Changes,
    },
    Tool {
        name: "launch_instance",
        title: "Start game",
        description: "Start an instance on this computer. Missing files are downloaded first, which \
                      can take minutes; follow it with instance_status.",
        arguments: &[
            INSTANCE,
            ("world", "string", "Folder name of a world to open right away"),
            ("server", "string", "Address of a server to join right away"),
        ],
        effect: Effect::Changes,
    },
    Tool {
        name: "instance_status",
        title: "Show running game",
        description: "What a game started with launch_instance is doing, with its newest output.",
        arguments: &[INSTANCE, ("lines", "integer", "Number of lines of output, 80 when left out")],
        effect: Effect::Reads,
    },
    Tool {
        name: "stop_instance",
        title: "End game",
        description: "End a game started with launch_instance at once. Unsaved progress is lost.",
        arguments: &[INSTANCE],
        effect: Effect::Changes,
    },
    Tool {
        name: "read_log",
        title: "Read log",
        description: "End of a game log or crash report, the likely cause of a crash, the mods that may be behind it, and warnings and errors.",
        arguments: &[
            INSTANCE,
            ("file", "string", "One of otherLogs, the newest log when left out"),
            ("lines", "integer", "Number of lines, 80 when left out"),
        ],
        effect: Effect::Reads,
    },
    Tool {
        name: "list_worlds",
        title: "List worlds",
        description: "Singleplayer worlds of an instance.",
        arguments: &[INSTANCE],
        effect: Effect::Reads,
    },
    Tool {
        name: "back_up_world",
        title: "Back up world",
        description: "Pack a world into a ZIP file in the instance's backups folder.",
        arguments: &[INSTANCE, ("world*", "string", "Folder or name of the world")],
        effect: Effect::Adds,
    },
];

/// Tools that talk to stores or servers.
const ONLINE: [&str; 8] = [
    "create_instance",
    "search_projects",
    "get_project",
    "install_project",
    "check_updates",
    "update_content",
    "import_modpack",
    "launch_instance",
];

/// Whether results contain texts of people who are not the user: from stores, mods, downloaded
/// worlds, or the chat of a server.
pub fn quotes_strangers(name: &str) -> bool {
    const OTHERS: [&str; 5] =
        ["get_instance", "list_content", "list_worlds", "instance_status", "read_log"];
    ONLINE.contains(&name) || OTHERS.contains(&name)
}

pub fn is_known(name: &str) -> bool {
    TOOLS.iter().any(|tool| tool.name == name)
}

/// Descriptions in the form clients expect.
pub fn list() -> Vec<Value> {
    let describe = |tool: &Tool| {
        let mut properties = serde_json::Map::new();
        let mut required = Vec::new();
        for (name, kind, description) in tool.arguments {
            let plain = name.trim_end_matches('*');
            if plain != *name {
                required.push(plain);
            }
            let mut schema = json!({ "type": kind, "description": description });
            if *kind == "array" {
                schema["items"] = json!({ "type": "string" });
            }
            properties.insert(plain.to_string(), schema);
        }
        json!({
            "name": tool.name,
            "title": tool.title,
            "description": tool.description,
            "inputSchema": {
                "type": "object",
                "properties": properties,
                "required": required,
                "additionalProperties": false,
            },
            "annotations": {
                "readOnlyHint": tool.effect == Effect::Reads,
                "destructiveHint": tool.effect == Effect::Changes,
                "openWorldHint": ONLINE.contains(&tool.name),
            },
        })
    };
    TOOLS.iter().map(describe).collect()
}

/// Games started by this server.
#[derive(Clone, Default)]
pub struct Games(Arc<Mutex<HashMap<String, Game>>>);

struct Game {
    state: Value,
    lines: VecDeque<String>,
}

impl Games {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Game>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, id: &str, state: Value) {
        let mut games = self.lock();
        let new = || Game { state: Value::Null, lines: VecDeque::new() };
        games.entry(id.to_string()).or_insert_with(new).state = state;
    }

    fn on_event(&self, id: &str, event: LaunchEvent) {
        match event {
            LaunchEvent::StageChanged(stage) => {
                self.set(id, json!({ "state": "preparing", "step": stage.label() }));
            }
            LaunchEvent::DownloadProgress(_) | LaunchEvent::WindowOpened => {}
            LaunchEvent::Started { pid, .. } => {
                self.set(id, json!({ "state": "running", "pid": pid }));
            }
            LaunchEvent::LogLine { line, .. } => {
                if let Some(game) = self.lock().get_mut(id) {
                    if game.lines.len() >= KEPT_LINES {
                        game.lines.pop_front();
                    }
                    game.lines.push_back(line);
                }
            }
            LaunchEvent::Exited { exit_code, duration_secs, killed, crash_hint, .. } => {
                let crash = crash_hint.as_ref().map(actions::crash_json);
                self.set(
                    id,
                    json!({
                        "state": "ended",
                        "exitCode": exit_code,
                        "seconds": duration_secs,
                        "endedByUser": killed,
                        "likelyCrash": crash,
                    }),
                );
            }
        }
    }

    fn status(&self, id: &str, lines: usize) -> Value {
        let games = self.lock();
        let Some(game) = games.get(id) else {
            return json!({ "state": "not started here" });
        };
        let mut status = game.state.clone();
        let skip = game.lines.len().saturating_sub(lines);
        status["output"] = game.lines.iter().skip(skip).cloned().collect();
        actions::without_secrets(status)
    }

    async fn launch(
        &self,
        launcher: &Launcher,
        name: &str,
        quick_play: Option<QuickPlay>,
    ) -> AppResult<Value> {
        let inst = launcher.find_instance(name)?;
        drop(launcher.hold(&inst.id)?);
        self.set(&inst.id, json!({ "state": "preparing" }));
        let request = LaunchRequest { quick_play, ..LaunchRequest::new(inst.id.clone()) };
        let (games, id, launcher) = (self.clone(), inst.id.clone(), launcher.clone());
        tokio::spawn(async move {
            let (events, event_id) = (games.clone(), id.clone());
            let ended =
                launcher.launch(request, move |event| events.on_event(&event_id, event)).await;
            if let Err(err) = ended {
                games.set(&id, json!({ "state": "failed", "error": err.to_string() }));
            }
        });
        let started = async {
            while self.status(&inst.id, 0)["state"] == "preparing" {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        let _ = tokio::time::timeout(LAUNCH_WAIT, started).await;
        Ok(self.status(&inst.id, 0))
    }
}

/// Arguments of a tool call, which fit its description.
struct Args<'a>(&'a Value);

/// Whether arguments are what a tool describes. Wrong ones must not count as left out.
fn check_arguments(tool: &Tool, given: &Value) -> Result<(), String> {
    let empty = serde_json::Map::new();
    let given = match given {
        Value::Null => &empty,
        Value::Object(given) => given,
        _ => return Err("the arguments have to be an object".into()),
    };
    let plain = |name: &'static str| name.trim_end_matches('*');
    let known = |name: &String| tool.arguments.iter().any(|(known, ..)| plain(known) == name);
    if let Some(name) = given.keys().find(|name| !known(name)) {
        return Err(format!("there is no argument '{name}'"));
    }
    for (name, kind, _) in tool.arguments {
        let (name, is_required) = (plain(name), name.ends_with('*'));
        let Some(value) = given.get(name) else {
            if is_required {
                return Err(format!("the argument '{name}' is missing"));
            }
            continue;
        };
        let (fits, needed) = match *kind {
            "integer" => {
                let number = value.as_u64().and_then(|number| u32::try_from(number).ok());
                (number.is_some(), "a whole number")
            }
            "boolean" => (value.is_boolean(), "true or false"),
            "array" => {
                let list = value.as_array().filter(|list| !list.is_empty());
                (list.is_some_and(|list| list.iter().all(Value::is_string)), "a list of texts")
            }
            _ => (value.is_string(), "a text"),
        };
        if !fits {
            return Err(format!("the argument '{name}' has to be {needed}"));
        }
    }
    Ok(())
}

impl Args<'_> {
    fn text(&self, name: &str) -> Option<String> {
        self.0[name].as_str().map(str::to_string)
    }

    fn need(&self, name: &str) -> Result<String, String> {
        self.text(name).ok_or_else(|| format!("the argument '{name}' is missing"))
    }

    fn number(&self, name: &str) -> Option<u32> {
        self.0[name].as_u64().and_then(|number| number.try_into().ok())
    }

    fn list(&self, name: &str) -> Vec<String> {
        let list = self.0[name].as_array().into_iter().flatten();
        list.filter_map(Value::as_str).map(str::to_string).collect()
    }
}

pub async fn call(
    launcher: &Launcher,
    games: &Games,
    name: &str,
    arguments: &Value,
    progress: Progress,
) -> Result<Value, String> {
    let tool = TOOLS.iter().find(|tool| tool.name == name);
    check_arguments(tool.ok_or_else(|| format!("unknown tool '{name}'"))?, arguments)?;
    let args = Args(arguments);
    let instance = args.need("instance");
    let kind = args.text("kind");
    let lines = args.number("lines").map_or(DEFAULT_LINES, |lines| lines as usize);
    let progress = progress.callback();
    let done = match name {
        "list_instances" => actions::list_instances(launcher),
        "get_instance" => actions::show_instance(launcher, &instance?).await,
        "create_instance" => {
            let create = Create {
                name: args.text("name").unwrap_or_default(),
                minecraft: args.text("minecraft").unwrap_or_default(),
                loader: args.text("loader").unwrap_or_default(),
                loader_version: args.text("loaderVersion"),
                category: args.text("category").unwrap_or_default(),
            };
            actions::create_instance(launcher, create).await
        }
        "configure_instance" => {
            let change = Configure {
                name: args.text("name"),
                minecraft: args.text("minecraft"),
                loader: args.text("loader"),
                loader_version: args.text("loaderVersion"),
                graphics: args.text("graphics"),
                memory_mb: args.number("memoryMb"),
                java: args.text("java"),
                jvm_arguments: args.text("jvmArguments"),
                game_arguments: args.text("gameArguments"),
            };
            let instance = instance?;
            match limits::check_change(launcher, &instance, &change).await {
                Ok(()) => actions::configure(launcher, &instance, change).await,
                Err(err) => Err(err),
            }
        }
        "list_content" => actions::list_content(launcher, &instance?, kind.as_deref()).await,
        "search_projects" => {
            let search = Search {
                text: args.text("query").unwrap_or_default(),
                kind: kind.unwrap_or_default(),
                minecraft: args.text("minecraft"),
                loader: args.text("loader"),
                instance: args.text("instance"),
                store: args.text("store"),
                limit: args.number("limit").map_or(10, |limit| limit as usize),
            };
            actions::search(launcher, search).await
        }
        "get_project" => {
            let (store, project) = (args.text("store"), args.need("project")?);
            let instance = args.text("instance");
            actions::show_project(launcher, store.as_deref(), &project, instance.as_deref()).await
        }
        "install_project" => {
            let install = Install {
                instance: instance?,
                project: args.need("project")?,
                store: args.text("store"),
                version: args.text("version"),
                force: arguments["force"].as_bool().unwrap_or(false),
            };
            actions::install(launcher, install, progress).await
        }
        "check_updates" => actions::check_updates(launcher, &instance?, kind.as_deref()).await,
        "update_content" => {
            actions::update_content(launcher, &instance?, &args.list("files"), progress).await
        }
        "set_content_enabled" => {
            let enabled = arguments["enabled"].as_bool();
            let enabled = enabled.ok_or("the argument 'enabled' is missing")?;
            actions::set_enabled(launcher, &instance?, &args.list("files"), enabled).await
        }
        "remove_content" => {
            actions::remove_content(launcher, &instance?, &args.list("files")).await
        }
        "import_modpack" => {
            let (name, category) = (args.text("name"), args.text("category"));
            let (name, category) = (name.unwrap_or_default(), category.unwrap_or_default());
            let source = args.need("source")?;
            limits::check_pack_source(launcher, &source).map_err(|err| err.to_string())?;
            actions::import_pack(launcher, &source, name, category, progress).await
        }
        "launch_instance" => {
            let instance = instance?;
            match limits::quick_play(launcher, &instance, args.text("world"), args.text("server")) {
                Ok(target) => games.launch(launcher, &instance, target).await,
                Err(err) => Err(err),
            }
        }
        "instance_status" => {
            launcher.find_instance(&instance?).map(|inst| games.status(&inst.id, lines))
        }
        "stop_instance" => launcher
            .find_instance(&instance?)
            .map(|inst| json!({ "stopped": launcher.stop(&inst.id) })),
        "read_log" => actions::read_log(launcher, &instance?, args.text("file"), lines).await,
        "list_worlds" => actions::list_worlds(launcher, &instance?),
        "back_up_world" => {
            let world = args.need("world")?;
            actions::back_up_world(launcher, &instance?, &world, None::<PathBuf>).await
        }
        _ => return Err(format!("unknown tool '{name}'")),
    };
    done.map_err(|err| err.to_string())
}
