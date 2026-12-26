//! What a start of the launcher asks for: files, links and games on the command line.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::Url;
use xcvoxel_launch::QuickPlay;

/// Something the launcher should open. Links come from web pages, so nothing here may do more
/// than show a page or a dialog the user still has to confirm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpenTarget {
    /// File, folder or address of a modpack.
    Pack(String),
    /// Plugin package.
    Plugin(PathBuf),
    /// Page of a project. With a version, offer to install it.
    Project { store_id: String, project_id: String, version_id: Option<String> },
    /// Address of a store the user may want to add.
    Store(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartRequest {
    /// Id, folder name or name of an instance to play.
    pub launch: Option<String>,
    /// Where its game goes right after starting.
    pub quick_play: Option<QuickPlay>,
    pub open: Vec<OpenTarget>,
}

impl StartRequest {
    /// Read command line arguments. Relative paths start in `folder`.
    pub fn from_args(args: impl IntoIterator<Item = String>, folder: &Path) -> Self {
        let mut request = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--launch" => request.launch = args.next(),
                "--world" => request.quick_play = args.next().map(QuickPlay::World),
                "--server" => request.quick_play = args.next().map(QuickPlay::Server),
                option if option.starts_with('-') => {}
                target => request.open.extend(parse_target(target, folder)),
            }
        }
        request
    }
}

fn parse_target(arg: &str, folder: &Path) -> Option<OpenTarget> {
    let path = if let Some(file) = arg.strip_prefix("file:") {
        // Linux and macOS name the files to open this way.
        Url::parse(&format!("file:{file}")).ok()?.to_file_path().ok()?
    } else if arg.contains("://") {
        return parse_link(arg);
    } else {
        folder.join(arg)
    };
    if path.is_dir() {
        let is_pack = ["pack.toml", "instance.cfg"].iter().any(|name| path.join(name).is_file());
        return is_pack.then(|| OpenTarget::Pack(path.display().to_string()));
    }
    match path.extension()?.to_string_lossy().to_ascii_lowercase().as_str() {
        "xcvplugin" => Some(OpenTarget::Plugin(path)),
        "mrpack" | "xcvpack" | "zip" | "toml" => Some(OpenTarget::Pack(path.display().to_string())),
        _ => None,
    }
}

/// Links of XCVoxel itself and those on the install buttons of Modrinth and CurseForge.
fn parse_link(link: &str) -> Option<OpenTarget> {
    let url = Url::parse(link).ok()?;
    let host = url.host_str().unwrap_or_default();
    let mut path = url.path_segments().into_iter().flatten().filter(|part| !part.is_empty());
    let query = |name: &str| {
        url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned())
    };
    let secure_address = || query("url").filter(|address| address.starts_with("https://"));
    match (url.scheme(), host) {
        ("https", _) => Some(OpenTarget::Pack(link.to_string())),
        ("modrinth", "mod" | "modpack" | "resourcepack" | "shader" | "datapack" | "plugin") => {
            project("modrinth", path.next()?, None)
        }
        ("curseforge", "install") => {
            project("curseforge", &query("addonId")?, query("fileId").as_deref())
        }
        ("xcvoxel", "project") => project(path.next()?, path.next()?, path.next()),
        ("xcvoxel", "pack") => secure_address().map(OpenTarget::Pack),
        ("xcvoxel", "store") => secure_address().map(OpenTarget::Store),
        _ => None,
    }
}

/// Project on a page of Modrinth or CurseForge, as `(store id, project id)`.
pub fn project_of_page(address: &str) -> Option<(String, String)> {
    let url = Url::parse(address).ok()?;
    let mut path = url.path_segments()?.filter(|part| !part.is_empty());
    let store = match (url.host_str()?.trim_start_matches("www."), path.next()?) {
        (
            "modrinth.com",
            "mod" | "modpack" | "resourcepack" | "shader" | "datapack" | "plugin" | "project",
        ) => "modrinth",
        // The kind of project comes before its name.
        ("curseforge.com", "minecraft") if path.next().is_some() => "curseforge",
        _ => return None,
    };
    let name = path.next()?.to_string();
    // Other parts of the page, such as single versions, are only on the web.
    path.next().is_none().then(|| (store.to_string(), name))
}

