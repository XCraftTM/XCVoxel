//! OptiFine, which may only be downloaded by users themselves. Its file is set up the way its
//! own installer does it.

use std::fs;
use std::path::Path;

use serde_json::json;
use xcvoxel_core::{InstanceRecord, LoaderKind, McVersion, ZipReader};
use xcvoxel_instance::{ContentKind, JarUse, content::import_file};
use xcvoxel_meta::{ComponentPatch, MojangMetaClient, run_java};
use xcvoxel_net::DownloadProgress;

use crate::error::{AppError, AppResult};
use crate::launcher::Launcher;

/// The component OptiFine becomes without a mod loader.
pub(crate) const OPTIFINE_UID: &str = "optifine.OptiFine";

/// What a file of OptiFine says about itself.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OptiFine {
    /// Like `1.8.9_HD_U_M5`.
    version: String,
    /// It can load itself into the game. Those for very old versions are only merged into it.
    has_tweaker: bool,
    /// The launch helper that comes with it.
    wrapper: Option<String>,
}

impl OptiFine {
    pub fn read(file: &Path, zip: &mut ZipReader) -> Option<Self> {
        let name = file.file_stem()?.to_str()?;
        let changes = zip.read_text("changelog.txt").unwrap_or_default();
        let version = match changes.lines().next().and_then(|line| line.strip_prefix("OptiFine ")) {
            Some(version) => version.trim(),
            None => name.split_once("OptiFine_")?.1,
        };
        let version = version.to_string();
        let is_plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
        version.chars().all(is_plain).then(|| Self {
            has_tweaker: zip.contains("optifine/OptiFineTweaker.class"),
            wrapper: zip.read_text("launchwrapper-of.txt").ok().map(|it| it.trim().to_string()),
            version,
        })
    }

    fn mc_version(&self) -> Option<McVersion> {
        let version = self.version.split('_').next()?;
        version.strip_suffix(".0").unwrap_or(version).parse().ok()
    }

    /// The component that starts the game with the files in the instance's `libraries` folder.
    fn component(&self) -> AppResult<ComponentPatch> {
        let version = &self.version;
        let local = |name: &str, version: &str| {
            json!({
                "name": format!("optifine:{name}:{version}"),
                "MMC-hint": "local",
                "MMC-filename": format!("{name}-{version}.jar"),
            })
        };
        let wrapper = match &self.wrapper {
            Some(version) => local("launchwrapper-of", version),
            None => json!({ "name": "net.minecraft:launchwrapper:1.12" }),
        };
        let component = json!({
            "formatVersion": 1,
            "uid": OPTIFINE_UID,
            "name": "OptiFine",
            "version": version,
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "+tweakers": ["optifine.OptiFineTweaker"],
            "libraries": [local("OptiFine", version), wrapper],
        });
        Ok(ComponentPatch::parse(component.to_string().as_bytes())?)
    }
}

impl Launcher {
    /// Put a file from OptiFine's website into an instance: with Forge it is a mod, without a
    /// loader it becomes a component.
    pub(crate) async fn add_optifine(
        &self,
        inst: &InstanceRecord,
        file: &Path,
        found: OptiFine,
        on_progress: impl Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    ) -> AppResult<()> {
        if found.mc_version() != inst.mc_version.parse().ok() {
            return Err(AppError::WrongOptiFine {
                found: found.version,
                needed: inst.mc_version.clone(),
            });
        }
        if !found.has_tweaker {
            return self.put_jar(inst, file, JarUse::InsideGame);
        }
        if inst.loader == LoaderKind::Forge {
            import_file(&self.game_dir(inst), file, ContentKind::Mod)?;
            return Ok(());
        }

        let meta = MojangMetaClient::new();
        let details = meta.fetch_version_details(self.net(), &inst.mc_version).await?;
        let client = self.client_jar(&details, on_progress.clone()).await?;
        let java = self.install_java(details.required_java_major(), on_progress).await?;
        // OptiFine consists of changes to the game's code. It applies them itself.
        let staging = self.staging()?;
        let patched = staging.path().join("OptiFine.jar");
        let arguments =
            [&client, file, &patched].map(|path: &Path| path.to_string_lossy().into_owned());
        let classes = [file.to_path_buf()];
        run_java(&java.path, &classes, "optifine.Patcher", &arguments, staging.path()).await?;

        let folder = self.instance_dir(inst).join("libraries");
        fs::create_dir_all(&folder).map_err(AppError::io(&folder))?;
        let library = folder.join(format!("OptiFine-{}.jar", found.version));
        fs::rename(&patched, &library).map_err(AppError::io(&library))?;
        if let Some(version) = &found.wrapper {
            let name = format!("launchwrapper-of-{version}.jar");
            ZipReader::open(file)?.extract(&name, &folder.join(&name))?;
        }
        self.put_patch(inst, &found.component()?).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use xcvoxel_core::ZipBuilder;

    use super::*;

    fn optifine(name: &str, files: &[(&str, &str)]) -> Option<OptiFine> {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let path = tmp.path().join(name);
        let mut zip = ZipBuilder::create(&path).expect("zip");
        for (name, content) in files {
            zip.add_bytes(name, content.as_bytes()).expect("file");
        }
        zip.finish().expect("finish");
        OptiFine::read(&path, &mut ZipReader::open(&path).expect("open"))
    }

    #[test]
    fn files_tell_their_version_and_how_they_start() {
        let files = [
            ("changelog.txt", "OptiFine 1.8.0_HD_U_I7\r\n - fixed"),
            ("optifine/OptiFineTweaker.class", ""),
            ("launchwrapper-of.txt", "2.2"),
        ];
        let new = optifine("renamed.jar", &files).expect("new");
        assert_eq!((new.version.as_str(), new.has_tweaker), ("1.8.0_HD_U_I7", true));
        assert_eq!(new.mc_version(), "1.8".parse().ok());
        let component = new.component().expect("component");
        assert_eq!(component.libraries[1].filename.as_deref(), Some("launchwrapper-of-2.2.jar"));

        let old = optifine("OptiFine_1.5.2_HD_U_D5.zip", &[("a.class", "")]).expect("old");
        assert_eq!((old.version.as_str(), old.has_tweaker), ("1.5.2_HD_U_D5", false));
        assert_eq!(optifine("Sodium.jar", &[("fabric.mod.json", "")]), None);
    }
}
