//! Native runner for Forge-style installers (Forge, NeoForge, Cleanroom).
//!
//! Modern loaders do not ship a patched game. Their installer JAR lists small Java programs
//! ("processors") which build the missing files from the Minecraft client. The results stay in
//! the shared libraries folder, so every build is only processed once.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing::{debug, info};
use xcvoxel_core::{ZipReader, safe_join, write_file_atomic};
use xcvoxel_net::{DownloadRequest, HashAlgorithm, NetClient, hash_file};

use crate::error::{MetaError, MetaResult};
use crate::libraries::published_sha1;
use crate::loaders::LoaderBundle;
use crate::maven::MavenCoord;
use crate::mojang::Library;
use crate::profile::ComponentPatch;

/// Lines of processor output kept for error messages.
const OUTPUT_TAIL: usize = 60;

/// Two instances with the same loader must not build the same files at once.
static RUN_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstallProfile {
    /// Coordinates of the loader JAR contained in the installer.
    pub path: Option<String>,
    pub data: HashMap<String, SidedValue>,
    pub processors: Vec<Processor>,
    /// Libraries only the processors need.
    pub libraries: Vec<Library>,
    /// Layout used before 2017.
    pub install: Option<LegacyInstall>,
    pub version_info: Option<ComponentPatch>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SidedValue {
    pub client: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Processor {
    pub jar: String,
    #[serde(default)]
    pub classpath: Vec<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub outputs: HashMap<String, String>,
    pub sides: Option<Vec<String>>,
}

impl Processor {
    fn runs_on_client(&self) -> bool {
        self.sides.as_ref().is_none_or(|sides| sides.iter().any(|side| side == "client"))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyInstall {
    pub path: String,
    pub file_path: String,
}

/// A downloaded installer together with its parsed instructions.
#[derive(Debug, Clone)]
pub struct LoaderInstaller {
    jar: PathBuf,
    profile: InstallProfile,
}

/// Where and with what an installer runs.
#[derive(Debug, Clone)]
pub struct InstallerRun<'a> {
    pub java: &'a Path,
    pub mc_version: &'a str,
    pub minecraft_jar: &'a Path,
    /// Folder that contains `libraries_dir`; processors build paths from it.
    pub root: &'a Path,
    pub libraries_dir: &'a Path,
}

/// Files a finished run produced. Stored next to the installer.
#[derive(Debug, Default, Deserialize, Serialize)]
struct Receipt {
    files: Vec<(String, u64)>,
}

impl LoaderInstaller {
    /// Download the installer (verified against the checksum on the same server) and read the
    /// loader profile from it. `repair` checks an installer that is there once more, and lets it
    /// build its files again.
    pub async fn fetch(
        net: &NetClient,
        url: &str,
        cache_dir: &Path,
        repair: bool,
    ) -> MetaResult<LoaderBundle> {
        let file_name = url.rsplit('/').next().unwrap_or("installer.jar");
        let jar = safe_join(&cache_dir.join("installers"), file_name)?;
        if repair {
            let _ = fs::remove_file(receipt_path(&jar));
        }
        // An installer that was verified once does not need the network again.
        let is_there = jar.is_file();
        if repair || !is_there {
            let hash = published_sha1(net, url).await;
            // Without a checksum, there is nothing to compare it with.
            if hash.is_some() || !is_there {
                net.download_file(&DownloadRequest::new(url, &jar, file_name).hash(hash)).await?;
            }
        }
        tokio::task::spawn_blocking(move || Self::open(jar))
            .await
            .map_err(|err| MetaError::Parse(err.to_string()))?
    }

    pub fn open(jar: PathBuf) -> MetaResult<LoaderBundle> {
        let mut archive = ZipReader::open(&jar)?;
        let mut profile: InstallProfile = parse_json(&archive.read("install_profile.json")?)?;
        let patch = match profile.version_info.take() {
            Some(patch) => patch,
            None => ComponentPatch::parse(&archive.read("version.json")?)?,
        };
        Ok(LoaderBundle { patch, installer: Some(Self { jar, profile }) })
    }

    /// Libraries needed by the processors, not by the game.
    pub fn tool_libraries(&self) -> &[Library] {
        if self.profile.processors.is_empty() { &[] } else { &self.profile.libraries }
    }

    pub fn has_processors(&self) -> bool {
        self.profile.processors.iter().any(Processor::runs_on_client)
    }

    /// Whether all files of an earlier run are still there.
    pub fn is_done(&self, libraries_dir: &Path) -> bool {
        let Ok(raw) = fs::read(receipt_path(&self.jar)) else {
            return false;
        };
        let Ok(receipt) = serde_json::from_slice::<Receipt>(&raw) else {
            return false;
        };
        receipt.files.iter().all(|(path, size)| {
            safe_join(libraries_dir, path)
                .is_ok_and(|file| fs::metadata(file).is_ok_and(|meta| meta.len() == *size))
        })
    }

    /// Copy the libraries packed into the installer to the libraries folder and return their
    /// paths there. They exist nowhere else, so nobody should try to download them.
    pub fn unpack_libraries(&self, libraries_dir: &Path) -> MetaResult<Vec<String>> {
        let mut archive = ZipReader::open(&self.jar)?;
        if let Some(install) = &self.profile.install {
            let coord = parse_coord(&install.path)?;
            let path = coord.path();
            archive.extract(&install.file_path, &safe_join(libraries_dir, &path)?)?;
            return Ok(vec![path]);
        }
        Ok(archive.extract_tree("maven/", libraries_dir, |_| true)?)
    }

    /// Run all client processors whose results are missing. `on_step` receives the current step,
    /// the number of steps and the name of the tool.
    pub async fn run(
        &self,
        run: &InstallerRun<'_>,
        on_step: impl Fn(usize, usize, &str),
    ) -> MetaResult<()> {
        let _guard = RUN_LOCK.lock().await;
        if self.is_done(run.libraries_dir) {
            return Ok(());
        }
        let work_dir = tempfile::TempDir::new()
            .map_err(|source| MetaError::Io { path: std::env::temp_dir(), source })?;
        let variables = self.variables(run, work_dir.path())?;
        let steps: Vec<&Processor> =
            self.profile.processors.iter().filter(|p| p.runs_on_client()).collect();

        for (index, processor) in steps.iter().enumerate() {
            let tool = parse_coord(&processor.jar)?;
            on_step(index, steps.len(), &tool.artifact);
            run_processor(processor, &tool, run, &variables, work_dir.path()).await?;
        }
        self.write_receipt(run.libraries_dir)?;
        info!(installer = %self.jar.display(), steps = steps.len(), "loader files are ready");
        Ok(())
    }

    fn variables(
        &self,
        run: &InstallerRun<'_>,
        work_dir: &Path,
    ) -> MetaResult<HashMap<String, String>> {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let mut variables = HashMap::from([
            ("SIDE".to_string(), "client".to_string()),
            ("MINECRAFT_JAR".to_string(), text(run.minecraft_jar)),
            ("MINECRAFT_VERSION".to_string(), run.mc_version.to_string()),
            ("ROOT".to_string(), text(run.root)),
            ("INSTALLER".to_string(), text(&self.jar)),
            ("LIBRARY_DIR".to_string(), text(run.libraries_dir)),
        ]);
        let mut archive = ZipReader::open(&self.jar)?;
        for (key, value) in &self.profile.data {
            let value = &value.client;
            let resolved = if let Some(literal) = quoted(value, '\'', '\'') {
                literal.to_string()
            } else if let Some(coord) = quoted(value, '[', ']') {
                text(&library_path(run.libraries_dir, coord)?)
            } else {
                // A file inside the installer, for example `/data/client.lzma`.
                let entry = value.trim_start_matches('/');
                let target = safe_join(work_dir, entry)?;
                archive.extract(entry, &target)?;
                text(&target)
            };
            variables.insert(key.clone(), resolved);
        }
        Ok(variables)
    }

    fn write_receipt(&self, libraries_dir: &Path) -> MetaResult<()> {
        let mut receipt = Receipt::default();
        for value in self.profile.data.values() {
            let Some(coord) = quoted(&value.client, '[', ']') else { continue };
            let path = parse_coord(coord)?.path();
            if let Ok(meta) = fs::metadata(safe_join(libraries_dir, &path)?)
                && meta.is_file()
            {
                receipt.files.push((path, meta.len()));
            }
        }
        receipt.files.sort();
        let json =
            serde_json::to_vec_pretty(&receipt).map_err(|err| MetaError::Parse(err.to_string()))?;
        write_file_atomic(&receipt_path(&self.jar), &json)?;
        Ok(())
    }
}

/// Says that the installer has built its files.
fn receipt_path(jar: &Path) -> PathBuf {
    jar.with_extension("done.json")
}

async fn run_processor(
    processor: &Processor,
    tool: &MavenCoord,
    run: &InstallerRun<'_>,
    variables: &HashMap<String, String>,
    work_dir: &Path,
) -> MetaResult<()> {
    let mut outputs = Vec::new();
    for (path, sha1) in &processor.outputs {
        let path = PathBuf::from(substitute(path, run.libraries_dir, variables)?);
        outputs.push((path, substitute(sha1, run.libraries_dir, variables)?));
    }
    if !outputs.is_empty() && outputs.iter().all(|(path, sha1)| has_sha1(path, sha1)) {
        debug!(tool = %tool, "outputs are up to date");
        return Ok(());
    }

    let tool_jar = safe_join(run.libraries_dir, &tool.path())?;
    let mut class_path = vec![tool_jar.clone()];
    for entry in &processor.classpath {
        class_path.push(library_path(run.libraries_dir, entry)?);
    }
    let main_class = main_class_of(&tool_jar)?;
    let args = processor
        .args
        .iter()
        .map(|arg| substitute(arg, run.libraries_dir, variables))
        .collect::<MetaResult<Vec<String>>>()?;

    run_java(run.java, &class_path, &main_class, &args, work_dir).await?;
    match outputs.iter().find(|(path, sha1)| !has_sha1(path, sha1)) {
        Some((path, _)) => Err(MetaError::Processor {
            step: main_class,
            status: format!("wrong checksum for {}", path.display()),
            output: String::new(),
        }),
        None => Ok(()),
    }
}

/// Run a small Java program and wait for it. What it said last is part of the error.
pub async fn run_java(
    java: &Path,
    class_path: &[PathBuf],
    main_class: &str,
    args: &[String],
    work_dir: &Path,
) -> MetaResult<()> {
    let separator = if cfg!(windows) { ";" } else { ":" };
    let class_path: Vec<String> =
        class_path.iter().map(|path| path.to_string_lossy().into_owned()).collect();
    let mut command = Command::new(java);
    command
        .arg("-cp")
        .arg(class_path.join(separator))
        .arg(main_class)
        .args(args)
        .current_dir(work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

    let java_error = |source| MetaError::Io { path: java.to_path_buf(), source };
    let mut child = command.spawn().map_err(java_error)?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let (out_tail, err_tail) = tokio::join!(collect_tail(stdout), collect_tail(stderr));
    let status = child.wait().await.map_err(java_error)?;

    if status.success() {
        return Ok(());
    }
    Err(MetaError::Processor {
        step: main_class.to_string(),
        status: status.to_string(),
        output: out_tail.iter().chain(&err_tail).cloned().collect::<Vec<_>>().join("\n"),
    })
}

async fn collect_tail(stream: Option<impl tokio::io::AsyncRead + Unpin>) -> VecDeque<String> {
    let mut tail = VecDeque::new();
    let Some(stream) = stream else {
        return tail;
    };
    let mut lines = BufReader::new(stream).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if tail.len() == OUTPUT_TAIL {
            tail.pop_front();
        }
        tail.push_back(line);
    }
    tail
}

/// Resolve one argument: `[coordinates]` become a library path, `{NAME}` its variable.
fn substitute(
    raw: &str,
    libraries_dir: &Path,
    variables: &HashMap<String, String>,
) -> MetaResult<String> {
    if let Some(coord) = quoted(raw, '[', ']') {
        return Ok(library_path(libraries_dir, coord)?.to_string_lossy().into_owned());
    }
    if let Some(literal) = quoted(raw, '\'', '\'') {
        return Ok(literal.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find('}') else {
            break;
        };
        let name = &rest[start + 1..start + len];
        let value = variables
            .get(name)
            .ok_or_else(|| MetaError::Parse(format!("unknown installer variable '{name}'")))?;
        out.push_str(value);
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn quoted(raw: &str, open: char, close: char) -> Option<&str> {
    raw.strip_prefix(open)?.strip_suffix(close)
}

fn library_path(libraries_dir: &Path, coord: &str) -> MetaResult<PathBuf> {
    Ok(safe_join(libraries_dir, &parse_coord(coord)?.path())?)
}

fn parse_coord(raw: &str) -> MetaResult<MavenCoord> {
    MavenCoord::parse(raw)
        .ok_or_else(|| MetaError::Parse(format!("invalid library coordinates '{raw}'")))
}

fn has_sha1(path: &Path, sha1: &str) -> bool {
    path.is_file()
        && hash_file(path, HashAlgorithm::Sha1).is_ok_and(|hash| hash.eq_ignore_ascii_case(sha1))
}

fn main_class_of(jar: &Path) -> MetaResult<String> {
    let manifest = ZipReader::open(jar)?.read_text("META-INF/MANIFEST.MF")?;
    manifest_value(&manifest, "Main-Class")
        .ok_or_else(|| MetaError::Parse(format!("{} has no main class", jar.display())))
}

/// Read a manifest attribute. Long lines continue on the next line after one space.
fn manifest_value(manifest: &str, key: &str) -> Option<String> {
    let unfolded = manifest.replace("\r\n", "\n").replace("\n ", "");
    unfolded.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case(key).then(|| value.trim().to_string())
    })
}

fn parse_json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> MetaResult<T> {
    serde_json::from_slice(bytes).map_err(|err| MetaError::Parse(err.to_string()))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;

    use super::*;

    fn write_zip(path: &Path, entries: &[(&str, &str)]) {
        let mut builder = ZipBuilder::create(path).expect("create");
        for (name, content) in entries {
            builder.add_bytes(name, content.as_bytes()).expect("add entry");
        }
        builder.finish().expect("finish");
    }

    #[test]
    fn substitutes_variables_coordinates_and_literals() {
        let variables = HashMap::from([
            ("SIDE".to_string(), "client".to_string()),
            ("ROOT".to_string(), "/data".to_string()),
        ]);
        let libs = Path::new("libs");
        let sub = |raw: &str| substitute(raw, libs, &variables);
        assert_eq!(sub("{ROOT}/libraries/{SIDE}").expect("vars"), "/data/libraries/client");
        assert_eq!(sub("'plain {text}'").expect("literal"), "plain {text}");
        let path = sub("[a.b:c:1:x@txt]").expect("coord").replace('\\', "/");
        assert_eq!(path, "libs/a/b/c/1/c-1-x.txt");
        assert!(sub("{MISSING}").is_err());
    }

    #[test]
    fn reads_folded_manifest_lines() {
        let manifest = "Manifest-Version: 1.0\r\nMain-Class: net.example.very.long.\r\n Tool\r\n";
        assert_eq!(
            manifest_value(manifest, "main-class").as_deref(),
            Some("net.example.very.long.Tool")
        );
    }

    #[test]
    fn unpacks_bundled_libraries_but_never_outside_the_folder() {
        let tmp = TempDir::new().expect("temp dir");
        let version = r#"{"id": "x", "mainClass": "Main"}"#;
        let good = tmp.path().join("good.jar");
        write_zip(
            &good,
            &[
                ("install_profile.json", r#"{"spec": 0, "path": null}"#),
                ("version.json", version),
                ("maven/net/forge/1/forge-1.jar", "jar"),
            ],
        );
        let bundle = LoaderInstaller::open(good).expect("open");
        assert_eq!(bundle.patch.main_class.as_deref(), Some("Main"));
        let installer = bundle.installer.expect("installer");
        assert!(!installer.has_processors());
        let libs = tmp.path().join("libraries");
        installer.unpack_libraries(&libs).expect("unpack");
        assert!(libs.join("net/forge/1/forge-1.jar").is_file());

        let evil = tmp.path().join("evil.jar");
        write_zip(
            &evil,
            &[
                ("install_profile.json", "{}"),
                ("version.json", version),
                ("maven/../../evil.txt", "x"),
            ],
        );
        let installer = LoaderInstaller::open(evil).expect("open").installer.expect("installer");
        assert!(installer.unpack_libraries(&libs).is_err());
        assert!(!tmp.path().join("evil.txt").exists());
    }

    #[test]
    fn legacy_installers_carry_the_profile_and_one_universal_jar() {
        let tmp = TempDir::new().expect("temp dir");
        let jar = tmp.path().join("forge.jar");
        write_zip(
            &jar,
            &[
                (
                    "install_profile.json",
                    r#"{"install": {"path": "net.minecraftforge:forge:1.7.10-10",
                        "filePath": "forge-universal.jar"},
                        "versionInfo": {"id": "f", "inheritsFrom": "1.7.10",
                        "mainClass": "net.minecraft.launchwrapper.Launch"}}"#,
                ),
                ("forge-universal.jar", "universal"),
            ],
        );
        let bundle = LoaderInstaller::open(jar).expect("open");
        assert_eq!(bundle.patch.main_class.as_deref(), Some("net.minecraft.launchwrapper.Launch"));
        bundle.installer.expect("installer").unpack_libraries(tmp.path()).expect("unpack");
        let target = tmp.path().join("net/minecraftforge/forge/1.7.10-10/forge-1.7.10-10.jar");
        assert_eq!(fs::read_to_string(target).expect("jar"), "universal");
    }

    #[tokio::test]
    async fn repairing_forgets_what_the_installer_has_built() {
        let tmp = TempDir::new().expect("temp dir");
        let jar = tmp.path().join("installers/x-installer.jar");
        write_zip(&jar, &[("install_profile.json", "{}"), ("version.json", "{}")]);
        // Without an address, the installer cannot be compared with anything and stays.
        let url = "x-installer.jar";
        let net = NetClient::new(None, false).expect("client");
        let fetch = async |repair| {
            let bundle = LoaderInstaller::fetch(&net, url, tmp.path(), repair).await;
            bundle.expect("fetch").installer.expect("installer")
        };
        fetch(false).await.write_receipt(tmp.path()).expect("receipt");
        assert!(fetch(false).await.is_done(tmp.path()));
        assert!(!fetch(true).await.is_done(tmp.path()));
    }

    #[test]
    fn a_receipt_is_only_valid_while_its_files_exist() {
        let tmp = TempDir::new().expect("temp dir");
        let libs = tmp.path().join("libraries");
        let patched = libs.join("net/neoforged/neoforge/1/neoforge-1-client.jar");
        fs::create_dir_all(patched.parent().expect("parent")).expect("dirs");
        fs::write(&patched, "patched").expect("write");
        let profile: InstallProfile = parse_json(
            br#"{"data": {"PATCHED": {"client": "[net.neoforged:neoforge:1:client]", "server": ""},
                 "SHA": {"client": "'abc'", "server": ""}}}"#,
        )
        .expect("profile");
        let installer = LoaderInstaller { jar: tmp.path().join("neo.jar"), profile };
        assert!(!installer.is_done(&libs));
        installer.write_receipt(&libs).expect("receipt");
        assert!(installer.is_done(&libs));
        fs::write(&patched, "cut").expect("damage");
        assert!(!installer.is_done(&libs));
    }
}
