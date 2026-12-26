//! Model Context Protocol over standard input and output, so AI assistants can look after
//! instances. Speaks the versions with a handshake and the ones without.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::task::AbortHandle;
use xcvoxel_app::Launcher;
use xcvoxel_net::DownloadProgress;

use crate::tools::{self, Games};

/// Versions that start with `initialize`, newest first.
const HANDSHAKE_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Version in which every request names its own version.
const MODERN_VERSION: &str = "2026-07-28";
const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";

const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const PARSE_ERROR: i64 = -32700;
const UNSUPPORTED_VERSION: i64 = -32022;

const INSTRUCTIONS: &str = "Manages Minecraft: Java Edition instances of the XCVoxel launcher. \
    Instances are named by id, folder or name. After a crash, read_log names the likely cause and \
    get_instance lists problems between mods. Ask before you start games or remove files.";
/// Pause between two progress messages.
const PROGRESS_PAUSE: Duration = Duration::from_millis(500);

/// Sends progress of a long tool call to the client, if it asked for that.
#[derive(Clone)]
pub struct Progress {
    token: Option<Value>,
    out: UnboundedSender<Value>,
    last: Arc<Mutex<Option<Instant>>>,
}

impl Progress {
    pub fn callback(self) -> impl Fn(DownloadProgress) + Send + Sync + Clone + 'static {
        move |progress| {
            let Some(token) = &self.token else { return };
            let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            if last.is_some_and(|last| last.elapsed() < PROGRESS_PAUSE) {
                return;
            }
            *last = Some(Instant::now());
            let _ = self.out.send(json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": {
                    "progressToken": token,
                    "progress": progress.completed_files,
                    "total": progress.total_files,
                },
            }));
        }
    }
}

struct Server {
    launcher: Launcher,
    games: Games,
    out: UnboundedSender<Value>,
}

/// Serve requests until the client closes the input.
pub async fn serve(launcher: Launcher) -> std::io::Result<()> {
    let (out, mut messages) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(message) = messages.recv().await {
            let line = format!("{message}\n");
            if stdout.write_all(line.as_bytes()).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });

    let server = Arc::new(Server { launcher: launcher.clone(), games: Games::default(), out });
    let running: Arc<Mutex<HashMap<String, AbortHandle>>> = Arc::default();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            let _ = server.out.send(failure(&Value::Null, PARSE_ERROR, "this is not JSON", None));
            continue;
        };
        if request["method"] == "notifications/cancelled" {
            let id = request["params"]["requestId"].to_string();
            let mut running = running.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(task) = running.remove(&id) {
                task.abort();
            }
            continue;
        }
        // Everything else without an id is a message that needs no answer.
        if request.get("id").is_none() {
            continue;
        }
        let (server, id) = (server.clone(), request["id"].to_string());
        let task = tokio::spawn({
            let (running, id) = (running.clone(), id.clone());
            async move {
                let answer = server.answer(&request).await;
                let _ = server.out.send(answer);
                running.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
            }
        });
        let mut running = running.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(|_, task| !task.is_finished());
        running.insert(id, task.abort_handle());
    }

    // The play time is only saved when somebody is there at the end of the game.
    while launcher.has_games() {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    drop(server);
    let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
    Ok(())
}

fn failure(id: &Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

fn server_info() -> Value {
    json!({ "name": "xcvoxel", "title": "XCVoxel", "version": env!("CARGO_PKG_VERSION") })
}

impl Server {
    async fn answer(&self, request: &Value) -> Value {
        let (id, params) = (&request["id"], &request["params"]);
        let method = request["method"].as_str().unwrap_or_default();
        let version = params["_meta"][VERSION_KEY].as_str();
        if let Some(requested) = version.filter(|version| *version != MODERN_VERSION) {
            let data = json!({ "supported": [MODERN_VERSION], "requested": requested });
            let message = "Unsupported protocol version";
            return failure(id, UNSUPPORTED_VERSION, message, Some(data));
        }
        let mut result = match method {
            "initialize" => {
                let wanted = params["protocolVersion"].as_str().unwrap_or_default();
                let known = HANDSHAKE_VERSIONS.into_iter().find(|version| *version == wanted);
                json!({
                    "protocolVersion": known.unwrap_or(HANDSHAKE_VERSIONS[0]),
                    "capabilities": { "tools": {} },
                    "serverInfo": server_info(),
                    "instructions": INSTRUCTIONS,
                })
            }
            "server/discover" => json!({
                "supportedVersions": [MODERN_VERSION],
                "capabilities": { "tools": {} },
                "instructions": INSTRUCTIONS,
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools::list() }),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                if !tools::is_known(name) {
                    let message = format!("Unknown tool: {name}");
                    return failure(id, INVALID_PARAMS, &message, None);
                }
                let progress = Progress {
                    token: params["_meta"].get("progressToken").cloned(),
                    out: self.out.clone(),
                    last: Arc::default(),
                };
                let arguments = &params["arguments"];
                let done =
                    tools::call(&self.launcher, &self.games, name, arguments, progress).await;
                tool_result(done)
            }
            _ => {
                let message = format!("Unknown method: {method}");
                return failure(id, METHOD_NOT_FOUND, &message, None);
            }
        };
        if version.is_some() {
            result["resultType"] = "complete".into();
            result["_meta"][INFO_KEY] = server_info();
            if matches!(method, "server/discover" | "tools/list") {
                result["ttlMs"] = 3_600_000.into();
                result["cacheScope"] = "public".into();
            }
        }
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    }
}

