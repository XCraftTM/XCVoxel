//! Shortcuts that start a game without a way through the library.

use std::fs;
use std::path::{Path, PathBuf};

use directories::UserDirs;
use image::RgbaImage;
use xcvoxel_core::{clean_file_name, write_file_atomic};
use xcvoxel_launch::QuickPlay;
use xcvoxel_net::{HashAlgorithm, hash_bytes};

use crate::error::{AppError, AppResult, blocking};
use crate::launcher::Launcher;

/// Whether the launcher can create shortcuts on this system.
pub const HAS_SHORTCUTS: bool = cfg!(any(windows, target_os = "linux"));

/// Where a shortcut goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutPlace {
    Desktop,
    /// Start menu of Windows, or the menu with all programs.
    Programs,
    Folder(PathBuf),
}

impl ShortcutPlace {
    fn folder(&self) -> Option<PathBuf> {
        match self {
            Self::Desktop => UserDirs::new()?.desktop_dir().map(Path::to_path_buf),
            Self::Programs => system::programs(),
            Self::Folder(folder) => Some(folder.clone()),
        }
    }
}

impl Launcher {
    /// Create a shortcut that starts an instance, or leads right into a world or onto a server of
    /// it. `picture` becomes its icon. Returns the file.
    pub async fn create_shortcut(
        &self,
        id: &str,
        goal: Option<QuickPlay>,
        name: &str,
        picture: RgbaImage,
        place: ShortcutPlace,
    ) -> AppResult<PathBuf> {
        let inst = self.instance(id)?;
        let icons = icons(&self.instance_dir(&inst));
        let mut args = vec!["--launch".to_string(), inst.id];
        match goal {
            Some(QuickPlay::World(world)) => args.extend(["--world".to_string(), world]),
            Some(QuickPlay::Server(address)) => args.extend(["--server".to_string(), address]),
            None => {}
        }
        let name = name.to_string();
        blocking(move || {
            let missing = || other("this system does not have such a folder");
            let folder = place.folder().ok_or_else(missing)?;
            // All shortcuts to the same place have icons whose names start the same.
            let icons = icons + &short_hash(args.join("\n").as_bytes());
            let file = free_name(&folder, &name, &icons);
            let icon = system::icon(&picture).map_err(other)?;
            // Windows remembers icons by their names, so another picture needs another one.
            let icon_file = format!("{icons}-{}.{}", short_hash(&icon), system::ICON);
            let icon_file = PathBuf::from(icon_file);
            write_file_atomic(&icon_file, &icon)?;
            system::save(&file, &name, &args, &icon_file)?;
            Ok(file)
        })
        .await
    }

    /// Shortcuts to an instance in the places the launcher puts them, no matter what they are
    /// called by now.
    pub(crate) fn shortcuts_to(&self, instance_dir: &Path) -> Vec<PathBuf> {
        let icons = icons(instance_dir);
        [ShortcutPlace::Desktop, ShortcutPlace::Programs]
            .iter()
            .filter(|_| HAS_SHORTCUTS)
            .filter_map(|place| fs::read_dir(place.folder()?).ok())
            .flat_map(|entries| entries.flatten().map(|entry| entry.path()))
            .filter(|file| has_icon(file, &icons))
            .collect()
    }
}

fn other(err: impl ToString) -> AppError {
    AppError::Other(err.to_string())
}

/// How the paths of the icons of all shortcuts to an instance start. This tells them from
/// shortcuts to its folders, which users make themselves.
fn icons(instance_dir: &Path) -> String {
    instance_dir.join("shortcut-").display().to_string()
}

fn short_hash(bytes: &[u8]) -> String {
    let mut hash = hash_bytes(bytes, HashAlgorithm::Sha1);
    hash.truncate(8);
    hash
}

fn file_name(name: &str) -> String {
    let name = clean_file_name(name);
    let name = if name.is_empty() { "Minecraft" } else { &name };
    format!("{name}.{}", system::EXTENSION)
}

