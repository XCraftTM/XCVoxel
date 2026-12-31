//! Instances of Prism Launcher, MultiMC and their relatives, as ZIP or folder.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use xcvoxel_core::{
    ArgumentOptions, JavaOptions, LaunchCommands, LoaderKind, MemoryOptions, WindowOptions,
    ZipReader,
};
use xcvoxel_instance::{CustomPatch, InstanceSettings, LinkedPack};
use xcvoxel_store::PackPlan;

use super::{find_shallow, invalid};
use crate::model::{Notice, Overrides, PackError, PackResult, PreparedPack};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MmcPack {
    #[serde(default)]
    pub components: Vec<Component>,
    pub format_version: u32,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Component {
    pub uid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_name: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dependency_only: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub important: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
}

/// Folders next to the game folder that belong to the components.
pub(crate) const INSTANCE_FOLDERS: [&str; 3] = ["patches", "jarmods", "libraries"];

/// `instance.cfg` is an INI file with escaped strings.
pub(crate) struct Config(BTreeMap<String, String>);

impl Config {
    pub fn parse(raw: &str) -> Self {
        let mut section = "General";
        let mut values = BTreeMap::new();
        for line in raw.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
                section = name;
            } else if section == "General"
                && let Some((key, value)) = line.split_once('=')
            {
                values.insert(key.trim().to_string(), unescape(value.trim()));
            }
        }
        Self(values)
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str).filter(|value| !value.is_empty())
    }

    pub fn flag(&self, key: &str) -> bool {
        self.get(key).is_some_and(|value| value.eq_ignore_ascii_case("true"))
    }

    pub fn number<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        self.get(key)?.parse().ok()
    }
}

