//! Replacing the files of the launcher.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, io};

use tempfile::TempDir;
use tokio::task::spawn_blocking;
use xcvoxel_core::ZipReader;
use xcvoxel_net::{DownloadProgress, DownloadRequest, ExpectedHash, NetClient, verify_file};

use crate::process;
use crate::release::{PackageKind, Release};
use crate::{UpdateError, UpdateResult};

/// Lets the launcher keep its data next to the program. Whether it exists is up to the user.
const PORTABLE_MARKER: &str = "portable.txt";

/// New files wait in a folder next to the old ones, so they only have to be renamed.
const STAGING_PREFIX: &str = ".update-";

/// How this copy of the launcher came onto the computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installation {
    /// By the installer for Windows.
    Installer,
    /// Unpacked into this folder.
    Portable(PathBuf),
    AppImage(PathBuf),
    /// This `.app` folder.
    MacApp(PathBuf),
    /// By a package manager, which also takes care of updates.
    Managed,
}

/// A verified update package waiting on disk to be applied when the user restarts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub release: Release,
    package: PathBuf,
    sha256: String,
    installation: Installation,
}

impl StagedUpdate {
    /// Put the downloaded files into place and return how to start the new version.
    pub fn apply(&self) -> UpdateResult<Restart> {
        let valid = verify_file(&self.package, &ExpectedHash::sha256(&self.sha256))?;
        if !valid {
            return Err(UpdateError::BadRelease(
                "the downloaded update file is missing or damaged".into(),
            ));
        }
        self.installation.replace_with(&self.package)
    }

    pub fn package_path(&self) -> &Path {
        &self.package
    }
}

/// Starts the new version. Only useful when this one is about to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restart {
    program: PathBuf,
    args: Vec<OsString>,
}

impl Restart {
    /// Tells the new version to wait until the old one is gone.
    pub const FLAG: &'static str = "--updated";

    fn new<A: Into<OsString>>(
        program: impl Into<PathBuf>,
        args: impl IntoIterator<Item = A>,
    ) -> Self {
        Self { program: program.into(), args: args.into_iter().map(Into::into).collect() }
    }

    pub fn start(&self) -> io::Result<()> {
        Command::new(&self.program).args(&self.args).spawn().map(drop)
    }
}

impl Installation {
    pub fn detect() -> Self {
        std::env::current_exe().map_or(Self::Managed, |program| Self::of(&program, app_image()))
    }

    fn of(program: &Path, app_image: Option<PathBuf>) -> Self {
        let Some(folder) = program.parent() else {
            return Self::Managed;
        };
        if cfg!(windows) {
            return if folder.join("uninstall.exe").is_file() {
                Self::Installer
            } else {
                Self::Portable(folder.to_path_buf())
            };
        }
        if let Some(app_image) = app_image {
            return Self::AppImage(app_image);
        }
        // XCVoxel.app/Contents/MacOS/xcvoxel
        let bundle = program.ancestors().nth(3).filter(|dir| {
            dir.extension() == Some(OsStr::new("app")) && folder.ends_with("Contents/MacOS")
        });
        bundle.map_or(Self::Managed, |dir| Self::MacApp(dir.to_path_buf()))
    }

    /// What this kind of installation is updated with.
    pub fn package(&self) -> Option<PackageKind> {
        match self {
            Self::Installer => Some(PackageKind::Installer),
            Self::Portable(_) => Some(PackageKind::Portable),
            Self::AppImage(_) => Some(PackageKind::AppImage),
            Self::MacApp(_) => Some(PackageKind::MacApp),
            Self::Managed => None,
        }
    }

    /// Whether the launcher can install this release itself.
    pub fn can_install(&self, release: &Release) -> bool {
        self.package().is_some_and(|kind| release.file(kind).is_some())
    }

    /// Download and SHA-256 verify a release into `work_dir` without modifying the running
    /// installation yet. Call [`StagedUpdate::apply`] right before restarting.
    pub async fn download<P>(
        &self,
        net: &NetClient,
        release: &Release,
        work_dir: &Path,
        on_progress: P,
    ) -> UpdateResult<StagedUpdate>
    where
        P: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        let kind = self.package().ok_or(UpdateError::NoFile)?;
        let file = release.file(kind).ok_or(UpdateError::NoFile)?;
        let package = xcvoxel_core::safe_join(work_dir, &file.name)?;
        let expected = ExpectedHash::sha256(&file.sha256);