fn project(store: &str, project: &str, version: Option<&str>) -> Option<OpenTarget> {
    let is_id = |id: &str| {
        (1..=100).contains(&id.len())
            && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c))
    };
    let ids = [Some(store), Some(project), version];
    ids.into_iter().flatten().all(is_id).then(|| OpenTarget::Project {
        store_id: store.to_string(),
        project_id: project.to_string(),
        version_id: version.map(str::to_string),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(arg: &str) -> Option<OpenTarget> {
        StartRequest::from_args([arg.to_string()], Path::new("folder")).open.pop()
    }

    fn project(store: &str, project: &str, version: Option<&str>) -> Option<OpenTarget> {
        Some(OpenTarget::Project {
            store_id: store.into(),
            project_id: project.into(),
            version_id: version.map(Into::into),
        })
    }

    #[test]
    fn files_are_recognized_by_their_kind() {
        let path = |name| Path::new("folder").join(name);
        assert_eq!(
            open("a.mrpack"),
            Some(OpenTarget::Pack(path("a.mrpack").display().to_string()))
        );
        assert_eq!(open("a.XCVPLUGIN"), Some(OpenTarget::Plugin(path("a.XCVPLUGIN"))));
        assert_eq!(open("notes.txt"), None);
        let pack = std::env::temp_dir().join("My Pack.mrpack");
        let link = Url::from_file_path(&pack).expect("absolute path");
        assert!(link.as_str().contains("My%20Pack"));
        assert_eq!(open(link.as_str()), Some(OpenTarget::Pack(pack.display().to_string())));
        assert_eq!(open("--smoke-exit-ms"), None);
    }

    #[test]
    fn links_only_name_what_to_show() {
        assert_eq!(open("modrinth://mod/AANobbMI"), project("modrinth", "AANobbMI", None));
        assert_eq!(
            open("curseforge://install?addonId=238222&fileId=5678"),
            project("curseforge", "238222", Some("5678"))
        );
        assert_eq!(open("xcvoxel://project/mine/lib/v1"), project("mine", "lib", Some("v1")));
        assert_eq!(
            open("xcvoxel://pack?url=https%3A%2F%2Fexample.org%2Fpack.toml"),
            Some(OpenTarget::Pack("https://example.org/pack.toml".into()))
        );
        assert_eq!(
            open("xcvoxel://store?url=https://mods.example.org"),
            Some(OpenTarget::Store("https://mods.example.org".into()))
        );
        for bad in [
            "xcvoxel://store?url=file:///C:/secret",
            "xcvoxel://project/mine/..%2F..%2Fother",
            "xcvoxel://launch/survival",
            "http://example.org/pack.toml",
            "modrinth://",
        ] {
            assert_eq!(open(bad), None, "{bad}");
        }
    }

    #[test]
    fn pages_of_projects_are_recognized() {
        let project = |address| project_of_page(address);
        let found = |store: &str, id: &str| Some((store.to_string(), id.to_string()));
        assert_eq!(project("https://modrinth.com/mod/sodium"), found("modrinth", "sodium"));
        assert_eq!(
            project("https://www.curseforge.com/minecraft/mc-mods/jei/"),
            found("curseforge", "jei")
        );
        for other in [
            "https://modrinth.com/mod/sodium/versions",
            "https://modrinth.com/user/jellysquid3",
            "https://www.curseforge.com/minecraft",
            "https://example.org/mod/sodium",
        ] {
            assert_eq!(project(other), None, "{other}");
        }
    }

    #[test]
    fn a_game_can_be_started_directly() {
        let args = ["--launch", "My World", "b.zip"].map(String::from);
        let request = StartRequest::from_args(args, Path::new(""));
        assert_eq!(request.launch.as_deref(), Some("My World"));
        assert_eq!(request.open, [OpenTarget::Pack("b.zip".into())]);

        let args = ["--launch", "id", "--server", "play.example.org:25566"].map(String::from);
        let request = StartRequest::from_args(args, Path::new(""));
        let server = QuickPlay::Server("play.example.org:25566".into());
        assert_eq!((request.quick_play, request.open), (Some(server), Vec::new()));
    }
}
