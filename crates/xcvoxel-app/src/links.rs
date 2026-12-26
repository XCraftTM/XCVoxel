//! Install buttons on the pages of stores. Their links can open this launcher instead of the
//! store's own app, if the user wants that.

use std::io;

#[cfg(target_os = "linux")]
pub(crate) use system::program;
use xcvoxel_core::is_flatpak;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreLinks {
    Modrinth,
    CurseForge,
}

impl StoreLinks {
    pub const ALL: [Self; 2] = [Self::Modrinth, Self::CurseForge];

    fn scheme(self) -> &'static str {
        match self {
            Self::Modrinth => "modrinth",
            Self::CurseForge => "curseforge",
        }
    }

    /// Whether programs can register themselves for links on this system.
    pub fn can_be_changed() -> bool {
        cfg!(any(windows, target_os = "linux")) && !is_flatpak()
    }

    /// Whether these links open this launcher.
    pub fn open_here(self) -> bool {
        system::opens_here(self.scheme())
    }

    /// Take the links over, or give them back to the program that had them before.
    pub fn set_open_here(self, on: bool) -> io::Result<()> {
        system::set_opens_here(self.scheme(), on)
    }
}

#[cfg(windows)]
mod system {
    use windows_registry::CURRENT_USER;

    use super::io;

    const CLASSES: &str = r"Software\Classes";
    const COMMAND: &str = r"shell\open\command";
    /// Keeps the command of the program that had the links before. The uninstaller knows it too.
    const BACKUP: &str = "XCVoxel_backup";

    fn own_command() -> io::Result<String> {
        Ok(format!("\"{}\" \"%1\"", std::env::current_exe()?.display()))
    }

    pub fn opens_here(scheme: &str) -> bool {
        own_command().is_ok_and(|own| current(CLASSES, scheme) == Some(own))
    }

    pub fn set_opens_here(scheme: &str, on: bool) -> io::Result<()> {
        let own = own_command()?;
        if on { take(CLASSES, scheme, &own) } else { give_back(CLASSES, scheme, &own) }
    }

    fn current(classes: &str, scheme: &str) -> Option<String> {
        let key = CURRENT_USER.open(format!(r"{classes}\{scheme}\{COMMAND}")).ok()?;
        key.get_string("").ok()
    }

    pub(super) fn take(classes: &str, scheme: &str, own: &str) -> io::Result<()> {
        let before = current(classes, scheme);
        if before.as_deref() == Some(own) {
            return Ok(());
        }
        let key = CURRENT_USER.create(format!(r"{classes}\{scheme}"))?;
        let command = key.create(COMMAND)?;
        // Everything but the command stays as the other program left it.
        if let Some(before) = before {
            command.set_string(BACKUP, before)?;
        } else {
            key.set_string("", format!("URL:{scheme}"))?;
            key.set_string("URL Protocol", "")?;
        }
        Ok(command.set_string("", own)?)
    }

