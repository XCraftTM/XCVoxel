//! AI assistants on this computer that can use the launcher. Each keeps a list of MCP servers in a
//! file of its own, and the command line is one.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use directories::BaseDirs;
use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstInputValue, CstRootNode};
use toml_edit::{Array, DocumentMut, Item, Table, value};
use xcvoxel_core::write_file_atomic;

use crate::command_line::command_line;
use crate::error::{AppError, AppResult};

/// Name of the launcher in the lists.
const NAME: &str = "xcvoxel";
/// What nearly all assistants call their list.
const LIST: &str = "mcpServers";
/// The same of Codex, whose file is TOML.
const CODEX_LIST: &str = "mcp_servers";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assistant {
    pub name: &'static str,
    /// The file with its list.
    file: PathBuf,
    /// Whether this launcher is in the list.
    pub connected: bool,
}

impl Assistant {
    /// Assistants that are installed.
    pub fn all() -> Vec<Self> {
        let Some(dirs) = BaseDirs::new() else {
            return Vec::new();
        };
        let own = command_line().ok().and_then(|command| command.into_iter().next());
        let known = known(dirs.home_dir(), dirs.config_dir(), dirs.data_local_dir());
        let mut all: Vec<Self> = Vec::new();
        for (name, file) in known {
            // The home folder is always there and tells nothing.
            let folder = file.parent().filter(|folder| *folder != dirs.home_dir());
            let installed = file.is_file() || folder.is_some_and(Path::is_dir);
            if installed && !all.iter().any(|other| other.name == name) {
                let list = fs::read_to_string(&file).unwrap_or_default();
                let connected = own.is_some() && program_in(&file, &list) == own;
                all.push(Self { name, file, connected });
            }
        }
        all
    }

    /// Add the launcher to the list of the assistant, or take it out.
    pub fn connect(&self, on: bool) -> AppResult<()> {
        // It may be a link to a file that somebody shares between computers.
        let file = fs::canonicalize(&self.file).unwrap_or_else(|_| self.file.clone());
        let list = match fs::read_to_string(&file) {
            Ok(list) => list,
            Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
            Err(err) => return Err(AppError::io(&file)(err)),
        };
        let command = if on { Some(server()?) } else { None };
        let changed = change(&file, &list, command.as_deref()).ok_or_else(|| {
            AppError::Other(format!("{} has mistakes and was not changed", file.display()))
        })?;
        write_file_atomic(&file, changed.as_bytes())?;
        Ok(())
    }
}

/// The entry for the list of an assistant the launcher does not know.
pub fn mcp_entry() -> AppResult<String> {
    Ok(change_json("", Some(&server()?)).unwrap_or_default())
}

/// Program and arguments of the MCP server.
fn server() -> AppResult<Vec<String>> {
    let mut command = command_line().map_err(|err| AppError::Other(err.to_string()))?;
    command.push("mcp".into());
    Ok(command)
}

