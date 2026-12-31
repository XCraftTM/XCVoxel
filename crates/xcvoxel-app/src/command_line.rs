//! The command line program next to the launcher: what starts it, and whether terminals know it.

use std::{env, io};

use xcvoxel_core::is_flatpak;
use xcvoxel_update::app_image;

/// Program and arguments that start the command line from anywhere.
pub fn command_line() -> io::Result<Vec<String>> {
    if is_flatpak() {
        let words = ["flatpak", "run", "--command=xcvoxel-cli", "dev.xcrafttm.xcvoxel"];
        return Ok(words.map(String::from).to_vec());
    }
    // The files in an AppImage have another path each time, so the image itself starts it.
    if let Some(image) = app_image() {
        return Ok(vec![image.to_string_lossy().into_owned(), "cli".into()]);
    }
    let program =
        env::current_exe()?.with_file_name(format!("xcvoxel-cli{}", env::consts::EXE_SUFFIX));
    Ok(vec![program.to_string_lossy().into_owned()])
}

/// Whether new terminals find the command line by its name. `None` where the launcher does not
/// change that.
pub fn in_terminals() -> Option<bool> {
    #[cfg(windows)]
    return Some(system::folder().is_ok_and(|folder| system::knows(system::ENVIRONMENT, &folder)));
    #[cfg(not(windows))]
    None
}

pub fn set_in_terminals(on: bool) -> io::Result<()> {
    #[cfg(windows)]
    if system::set(system::ENVIRONMENT, &system::folder()?, on)? {
        system::announce()?;
    }
    #[cfg(not(windows))]
    let _ = on;
    Ok(())
}

#[cfg(windows)]
mod system {
    use std::os::windows::process::CommandExt as _;
    use std::process::Command;

    use windows_registry::{CURRENT_USER, Type};

    use super::{env, io};

    /// Variables of the user.
    pub const ENVIRONMENT: &str = "Environment";
    /// Folders in which terminals look for programs.
    const PATH: &str = "Path";

    pub fn folder() -> io::Result<String> {
        let program = env::current_exe()?;
        let folder = program.parent().ok_or(io::ErrorKind::NotFound)?;
        Ok(folder.to_string_lossy().into_owned())
    }

    fn is(entry: &str, folder: &str) -> bool {
        entry.trim_end_matches('\\').eq_ignore_ascii_case(folder.trim_end_matches('\\'))
    }

    pub fn knows(variables: &str, folder: &str) -> bool {
        let path = CURRENT_USER.open(variables).and_then(|key| key.get_string(PATH));
        path.is_ok_and(|path| path.split(';').any(|entry| is(entry, folder)))
    }

    /// Add the folder to the ones terminals know, or take it out. Returns whether that changed
    /// anything.
    pub fn set(variables: &str, folder: &str, on: bool) -> io::Result<bool> {
        if knows(variables, folder) == on {
            return Ok(false);
        }
        let key = CURRENT_USER.create(variables)?;
        // Losing the other folders would break other programs, so only a missing list is empty.
        let (path, kind) = match key.get_string(PATH).map_err(io::Error::from) {
            Ok(path) => (path, key.get_type(PATH)?),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                (String::new(), Type::ExpandString)
            }
            Err(err) => return Err(err),
        };
        let mut folders: Vec<&str> = path.split(';').filter(|entry| !is(entry, folder)).collect();
        if on {
            while folders.last().is_some_and(|last| last.is_empty()) {
                folders.pop();
            }
            folders.push(folder);
        }
        let path = folders.join(";");
        // Folders may be written with other variables, which only this type resolves.
        if kind == Type::ExpandString {
            key.set_expand_string(PATH, path)?;
        } else {
            key.set_string(PATH, path)?;
        }
        Ok(true)
    }

    /// Tell running programs that variables changed. Otherwise terminals would only notice after
    /// the next sign-in. This takes seconds if one of them does not answer, so nobody waits for it.
    pub fn announce() -> io::Result<()> {
        // .NET does it after each change, even when there was nothing to remove.
        let script = "[Environment]::SetEnvironmentVariable('XCVOXEL_CHANGED', $null, 'User')";
        Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .map(drop)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn other_folders_stay_as_they_are() {
            // Far away from the real variables of the user.
            let root = format!(r"Software\XCVoxel-Test-{}", uuid::Uuid::new_v4());
            let key = CURRENT_USER.create(&root).expect("prepare");
            let folder = r"C:\Program Files\XCVoxel";

            assert!(set(&root, folder, true).expect("without a list"));
            assert!(knows(&root, folder));
            assert_eq!(key.get_string(PATH).expect("read"), folder);

            let before = r"%USERPROFILE%\bin;;C:\Tools\;";
            key.set_expand_string(PATH, before).expect("prepare");
            assert!(!knows(&root, folder));
            assert!(set(&root, folder, true).expect("add"));
            assert!(!set(&root, folder, true).expect("twice changes nothing"));
            let expected = format!(r"%USERPROFILE%\bin;;C:\Tools\;{folder}");
            assert_eq!(key.get_string(PATH).expect("read"), expected);
            assert_eq!(key.get_type(PATH).expect("type"), Type::ExpandString);
            assert!(knows(&root, r"c:\program files\xcvoxel\"));

            assert!(set(&root, folder, false).expect("remove"));
            assert_eq!(key.get_string(PATH).expect("read"), r"%USERPROFILE%\bin;;C:\Tools\");

            key.set_string(PATH, r"C:\Tools").expect("prepare");
            assert!(set(&root, folder, true).expect("add"));
            assert_eq!(key.get_type(PATH).expect("type"), Type::String);
            CURRENT_USER.remove_tree(&root).expect("clean up");
        }
    }
}