/// Whether a file is a shortcut whose icon has a path that starts like this.
fn has_icon(file: &Path, start: &str) -> bool {
    const MAX_BYTES: u64 = 64 * 1024;
    let is_shortcut =
        file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(system::EXTENSION));
    if !is_shortcut || !fs::metadata(file).is_ok_and(|info| info.len() < MAX_BYTES) {
        return false;
    }
    let wide: Vec<u8> = start.encode_utf16().flat_map(u16::to_le_bytes).collect();
    fs::read(file).is_ok_and(|raw| {
        [start.as_bytes(), &wide].iter().any(|path| raw.windows(path.len()).any(|at| at == *path))
    })
}

/// File for a shortcut in a folder. It only replaces shortcuts to the same place.
fn free_name(folder: &Path, name: &str, icons: &str) -> PathBuf {
    let mut file = folder.join(file_name(name));
    let mut number = 2;
    while file.exists() && !has_icon(&file, icons) {
        file = folder.join(file_name(&format!("{name} ({number})")));
        number += 1;
    }
    file
}

#[cfg(windows)]
mod system {
    use directories::BaseDirs;
    use image::codecs::ico::{IcoEncoder, IcoFrame};
    use image::imageops::FilterType;
    use image::{ExtendedColorType, ImageResult};
    use winsafe::prelude::*;
    use winsafe::{
        CoCreateInstance, CoInitializeEx, HrResult, IPersistFile, IShellLink, IUnknown, co,
    };

    use super::*;
    use crate::render::scaled;

    pub const EXTENSION: &str = "lnk";
    pub const ICON: &str = "ico";

    pub fn programs() -> Option<PathBuf> {
        let folder = r"Microsoft\Windows\Start Menu\Programs\XCVoxel";
        Some(BaseDirs::new()?.data_dir().join(folder))
    }

    pub fn icon(picture: &RgbaImage) -> ImageResult<Vec<u8>> {
        let frame = |size| {
            let picture = scaled(picture.clone(), (size, size), FilterType::Lanczos3);
            IcoFrame::as_png(&picture, size, size, ExtendedColorType::Rgba8)
        };
        let frames: Vec<_> =
            [16, 24, 32, 48, 64, 128, 256].map(frame).into_iter().collect::<Result<_, _>>()?;
        let mut icon = Vec::new();
        IcoEncoder::new(&mut icon).encode_images(&frames)?;
        Ok(icon)
    }

    pub fn save(file: &Path, _: &str, args: &[String], icon: &Path) -> AppResult<()> {
        let program = std::env::current_exe().map_err(other)?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder).map_err(AppError::io(folder))?;
        }
        write(file, &program, &command_line(args), icon).map_err(other)
    }

    /// Neither ids nor names of folders have quotation marks.
    fn command_line(args: &[String]) -> String {
        let quoted = args.iter().map(|arg| format!("\"{}\"", arg.replace('"', "")));
        quoted.collect::<Vec<_>>().join(" ")
    }

    fn write(file: &Path, program: &Path, args: &str, icon: &Path) -> HrResult<()> {
        let _com = CoInitializeEx(co::COINIT::APARTMENTTHREADED)?;
        let link: IShellLink =
            CoCreateInstance(&co::CLSID::ShellLink, None::<&IUnknown>, co::CLSCTX::INPROC_SERVER)?;
        link.SetPath(&program.to_string_lossy())?;
        link.SetArguments(args)?;
        if let Some(folder) = program.parent() {
            link.SetWorkingDirectory(&folder.to_string_lossy())?;
        }
        link.SetIconLocation(&icon.to_string_lossy(), 0)?;
        link.QueryInterface::<IPersistFile>()?.Save(Some(&file.to_string_lossy()), true)
    }
}

#[cfg(not(windows))]
mod system {
    use std::io::Cursor;

    use directories::BaseDirs;
    use image::{ImageFormat, ImageResult};

    use super::*;

    pub const EXTENSION: &str = "desktop";
    pub const ICON: &str = "png";

    pub fn programs() -> Option<PathBuf> {
        Some(BaseDirs::new()?.data_local_dir().join("applications"))
    }

    pub fn icon(picture: &RgbaImage) -> ImageResult<Vec<u8>> {
        let mut icon = Cursor::new(Vec::new());
        picture.write_to(&mut icon, ImageFormat::Png)?;
        Ok(icon.into_inner())
    }