fn known(home: &Path, config: &Path, local: &Path) -> [(&'static str, PathBuf); 8] {
    // Windows gives programs from its store a private copy of the user's folders.
    let packaged = "Packages/Claude_pzs8sxrjxfjjc/LocalCache/Roaming/Claude";
    [
        ("Claude", local.join(packaged).join("claude_desktop_config.json")),
        ("Claude", config.join("Claude").join("claude_desktop_config.json")),
        ("Claude Code", home.join(".claude.json")),
        ("Codex", home.join(".codex").join("config.toml")),
        ("GitHub Copilot", home.join(".copilot").join("mcp-config.json")),
        ("Cursor", home.join(".cursor").join("mcp.json")),
        ("Antigravity", home.join(".gemini").join("config").join("mcp_config.json")),
        ("Windsurf", home.join(".codeium").join("windsurf").join("mcp_config.json")),
    ]
}

fn is_toml(file: &Path) -> bool {
    file.extension().is_some_and(|extension| extension == "toml")
}

/// The program a list has for the launcher.
fn program_in(file: &Path, list: &str) -> Option<String> {
    if is_toml(file) {
        let list: DocumentMut = list.parse().ok()?;
        return Some(list.get(CODEX_LIST)?.get(NAME)?.get("command")?.as_str()?.into());
    }
    let list = CstRootNode::parse(list, &ParseOptions::default()).ok()?;
    let entry = list.object_value()?.object_value(LIST)?.object_value(NAME)?;
    entry.get("command")?.value()?.as_string_lit()?.decoded_value().ok()
}

/// Put a command into a list, or take it out. Everything else stays the way it is written. `None`
/// if the list has mistakes.
fn change(file: &Path, list: &str, command: Option<&[String]>) -> Option<String> {
    if is_toml(file) { change_toml(list, command) } else { change_json(list, command) }
}

fn change_json(list: &str, command: Option<&[String]>) -> Option<String> {
    let root = CstRootNode::parse(list, &ParseOptions::default()).ok()?;
    let servers = root.object_value_or_create()?.object_value_or_create(LIST)?;
    if let Some(old) = servers.get(NAME) {
        old.remove();
    }
    if let Some((program, arguments)) = command.and_then(<[String]>::split_first) {
        let text = |text: &String| CstInputValue::String(text.clone());
        let arguments = CstInputValue::Array(arguments.iter().map(text).collect());
        let entry = vec![("command".into(), text(program)), ("args".into(), arguments)];
        servers.append(NAME, CstInputValue::Object(entry));
    }
    Some(root.to_string())
}

fn change_toml(list: &str, command: Option<&[String]>) -> Option<String> {
    let mut root: DocumentMut = list.parse().ok()?;
    let mut empty = Table::new();
    empty.set_implicit(true);
    let servers = root.entry(CODEX_LIST).or_insert(Item::Table(empty)).as_table_like_mut()?;
    servers.remove(NAME);
    if let Some((program, arguments)) = command.and_then(<[String]>::split_first) {
        let mut entry = Table::new();
        entry.insert("command", value(program));
        entry.insert("args", value(arguments.iter().collect::<Array>()));
        servers.insert(NAME, Item::Table(entry));
    }
    Some(root.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMAND: &str = r"C:\Program Files\XCVoxel\xcvoxel-cli.exe";

    fn command() -> [String; 2] {
        [COMMAND.into(), "mcp".into()]
    }

    #[test]
    fn json_keeps_everything_else() {
        let file = Path::new("mcp.json");
        let before = "{\n    // mine\n    \"cost\": 0.10000000000000000555,\n    \"mcpServers\": {\n        \"other\": { \"command\": \"npx\" }\n    },\n    \"z\": 1\n}\n";
        let added = change(file, before, Some(&command())).expect("valid");
        assert!(added.starts_with(&before[..before.find("\n    },").expect("end of the list")]));
        assert!(added.ends_with("\n    },\n    \"z\": 1\n}\n"), "{added}");
        assert_eq!(program_in(file, &added).as_deref(), Some(COMMAND));
        // Again after the launcher moved.
        let moved = change(file, &added, Some(&["/opt/cli".into(), "mcp".into()])).expect("valid");
        assert_eq!(program_in(file, &moved).as_deref(), Some("/opt/cli"));
        assert_eq!(moved.matches(NAME).count(), 1);
        assert_eq!(change(file, &added, None).as_deref(), Some(before));
    }

    #[test]
    fn toml_keeps_everything_else() {
        let file = Path::new("config.toml");
        let before = "# mine\nmodel = \"x\" # best\n\n[mcp_servers.other]\ncommand = \"npx\"\n\n[tui]\ntheme = \"dark\"\n";
        let added = change(file, before, Some(&command())).expect("valid");
        assert_eq!(program_in(file, &added).as_deref(), Some(COMMAND));
        assert!(added.contains("# mine\nmodel = \"x\" # best\n"), "{added}");
        assert!(!added.contains("[mcp_servers]\n"), "{added}");
        assert_eq!(change(file, &added, None).as_deref(), Some(before));

        let first = change(file, "", Some(&["cli".into(), "mcp".into()])).expect("valid");
        assert_eq!(first, "[mcp_servers.xcvoxel]\ncommand = \"cli\"\nargs = [\"mcp\"]\n");
    }

    #[test]
    fn files_with_mistakes_are_not_changed() {
        for (file, list) in [
            ("a.json", "{ \"mcpServers\": "),
            ("a.json", "[]"),
            ("a.json", "{ \"mcpServers\": [] }"),
            ("a.toml", "a = "),
            ("a.toml", "mcp_servers = 1"),
        ] {
            assert_eq!(change(Path::new(file), list, Some(&command())), None, "{list}");
        }
    }

    #[test]
    fn a_new_file_gets_the_entry_for_others() {
        let folder = tempfile::tempdir().expect("folder");
        let file = folder.path().join("mcp.json");
        let mut assistant = Assistant { name: "Test", file: file.clone(), connected: false };
        assistant.connect(true).expect("connect");
        let list = fs::read_to_string(&file).expect("written");
        assert_eq!(list, mcp_entry().expect("entry"));
        assert!(
            serde_json::from_str::<serde_json::Value>(&list)
                .is_ok_and(|list| { list[LIST][NAME]["args"] == serde_json::json!(["mcp"]) })
        );
        assistant.connected = true;
        assistant.connect(false).expect("disconnect");
        assert_eq!(program_in(&file, &fs::read_to_string(&file).expect("still there")), None);
    }
}