fn unescape(raw: &str) -> String {
    let inner = raw.strip_prefix('"').and_then(|raw| raw.strip_suffix('"')).unwrap_or(raw);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Settings that make sense outside of the other launcher. `commands` are only taken over from
/// the user's own instances.
pub(crate) fn settings_from(config: &Config, own: bool) -> InstanceSettings {
    let mut settings = InstanceSettings::default();
    let game = &mut settings.game;
    if config.flag("OverrideMemory")
        && let Some(max) = config.number("MaxMemAlloc")
    {
        let memory = MemoryOptions::up_to(max);
        let min_mb = config.number("MinMemAlloc").unwrap_or(memory.min_mb).min(max);
        game.memory = Some(MemoryOptions { min_mb, ..memory });
    }
    if config.flag("OverrideJavaArgs")
        && let Some(args) = config.get("JvmArgs")
    {
        let java = args.replace('\n', " ").trim().to_string();
        game.arguments = Some(ArgumentOptions { java, ..ArgumentOptions::default() });
    }
    if config.flag("OverrideWindow") {
        game.window = Some(WindowOptions {
            width: config.number("MinecraftWinWidth"),
            height: config.number("MinecraftWinHeight"),
            ..WindowOptions::default()
        });
    }
    if own {
        settings.notes = config.get("notes").unwrap_or_default().to_string();
        if config.flag("OverrideJavaLocation") && !config.flag("AutomaticJava") {
            let path = config.get("JavaPath").map(PathBuf::from);
            game.java = path
                .filter(|path| path.is_absolute())
                .map(|path| JavaOptions { path: Some(path), ..JavaOptions::default() });
        }
        if config.flag("OverrideCommands") {
            game.commands = Some(LaunchCommands {
                pre_launch: config.get("PreLaunchCommand").unwrap_or_default().to_string(),
                wrapper: config.get("WrapperCommand").unwrap_or_default().to_string(),
                post_exit: config.get("PostExitCommand").unwrap_or_default().to_string(),
            });
        }
    } else {
        // Arguments can start programs too.
        let risky = ["-javaagent", "-agentlib", "-agentpath", "-XX:OnError", "-XX:OnOutOfMemory"];
        game.arguments.take_if(|args| risky.iter().any(|flag| args.java.contains(flag)));
    }
    let id = |key: &str| config.get(key).unwrap_or_default().to_string();
    if config.flag("ManagedPack") && !id("ManagedPackID").is_empty() {
        settings.pack = Some(LinkedPack {
            store_id: match config.get("ManagedPackType") {
                Some("flame") => "curseforge".to_string(),
                other => other.unwrap_or_default().to_string(),
            },
            project_id: id("ManagedPackID"),
            version_id: id("ManagedPackVersionID"),
            name: id("ManagedPackName"),
            version: id("ManagedPackVersionName"),
        });
    }
    settings
}

/// Read the component list: Minecraft, loader, LWJGL override and custom patches.
pub(crate) fn apply_components(
    pack: MmcPack,
    has_patch: impl Fn(&str) -> bool,
    plan: &mut PackPlan,
    settings: &mut InstanceSettings,
) -> PackResult<()> {
    if pack.format_version != 1 {
        return Err(PackError::Invalid(format!("unknown version {}", pack.format_version)));
    }
    for component in pack.components {
        let file = format!("{}.json", component.uid);
        if has_patch(&file) {
            settings.patches.push(CustomPatch {
                name: component.cached_name.clone().unwrap_or_else(|| component.uid.clone()),
                file,
                enabled: !component.disabled,
            });
        }
        let Some(version) = component.version else { continue };
        if component.uid == "net.minecraft" {
            plan.mc_version = version;
        } else if component.uid == "org.lwjgl" || component.uid == "org.lwjgl3" {
            if !component.dependency_only {
                settings.lwjgl_version = Some(version);
            }
        } else if let Some(loader) = loader_of(&component.uid)
            && !component.disabled
        {
            plan.loader = loader;
            plan.loader_version = Some(version);
        }
    }
    if plan.mc_version.is_empty() {
        return Err(PackError::Invalid("no Minecraft version".into()));
    }
    Ok(())
}

fn loader_of(uid: &str) -> Option<LoaderKind> {
    LoaderKind::ALL.into_iter().find(|loader| loader.component_uid() == Some(uid))
}

/// Very old instances only name a version in their configuration.
pub(crate) fn legacy_components(config: &Config) -> Option<MmcPack> {
    let part = |uid: &str, version: &str| Component {
        uid: uid.to_string(),
        version: Some(version.to_string()),
        ..Component::default()
    };
    let mut components = vec![part("net.minecraft", config.get("IntendedVersion")?)];
    components.extend(config.get("ForgeVersion").map(|v| part("net.minecraftforge", v)));
    components.extend(config.get("LiteloaderVersion").map(|v| part("com.mumfrey.liteloader", v)));
    Some(MmcPack { components, format_version: 1 })
}

pub(super) fn read(path: &Path) -> PackResult<PreparedPack> {
    if path.is_dir() {
        return read_folder(path);
    }
    let mut zip = ZipReader::open(path)?;
    let root = find_shallow(&zip, "mmc-pack.json")
        .or_else(|| find_shallow(&zip, "instance.cfg"))
        .ok_or(PackError::UnknownFormat)?;
    let config_name = format!("{root}instance.cfg");
    let config = if zip.contains(&config_name) {
        Config::parse(&zip.read_text(&config_name)?)
    } else {
        Config::parse("")
    };
    let pack_name = format!("{root}mmc-pack.json");
    let pack = if zip.contains(&pack_name) {
        serde_json::from_slice(&zip.read(&pack_name)?).map_err(invalid)?
    } else {
        legacy_components(&config).ok_or(PackError::UnknownFormat)?
    };
    let mut settings = settings_from(&config, false);
    let mut plan = plan_from(&config, path);
    apply_components(
        pack,
        |file| zip.contains(&format!("{root}patches/{file}")),
        &mut plan,
        &mut settings,
    )?;
    let game = ["minecraft/", ".minecraft/"]
        .into_iter()
        .map(|folder| format!("{root}{folder}"))
        .find(|prefix| zip.files().any(|file| file.starts_with(prefix)))
        .unwrap_or_else(|| format!("{root}.minecraft/"));
    let icon = config.get("iconKey").and_then(|key| {
        let name = ["png", "webp", "jpg", "jpeg"]
            .into_iter()
            .map(|ext| format!("{root}{key}.{ext}"))
            .find(|name| zip.contains(name))?;
        zip.read(&name).ok()
    });
    let mut overrides = vec![Overrides::new(path, game)];
    for folder in INSTANCE_FOLDERS {
        let part = Overrides::instance_folder(path, &root, folder);
        if zip.files().any(|file| file.starts_with(&part.prefix)) {
            overrides.push(part);
        }
    }
    let commands = ["PreLaunchCommand", "WrapperCommand", "PostExitCommand"];
    let notices = if commands.iter().any(|key| config.get(key).is_some()) {
        vec![Notice::CommandsRemoved]
    } else {
        Vec::new()
    };
    Ok(PreparedPack {
        plan,
        summary: config.get("notes").unwrap_or_default().to_string(),
        overrides,
        link: settings.pack.take(),
        settings,
        icon,
        notices,
        is_instance: true,
        ..PreparedPack::default()
    })
}

fn plan_from(config: &Config, path: &Path) -> PackPlan {
    let fallback = path.file_stem().map(|name| name.to_string_lossy().into_owned());
    PackPlan {
        name: config.get("name").map(str::to_string).or(fallback).unwrap_or_default(),
        version: config.get("ExportVersion").unwrap_or_default().to_string(),
        ..PackPlan::default()
    }
}

/// A single instance folder the user picked.
fn read_folder(path: &Path) -> PackResult<PreparedPack> {
    let (mut plan, mut settings, config) = read_instance_folder(path, false)?;
    plan.name = config.get("name").map_or(plan.name, str::to_string);
    let game = if path.join("minecraft").is_dir() { "minecraft" } else { ".minecraft" };
    let mut overrides = vec![Overrides::new(path.join(game), "")];
    overrides.extend(
        INSTANCE_FOLDERS
            .into_iter()
            .filter(|folder| path.join(folder).is_dir())
            .map(|folder| Overrides::instance_folder(path, "", folder)),
    );
    Ok(PreparedPack {
        plan,
        overrides,
        link: settings.pack.take(),
        settings,
        is_instance: true,
        ..PreparedPack::default()
    })
}

pub(crate) fn read_instance_folder(
    path: &Path,
    own: bool,
) -> PackResult<(PackPlan, InstanceSettings, Config)> {
    let read = |name: &str| {
        let file = path.join(name);
        std::fs::read_to_string(&file).map_err(PackError::io(file))
    };
    let config = Config::parse(&read("instance.cfg")?);
    let pack = match read("mmc-pack.json") {
        Ok(raw) => serde_json::from_str(&raw).map_err(invalid)?,
        Err(err) => legacy_components(&config).ok_or(err)?,
    };
    let mut settings = settings_from(&config, own);
    let mut plan = plan_from(&config, path);
    let patches = path.join("patches");
    apply_components(pack, |file| patches.join(file).is_file(), &mut plan, &mut settings)?;
    Ok((plan, settings, config))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configurations_are_read_with_their_overrides() {
        let config = Config::parse(
            "[General]\nname=\"My \\\"Pack\\\"\"\nOverrideMemory=true\nMaxMemAlloc=4096\n\
             OverrideWindow=false\nMinecraftWinWidth=100\nOverrideCommands=true\n\
             PreLaunchCommand=evil.exe\nOverrideJavaArgs=true\nJvmArgs=-Da=1\\n-Db=2\n[UI]\nname=x\n",
        );
        assert_eq!(config.get("name"), Some("My \"Pack\""));
        let foreign = settings_from(&config, false);
        assert_eq!(foreign.game.memory.expect("memory").max_mb, 4096);
        assert_eq!(foreign.game.arguments.expect("arguments").java, "-Da=1 -Db=2");
        assert!(foreign.game.window.is_none() && foreign.game.commands.is_none());
        let own = settings_from(&config, true).game;
        assert_eq!(own.commands.expect("commands").pre_launch, "evil.exe");
    }

    #[test]
    fn components_become_loader_and_patches() {
        let pack: MmcPack = serde_json::from_str(
            r#"{"formatVersion":1,"components":[
            {"uid":"org.lwjgl3","version":"3.3.3","dependencyOnly":true},
            {"uid":"net.minecraft","version":"1.20.1","important":true},
            {"uid":"net.minecraftforge","version":"47.2.0"},
            {"uid":"custom.jarmod.1","cachedName":"Jar mod","disabled":true}]}"#,
        )
        .expect("pack");
        let (mut plan, mut settings) = (PackPlan::default(), InstanceSettings::default());
        apply_components(pack, |file| file.starts_with("custom"), &mut plan, &mut settings)
            .expect("components");
        assert_eq!((plan.mc_version.as_str(), plan.loader), ("1.20.1", LoaderKind::Forge));
        assert_eq!(settings.lwjgl_version, None);
        assert_eq!(settings.patches[0].name, "Jar mod");
        assert!(!settings.patches[0].enabled);
    }
}