    #[cfg(target_os = "linux")]
    pub fn save(file: &Path, name: &str, args: &[String], icon: &Path) -> AppResult<()> {
        use std::os::unix::fs::PermissionsExt as _;

        let program = crate::links::program().map_err(other)?;
        write_file_atomic(file, desktop_entry(name, &program, args, icon).as_bytes())?;
        // Desktops ask for this before they start something.
        let permissions = fs::Permissions::from_mode(0o755);
        fs::set_permissions(file, permissions).map_err(AppError::io(file))
    }

    #[cfg(not(target_os = "linux"))]
    pub fn save(_: &Path, _: &str, _: &[String], _: &Path) -> AppResult<()> {
        Err(other("shortcuts are not possible on this system"))
    }
}

/// Description of a program in the format of Linux desktops.
#[cfg(any(test, target_os = "linux"))]
fn desktop_entry(name: &str, program: &Path, args: &[String], icon: &Path) -> String {
    let command: Vec<String> = std::iter::once(program.display().to_string())
        .chain(args.iter().cloned())
        .map(|arg| quoted(&arg))
        .collect();
    let plain = |text: String| text.replace('\\', r"\\").replace(char::is_control, " ");
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec={}\nIcon={}\nCategories=Game;\n",
        plain(name.to_string()),
        command.join(" "),
        plain(icon.display().to_string()),
    )
}

/// An argument for `Exec` of a desktop entry. Its quotes have an escape character, and so has the
/// file itself, hence two of them.
#[cfg(any(test, target_os = "linux"))]
pub(crate) fn quoted(arg: &str) -> String {
    let mut quoted = String::from('"');
    for c in arg.chars() {
        match c {
            '\\' => quoted.push_str(r"\\\\"),
            '"' | '`' | '$' => quoted.extend([r"\\", c.encode_utf8(&mut [0; 4])]),
            '%' => quoted.push_str("%%"),
            c if c.is_control() => quoted.push(' '),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_shortcut_to_the_same_place_is_replaced() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let instance = icons(&tmp.path().join("a-1"));
        let (world, other) = (format!("{instance}1111"), format!("{instance}2222"));
        let free = |name: &str| {
            let file = free_name(tmp.path(), name, &world);
            file.file_name().expect("name").to_string_lossy().into_owned()
        };
        let shortcut = |name: &str, text: &str| {
            let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let file = tmp.path().join(file_name(name));
            fs::write(&file, wide).expect("write");
            file
        };
        assert_eq!(free("Fabric 26.3: World?"), file_name("Fabric 26.3- World-"));
        assert_eq!(free("..."), file_name("Minecraft"));
        let to_other = shortcut("World", &format!("{other}-5.ico"));
        assert_eq!(free("World"), file_name("World (2)"));
        shortcut("World (2)", &format!("{world}-5.ico"));
        assert_eq!(free("World"), file_name("World (2)"));

        // Those the launcher made go together with the instance, those of the user stay.
        let own = shortcut("Pictures", &tmp.path().join("a-1/screenshots").display().to_string());
        assert!(has_icon(&to_other, &instance) && !has_icon(&own, &instance));
    }

    #[test]
    fn desktop_entries_escape_what_has_a_meaning() {
        let args = ["--world", "50% \"new\"\\$"].map(String::from);
        let entry = desktop_entry("A\\B\nC", Path::new("/opt/x v"), &args, Path::new("/i.png"));
        assert_eq!(
            entry,
            "[Desktop Entry]\nType=Application\nName=A\\\\B C\n\
             Exec=\"/opt/x v\" \"--world\" \"50%% \\\\\"new\\\\\"\\\\\\\\\\\\$\"\n\
             Icon=/i.png\nCategories=Game;\n"
        );
    }

    /// Windows itself has to understand the file.
    #[cfg(windows)]
    #[test]
    fn windows_reads_what_was_written() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let file = tmp.path().join("Überleben 日本.lnk");
        let picture = RgbaImage::from_pixel(256, 256, image::Rgba([30, 200, 220, 255]));
        let icon = tmp.path().join("shortcut-1.ico");
        fs::write(&icon, system::icon(&picture).expect("icon")).expect("write");
        assert_eq!(image::open(&icon).expect("readable").width(), 256);

        let args = ["--launch", "id", "--world", "My World"].map(String::from);
        system::save(&file, "", &args, &icon).expect("save");
        let icons = icons(tmp.path());
        assert!(has_icon(&file, &icons) && !has_icon(&icon, &icons));
    }
}