fn tool_result(done: Result<Value, String>) -> Value {
    let (text, is_error) = match &done {
        Ok(value) => (value.to_string(), false),
        Err(message) => (message.clone(), true),
    };
    let mut result = json!({ "content": [{ "type": "text", "text": text }], "isError": is_error });
    // Older versions only allow objects here.
    if let Ok(value) = done
        && value.is_object()
    {
        result["structuredContent"] = value;
    }
    result
}

#[cfg(test)]
mod tests {
    use xcvoxel_app::NewInstance;
    use xcvoxel_auth::MemoryVault;
    use xcvoxel_core::LauncherPaths;

    use super::*;

    fn server(dir: &std::path::Path) -> Server {
        let vault = Arc::new(MemoryVault::default());
        let launcher = Launcher::with_vault(LauncherPaths::from_root(dir, true), vault);
        let (out, _) = mpsc::unbounded_channel();
        Server { launcher: launcher.expect("launcher"), games: Games::default(), out }
    }

    #[tokio::test]
    async fn both_kinds_of_clients_find_the_tools() {
        let dir = tempfile::tempdir().expect("temp dir");
        let server = server(dir.path());
        let old = json!({ "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {} } });
        let answer = server.answer(&old).await;
        assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(answer["result"]["serverInfo"]["name"], "xcvoxel");

        let new = json!({ "id": "a", "method": "server/discover", "params": { "_meta": {
            VERSION_KEY: MODERN_VERSION } } });
        let answer = server.answer(&new).await;
        assert_eq!(answer["id"], "a");
        assert_eq!(answer["result"]["supportedVersions"][0], MODERN_VERSION);
        assert_eq!(answer["result"]["_meta"][INFO_KEY]["name"], "xcvoxel");

        let future = json!({ "id": 2, "method": "tools/list", "params": { "_meta": {
            VERSION_KEY: "2099-01-01" } } });
        let answer = server.answer(&future).await;
        assert_eq!(answer["error"]["code"], UNSUPPORTED_VERSION);
        assert_eq!(answer["error"]["data"]["requested"], "2099-01-01");
        let unknown = json!({ "id": 3, "method": "resources/list" });
        assert_eq!(server.answer(&unknown).await["error"]["code"], METHOD_NOT_FOUND);
    }

    #[tokio::test]
    async fn tools_answer_and_explain_mistakes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let server = server(dir.path());
        let new = NewInstance {
            name: "Survival".into(),
            mc_version: "1.21.1".into(),
            ..NewInstance::default()
        };
        server.launcher.create_instance(new).expect("instance");
        let call = async |name: &str, arguments: Value| {
            let request = json!({ "id": 1, "method": "tools/call", "params": {
                "name": name, "arguments": arguments } });
            server.answer(&request).await["result"].clone()
        };

        let shown = call("get_instance", json!({ "instance": "survival" })).await;
        assert_eq!(shown["isError"], false);
        assert_eq!(shown["structuredContent"]["minecraft"], "1.21.1");
        let listed = call("list_instances", json!({})).await;
        let text = listed["content"][0]["text"].as_str().expect("text");
        assert_eq!(serde_json::from_str::<Value>(text).expect("json")[0]["name"], "Survival");

        let changed =
            call("configure_instance", json!({ "instance": "Survival", "memoryMb": 3000 })).await;
        assert_eq!(changed["structuredContent"]["memoryMb"], 3000);
        let missing = call("get_instance", json!({ "instance": "nothing" })).await;
        assert_eq!(missing["isError"], true);
        let incomplete = call("get_instance", json!({})).await;
        assert!(incomplete["content"][0]["text"].as_str().is_some_and(|t| t.contains("instance")));
    }
}