    pub(super) fn give_back(classes: &str, scheme: &str, own: &str) -> io::Result<()> {
        if current(classes, scheme).as_deref() != Some(own) {
            return Ok(());
        }
        let path = format!(r"{classes}\{scheme}");
        let command = CURRENT_USER.create(format!(r"{path}\{COMMAND}"))?;
        match command.get_string(BACKUP) {
            Ok(before) => {
                command.set_string("", before)?;
                command.remove_value(BACKUP)?;
            }
            Err(_) => CURRENT_USER.remove_tree(path)?,
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn links_go_back_to_the_program_that_had_them() {
            // Far away from the real settings of the user.
            let root = format!(r"Software\XCVoxel-Test-{}", uuid::Uuid::new_v4());
            for before in [None, Some(r#""C:\Other\app.exe" "%1""#)] {
                if let Some(command) = before {
                    let key = CURRENT_USER.create(format!(r"{root}\modrinth\{COMMAND}"));
                    key.and_then(|key| key.set_string("", command)).expect("prepare");
                }
                take(&root, "modrinth", "own").expect("take");
                take(&root, "modrinth", "own").expect("twice changes nothing");
                assert_eq!(current(&root, "modrinth").as_deref(), Some("own"));
                give_back(&root, "modrinth", "not me").expect("somebody else's");
                assert_eq!(current(&root, "modrinth").as_deref(), Some("own"));
                give_back(&root, "modrinth", "own").expect("give back");
                assert_eq!(current(&root, "modrinth").as_deref(), before);
            }
            CURRENT_USER.remove_tree(&root).expect("clean up");
        }
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::{env, fs};

    use directories::BaseDirs;

    use super::{io, is_flatpak};
    use crate::shortcuts::quoted;

    const ENTRY: &str = "xcvoxel-links.desktop";

    pub fn opens_here(scheme: &str) -> bool {
        let handler = format!("x-scheme-handler/{scheme}");
        let answer = Command::new("xdg-mime").args(["query", "default", &handler]).output();
        answer.is_ok_and(|answer| String::from_utf8_lossy(&answer.stdout).trim() == ENTRY)
    }

    pub fn set_opens_here(scheme: &str, on: bool) -> io::Result<()> {
        let dirs = BaseDirs::new().ok_or(io::ErrorKind::NotFound)?;
        let handler = format!("x-scheme-handler/{scheme}");
        if !on {
            return forget(&dirs.config_dir().join("mimeapps.list"), &handler);
        }
        let folder = dirs.data_local_dir().join("applications");
        fs::create_dir_all(&folder)?;
        fs::write(folder.join(ENTRY), entry(&program()?))?;
        let done = Command::new("xdg-mime").args(["default", ENTRY, &handler]).status()?;
        if done.success() { Ok(()) } else { Err(io::Error::other("xdg-mime failed")) }
    }

    /// The command that starts this launcher.
    pub fn program() -> io::Result<String> {
        if is_flatpak() {
            return Ok("flatpak run dev.xcrafttm.xcvoxel".into());
        }
        let app_image = env::var_os("APPIMAGE").map(|app_image| Ok(app_image.into()));
        let program: PathBuf = app_image.unwrap_or_else(env::current_exe)?;
        Ok(quoted(&program.display().to_string()))
    }

    fn entry(program: &str) -> String {
        format!(
            "[Desktop Entry]\nType=Application\nName=XCVoxel\nExec={program} %u\nIcon=xcvoxel\n\
             NoDisplay=true\nMimeType=x-scheme-handler/modrinth;x-scheme-handler/curseforge;\n"
        )
    }

    /// `xdg-mime` cannot take a choice back.
    fn forget(list: &Path, handler: &str) -> io::Result<()> {
        let Ok(text) = fs::read_to_string(list) else {
            return Ok(());
        };
        let own = format!("{handler}={ENTRY}");
        let kept: String = text
            .split_inclusive('\n')
            .filter(|line| line.trim().trim_end_matches(';') != own)
            .collect();
        if kept == text { Ok(()) } else { fs::write(list, kept) }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_the_own_choice_is_forgotten() {
            let tmp = tempfile::tempdir().expect("temp dir");
            let list = tmp.path().join("mimeapps.list");
            let other = "[Default Applications]\ntext/html=firefox.desktop\n";
            let own = format!("x-scheme-handler/modrinth={ENTRY};\n");
            fs::write(&list, format!("{other}{own}")).expect("write");
            forget(&list, "x-scheme-handler/curseforge").expect("nothing to do");
            assert!(fs::read_to_string(&list).expect("read").contains(ENTRY));
            forget(&list, "x-scheme-handler/modrinth").expect("forget");
            assert_eq!(fs::read_to_string(&list).expect("read"), other);
            assert!(entry(&quoted("/opt/My $App")).contains("Exec=\"/opt/My \\\\$App\" %u\n"));
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    use super::io;

    pub fn opens_here(_: &str) -> bool {
        false
    }

    pub fn set_opens_here(_: &str, _: bool) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