        let check_path = package.clone();
        let check_hash = expected.clone();
        let already_verified = spawn_blocking(move || verify_file(&check_path, &check_hash))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false);
        if already_verified {
            on_progress(DownloadProgress {
                completed_files: 1,
                total_files: 1,
                downloaded_bytes: file.size,
                total_bytes: file.size,
                current_label: file.name.clone(),
            });
        } else {
            let request = DownloadRequest::new(&file.url, &package, &file.name)
                .hash(Some(expected))
                .size(Some(file.size));
            // Nobody else needs a copy of it.
            net.without_blobs().download_batch(vec![request], 1, on_progress).await?;
        }

        Ok(StagedUpdate {
            release: release.clone(),
            package,
            sha256: file.sha256.clone(),
            installation: self.clone(),
        })
    }

    /// Download a release and put it in place. It runs after the restart.
    pub async fn install<P>(
        &self,
        net: &NetClient,
        release: &Release,
        work_dir: &Path,
        on_progress: P,
    ) -> UpdateResult<Restart>
    where
        P: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        let staged = self.download(net, release, work_dir, on_progress).await?;
        spawn_blocking(move || staged.apply())
            .await
            .unwrap_or_else(|err| Err(UpdateError::BadRelease(err.to_string())))
    }

    fn replace_with(&self, package: &Path) -> UpdateResult<Restart> {
        match self {
            // Shows its progress, starts the launcher afterwards and creates no new shortcuts.
            Self::Installer => Ok(Restart::new(package, ["/P", "/R", "/NS", "/UPDATE"])),
            Self::Portable(folder) => {
                let program = folder.join(program_name());
                replace_files(folder, package)?;
                let _ = fs::remove_file(package);
                Ok(Restart::new(program, [Restart::FLAG]))
            }
            Self::AppImage(target) => {
                replace_program(target, package)
                    .map_err(|source| UpdateError::Replace { path: target.clone(), source })?;
                let _ = fs::remove_file(package);
                Ok(Restart::new(target, [Restart::FLAG]))
            }
            Self::MacApp(bundle) => {
                replace_bundle(bundle, package)?;
                let _ = fs::remove_file(package);
                let open = [OsStr::new("-n"), bundle.as_os_str(), "--args".as_ref()];
                Ok(Restart::new("open", open.into_iter().chain([OsStr::new(Restart::FLAG)])))
            }
            Self::Managed => Err(UpdateError::NoFile),
        }
    }
}

/// The AppImage this program is part of.
pub fn app_image() -> Option<PathBuf> {
    let [folder, image] = ["APPDIR", "APPIMAGE"].map(std::env::var_os);
    let program = std::env::current_exe().ok()?;
    is_inside(&program, Path::new(&folder?)).then_some(image?.into())
}

/// Whether the variables of an AppImage are about this program. It inherits those of another
/// AppImage that started it.
fn is_inside(program: &Path, folder: &Path) -> bool {
    let [program, folder] =
        [program, folder].map(|path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf()));
    folder.parent().is_some() && program.starts_with(folder)
}

fn program_name() -> String {
    format!("xcvoxel{}", std::env::consts::EXE_SUFFIX)
}

fn program_missing() -> UpdateError {
    UpdateError::BadRelease(format!("{} is missing", program_name()))
}

/// Replace the programs in a folder with those from a ZIP. Other files in it are left alone.
fn replace_files(folder: &Path, package: &Path) -> UpdateResult<()> {
    let fresh = TempDir::with_prefix_in(STAGING_PREFIX, folder)
        .map_err(|source| UpdateError::Replace { path: folder.to_path_buf(), source })?;
    let names =
        ZipReader::open(package)?.extract_tree("", fresh.path(), |name| name != PORTABLE_MARKER)?;
    if !names.contains(&program_name()) {
        return Err(program_missing());
    }
    process::stop_in_folder(folder);
    remove_old_programs(folder);
    let mut swaps = Swaps::default();
    for name in &names {
        let target = folder.join(name);
        swaps
            .swap(&fresh.path().join(name), &target)
            .map_err(|source| UpdateError::Replace { path: target, source })?;
    }
    swaps.keep();
    Ok(())
}

/// Files that were exchanged. Everything goes back to how it was unless [`Swaps::keep`] is called.
#[derive(Default)]
struct Swaps(Vec<(PathBuf, Option<PathBuf>)>);

