//! Technic packs do not name their mod loader. It is hidden in `bin/modpack.jar`.

use std::path::Path;

use serde_json::Value;
use xcvoxel_core::{LoaderKind, ZipReader};
use xcvoxel_store::PackPlan;

use crate::model::PackResult;

/// Find the loader and fill it into the plan. Returns whether `bin/modpack.jar` also has to be
/// merged into the game.
pub(crate) fn detect_loader(game_dir: &Path, plan: &mut PackPlan) -> PackResult<bool> {
    let bin = game_dir.join("bin");
    let jar = bin.join("modpack.jar");
    let mut zip = if jar.is_file() { Some(ZipReader::open(&jar)?) } else { None };

    let version_json = match &mut zip {
        Some(zip) if zip.contains("version.json") => Some(zip.read("version.json")?),
        _ => std::fs::read(bin.join("version.json")).ok(),
    };
    if let Some(raw) = version_json {
        if let Ok(version) = serde_json::from_slice::<Value>(&raw) {
            read_version(&version, plan);
        }
        return Ok(false);
    }
    let Some(zip) = &mut zip else { return Ok(false) };
    if zip.contains("forgeversion.properties") {
        let properties = zip.read_text("forgeversion.properties")?;
        let number = |key: &str| {
            properties.lines().find_map(|line| {
                let (name, value) = line.split_once('=')?;
                (name.trim() == format!("forge.{key}.number")).then(|| value.trim().to_string())
            })
        };
        let parts: Option<Vec<String>> =
            ["major", "minor", "revision", "build"].into_iter().map(number).collect();
        if let Some(parts) = parts {
            plan.loader = LoaderKind::Forge;
            plan.loader_version = Some(parts.join("."));
        }
    }
    // Old packs also put other mods into this file, so it is merged on top of Forge.
    Ok(true)
}

fn read_version(version: &Value, plan: &mut PackPlan) {
    if plan.mc_version.is_empty()
        && let Some(parent) = version["inheritsFrom"].as_str()
    {
        plan.mc_version = parent.to_string();
    }
    let game_args: Vec<&str> = version["arguments"]["game"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let argument = |name: &str| {
        let index = game_args.iter().position(|arg| *arg == name)?;
        game_args.get(index + 1).map(ToString::to_string)
    };
    if let Some(found) = argument("--fml.neoForgeVersion") {
        (plan.loader, plan.loader_version) = (LoaderKind::NeoForge, Some(found));
        return;
    }
    if let Some(found) = argument("--fml.forgeVersion") {
        (plan.loader, plan.loader_version) = (LoaderKind::Forge, Some(found));
        return;
    }
    for library in version["libraries"].as_array().into_iter().flatten() {
        let mut name = library["name"].as_str().unwrap_or_default().split(':');
        let (group, artifact, found) = (name.next(), name.next(), name.next().unwrap_or_default());
        let loader = match (group.unwrap_or_default(), artifact.unwrap_or_default()) {
            ("net.minecraftforge", "forge" | "minecraftforge") => LoaderKind::Forge,
            ("net.fabricmc", "fabric-loader") => LoaderKind::Fabric,
            ("org.quiltmc", "quilt-loader") => LoaderKind::Quilt,
            _ => continue,
        };
        // Forge writes `1.7.10-10.13.4.1614-1.7.10`.
        let mc = &plan.mc_version;
        let found = found.strip_prefix(&format!("{mc}-")).unwrap_or(found);
        let found = found.strip_suffix(&format!("-{mc}")).unwrap_or(found);
        (plan.loader, plan.loader_version) = (loader, Some(found.to_string()));
        return;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;

    use super::*;

    fn plan(mc: &str) -> PackPlan {
        PackPlan { mc_version: mc.into(), ..PackPlan::default() }
    }

    #[test]
    fn loaders_are_found_in_all_generations() {
        let tmp = TempDir::new().expect("temp dir");
        let jar = tmp.path().join("bin/modpack.jar");
        let write = |name: &str, content: &str| {
            let mut zip = ZipBuilder::create(&jar).expect("zip");
            zip.add_bytes(name, content.as_bytes()).expect("entry");
            zip.finish().expect("finish");
        };
        let version = json!({ "libraries": [{ "name": "org.x:y:1" },
            { "name": "net.minecraftforge:forge:1.7.10-10.13.4.1614-1.7.10" }] });
        write("version.json", &version.to_string());
        let mut old = plan("1.7.10");
        assert!(!detect_loader(tmp.path(), &mut old).expect("detect"));
        assert_eq!(old.loader_version.as_deref(), Some("10.13.4.1614"));

        let version = json!({ "inheritsFrom": "1.20.1", "libraries": [],
            "arguments": { "game": ["--fml.forgeVersion", "47.2.0", { "rules": [] }] } });
        write("version.json", &version.to_string());
        let mut modern = plan("");
        detect_loader(tmp.path(), &mut modern).expect("detect");
        assert_eq!((modern.mc_version.as_str(), modern.loader), ("1.20.1", LoaderKind::Forge));

        write(
            "forgeversion.properties",
            "#x\nforge.major.number=7\nforge.minor.number=8\nforge.revision.number=1\nforge.build.number=738\n",
        );
        let mut ancient = plan("1.5.2");
        assert!(detect_loader(tmp.path(), &mut ancient).expect("detect"));
        assert_eq!(ancient.loader_version.as_deref(), Some("7.8.1.738"));
    }
}