impl Swaps {
    fn swap(&mut self, fresh: &Path, target: &Path) -> io::Result<()> {
        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }
        let old = if target.exists() { Some(move_aside(target)?) } else { None };
        self.0.push((target.to_path_buf(), old));
        fs::rename(fresh, target)
    }

    fn keep(mut self) {
        for (_, old) in std::mem::take(&mut self.0) {
            // Windows does not delete programs that are running. `clean_up` does it later.
            old.map(fs::remove_file);
        }
    }
}

impl Drop for Swaps {
    fn drop(&mut self) {
        for (target, old) in self.0.drain(..).rev() {
            let _ = fs::remove_file(&target);
            if let Some(old) = old {
                let _ = fs::rename(old, target);
            }
        }
    }
}

/// Running programs cannot be overwritten on Windows, but renamed.
fn move_aside(target: &Path) -> io::Result<PathBuf> {
    let mut result = Err(io::ErrorKind::AlreadyExists.into());
    for n in 0..10 {
        let mut name = target.as_os_str().to_os_string();
        name.push(format!(".old{n}"));
        let old = PathBuf::from(name);
        // An even older program can still be running under this name.
        if old.exists() && fs::remove_file(&old).is_err() {
            continue;
        }
        result = fs::rename(target, &old).map(|()| old);
        break;
    }
    result
}

/// Remove programs an earlier update had to leave behind because they were running.
pub fn clean_up() {
    if cfg!(windows)
        && let Ok(program) = std::env::current_exe()
        && let Some(folder) = program.parent()
    {
        remove_old_programs(folder);
    }
}

fn remove_old_programs(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let is_old = path.extension().and_then(OsStr::to_str).is_some_and(|extension| {
            let number = extension.strip_prefix("old").unwrap_or_default();
            number.len() == 1 && number.bytes().all(|c| c.is_ascii_digit())
        });
        if is_old && path.with_extension("").is_file() {
            let _ = fs::remove_file(path);
        }
    }
}

/// The new file is complete before it takes the place of the old one.
fn replace_program(target: &Path, package: &Path) -> io::Result<()> {
    let folder = target.parent().unwrap_or_else(|| Path::new("."));
    let mut fresh = tempfile::Builder::new().prefix(STAGING_PREFIX).tempfile_in(folder)?;
    io::copy(&mut fs::File::open(package)?, &mut fresh)?;
    fresh.as_file().sync_all()?;
    make_executable(fresh.path())?;
    process::stop_app_image(target);
    fresh.persist(target).map(drop).map_err(|err| err.error)
}

fn replace_bundle(bundle: &Path, package: &Path) -> UpdateResult<()> {
    let failed = |source| UpdateError::Replace { path: bundle.to_path_buf(), source };
    let folder = bundle.parent().unwrap_or_else(|| Path::new("/"));
    let fresh = TempDir::with_prefix_in(STAGING_PREFIX, folder).map_err(failed)?;
    let names = ZipReader::open(package)?.extract_tree("", fresh.path(), |_| true)?;
    let programs = names.iter().filter(|name| name.contains(".app/Contents/MacOS/"));
    for name in programs {
        make_executable(&fresh.path().join(name)).map_err(failed)?;
    }
    let root = names.first().and_then(|name| name.split('/').next()).unwrap_or_default();
    let (new, old) = (fresh.path().join(root), fresh.path().join("old"));
    if !new.join("Contents/MacOS").join(program_name()).is_file() {
        return Err(program_missing());
    }
    process::stop_in_folder(&bundle.join("Contents/MacOS"));
    fs::rename(bundle, &old).map_err(failed)?;
    fs::rename(&new, bundle).map_err(|source| {
        let _ = fs::rename(&old, bundle);
        failed(source)
    })
}

#[cfg(unix)]
fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use xcvoxel_core::ZipBuilder;

    use super::*;

    fn zip(path: &Path, files: &[(&str, &str)]) {
        let mut zip = ZipBuilder::create(path).expect("create");
        for (name, text) in files {
            zip.add_bytes(name, text.as_bytes()).expect("add");
        }
        zip.finish().expect("finish");
    }

    fn names(folder: &Path) -> Vec<String> {
        let files = xcvoxel_core::list_files(folder).expect("list");
        files.into_iter().map(|(name, _)| name).collect()
    }

    #[test]
    fn a_folder_gets_new_programs_and_keeps_everything_else() {
        let tmp = TempDir::new().expect("temp dir");
        let folder = tmp.path().join("XCVoxel");
        let program = program_name();
        fs::create_dir_all(folder.join("data")).expect("dirs");
        for (name, text) in [(program.as_str(), "old"), ("data/config.toml", "mine")] {
            fs::write(folder.join(name), text).expect("write");
        }
        let package = tmp.path().join("update.zip");
        zip(&package, &[(&program, "new"), ("docs/new.md", "text"), (PORTABLE_MARKER, "")]);

        let restart =
            Installation::Portable(folder.clone()).replace_with(&package).expect("update");
        assert_eq!(restart, Restart::new(folder.join(&program), [Restart::FLAG]));
        let read = |name: &str| fs::read_to_string(folder.join(name)).expect("read");
        assert_eq!((read(&program), read("data/config.toml")), ("new".into(), "mine".into()));
        // The user decided against portable mode, and nothing temporary stays.
        assert_eq!(names(&folder), ["data/config.toml", "docs/new.md", &program]);
        assert!(!package.exists());
    }

    #[test]
    fn a_failed_update_changes_nothing() {
        let tmp = TempDir::new().expect("temp dir");
        let program = program_name();
        fs::write(tmp.path().join(&program), "old").expect("write");
        let package = tmp.path().join("update.zip");
        zip(&package, &[("readme.txt", "no program inside")]);
        let folder = Installation::Portable(tmp.path().to_path_buf());
        assert!(matches!(folder.replace_with(&package), Err(UpdateError::BadRelease(_))));
        assert_eq!(names(tmp.path()), ["update.zip", &program]);

        let (fresh, target) = (tmp.path().join("fresh"), tmp.path().join(&program));
        fs::write(&fresh, "new").expect("write");
        let mut swaps = Swaps::default();
        swaps.swap(&fresh, &target).expect("swap");
        assert_eq!(fs::read_to_string(&target).expect("read"), "new");
        assert!(swaps.swap(&tmp.path().join("missing"), &tmp.path().join("other")).is_err());
        drop(swaps);
        assert_eq!(fs::read_to_string(&target).expect("read"), "old");
        assert_eq!(names(tmp.path()), ["update.zip", &program]);
    }

    #[test]
    fn leftovers_are_recognized_by_their_name() {
        let tmp = TempDir::new().expect("temp dir");
        for name in ["tool.exe", "tool.exe.old0", "tool.exe.old", "lost.exe.old1", "my.old2"] {
            fs::write(tmp.path().join(name), "").expect("write");
        }
        remove_old_programs(tmp.path());
        assert_eq!(names(tmp.path()), ["lost.exe.old1", "my.old2", "tool.exe", "tool.exe.old"]);

        let old = move_aside(&tmp.path().join("tool.exe")).expect("rename");
        assert_eq!(old, tmp.path().join("tool.exe.old0"));
    }

    #[test]
    fn app_images_and_app_folders_are_replaced_as_a_whole() {
        let tmp = TempDir::new().expect("temp dir");
        let (image, package) = (tmp.path().join("XCVoxel.AppImage"), tmp.path().join("download"));
        fs::write(&image, "old").expect("write");
        fs::write(&package, "new").expect("write");
        Installation::AppImage(image.clone()).replace_with(&package).expect("update");
        assert_eq!(fs::read_to_string(&image).expect("read"), "new");
        fs::remove_file(image).expect("remove");

        // Renamed by the user, which the update respects.
        let bundle = tmp.path().join("My Launcher.app");
        fs::create_dir_all(bundle.join("Contents/MacOS")).expect("dirs");
        fs::write(bundle.join("Contents/old.txt"), "").expect("write");
        let program = format!("XCVoxel.app/Contents/MacOS/{}", program_name());
        zip(&package, &[("XCVoxel.app/Contents/Info.plist", "new"), (&program, "new")]);
        Installation::MacApp(bundle.clone()).replace_with(&package).expect("update");
        assert_eq!(names(&bundle), ["Contents/Info.plist", &program["XCVoxel.app/".len()..]]);
        assert_eq!(names(tmp.path()).len(), 2);
    }

    #[test]
    fn variables_of_another_app_image_do_not_count() {
        let tmp = TempDir::new().expect("temp dir");
        let [own, other] = ["own", "other"].map(|name| tmp.path().join(name));
        for folder in [&own, &other] {
            fs::create_dir_all(folder.join("usr/bin")).expect("dirs");
        }
        let program = own.join("usr/bin").join(program_name());
        fs::write(&program, "").expect("write");
        assert!(is_inside(&program, &own));
        assert!(!is_inside(&program, &other));
        assert!(!is_inside(&program, Path::new("")));
        assert!(!is_inside(Path::new("/usr/bin/xcvoxel"), Path::new("/")));
    }

    #[test]
    fn the_kind_of_installation_follows_from_the_files() {
        let tmp = TempDir::new().expect("temp dir");
        let program = tmp.path().join(program_name());
        if cfg!(windows) {
            let folder = tmp.path().to_path_buf();
            assert_eq!(Installation::of(&program, None), Installation::Portable(folder));
            fs::write(tmp.path().join("uninstall.exe"), "").expect("write");
            assert_eq!(Installation::of(&program, None), Installation::Installer);
        } else {
            assert_eq!(Installation::of(&program, None), Installation::Managed);
            let image = PathBuf::from("/home/me/XCVoxel.AppImage");
            let found = Installation::of(&program, Some(image.clone()));
            assert_eq!(found, Installation::AppImage(image));
            let app = PathBuf::from("/Applications/XCVoxel.app");
            let inside = app.join("Contents/MacOS/xcvoxel");
            assert_eq!(Installation::of(&inside, None), Installation::MacApp(app));
        }
    }

    #[cfg(windows)]
    #[test]
    fn portable_update_terminates_running_cli_in_target_folder() {
        use std::process::{Child, Command, Stdio};

        struct KillOnDrop(Child);
        impl Drop for KillOnDrop {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let tmp = TempDir::new().expect("temp dir");
        let folder = tmp.path().join("XCVoxel");
        fs::create_dir_all(&folder).expect("dirs");

        let system_root = std::env::var_os("SystemRoot").expect("SystemRoot");
        let cmd_exe = PathBuf::from(system_root).join("System32").join("cmd.exe");
        let cli_path = folder.join("xcvoxel-cli.exe");
        fs::copy(&cmd_exe, &cli_path).expect("copy dummy cli executable");
        fs::write(folder.join(program_name()), "old").expect("write launcher");

        // A game runtime inside the portable data folder and a CLI in another folder must survive.
        let java_dir = folder.join("data").join("java");
        let other_dir = tmp.path().join("Other");
        fs::create_dir_all(&java_dir).expect("java dir");
        fs::create_dir_all(&other_dir).expect("other dir");
        let fake_java = java_dir.join("javaw.exe");
        let other_cli = other_dir.join("xcvoxel-cli.exe");
        fs::copy(&cmd_exe, &fake_java).expect("copy dummy java");
        fs::copy(&cmd_exe, &other_cli).expect("copy other cli");

        let spawn_idle = |exe: &Path| {
            KillOnDrop(
                Command::new(exe)
                    .args(["/C", "set /p _="])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("spawn dummy executable"),
            )
        };

        // Keep stdin open so each dummy executable stays alive and locks its binary.
        let mut target_cli = spawn_idle(&cli_path);
        let mut game_proc = spawn_idle(&fake_java);
        let mut other_proc = spawn_idle(&other_cli);

        assert!(fs::remove_file(&cli_path).is_err(), "running cli binary should be locked");

        let package = tmp.path().join("update.zip");
        let program = program_name();
        zip(&package, &[(&program, "new-launcher"), ("xcvoxel-cli.exe", "new-cli")]);

        Installation::Portable(folder.clone()).replace_with(&package).expect("update succeeds");

        assert!(
            target_cli.0.try_wait().expect("poll target cli").is_some(),
            "running cli process in target folder should have been terminated"
        );
        assert!(
            game_proc.0.try_wait().expect("poll game").is_none(),
            "processes in subfolders (such as Java/Minecraft) must stay running"
        );
        assert!(
            other_proc.0.try_wait().expect("poll other cli").is_none(),
            "processes in other folders must stay running"
        );
        assert_eq!(fs::read_to_string(&cli_path).expect("read new cli"), "new-cli");
        assert_eq!(names(&folder), ["data/java/javaw.exe", "xcvoxel-cli.exe", &program]);
    }
}
