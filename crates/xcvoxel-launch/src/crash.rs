//! Finds the likely cause of a crash in the game's output and crash report.

use std::fs;
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};

use regex::Regex;

use crate::trace::{Exception, Trace, last_exception, waiting_threads};

/// Cause of a crash. Front ends translate it into a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrashKind {
    VulkanDriver,
    /// The graphics driver offers no usable OpenGL.
    GraphicsDriver,
    /// The game or a mod needs a newer Java version.
    JavaTooOld {
        needed: u32,
    },
    OutOfMemory,
    /// The configured memory cannot be reserved at all.
    InvalidMemory,
    /// The Java options are not understood by this Java version.
    InvalidJavaOption {
        option: String,
    },
    MissingNatives,
    /// Mods that other mods need are not installed.
    MissingMods {
        ids: Vec<String>,
    },
    DuplicateMod {
        id: String,
    },
    IncompatibleMods {
        /// What the loader says would help.
        advice: Vec<String>,
    },
    /// A mod's changes to the game's code could not be applied.
    MixinFailed {
        mod_id: String,
    },
    /// A mod caused the crash according to the loader.
    ModCrashed {
        name: String,
    },
    /// Code is not there or different from what somebody expected, because two versions do not
    /// fit together.
    WrongVersion {
        /// Class that was expected to be different.
        class: String,
        /// Names of the mod that uses it and the one it belongs to, if they are known.
        used_by: Option<String>,
        part_of: Option<String>,
    },
    /// Something in a world cannot be calculated any more.
    BrokenEntity {
        name: String,
        place: String,
    },
    BrokenBlock {
        name: String,
        place: String,
    },
    /// The game did not end after its window was closed.
    HungAtExit {
        /// Names of what was still running.
        threads: Vec<String>,
    },
    /// The world stood still for too long.
    Hung,
    DiskFull,
    /// Another program uses a file, or nobody may change it.
    NoAccess {
        path: String,
    },
    /// Java itself has a bug.
    JavaBroken {
        /// It happened while Java cleaned up memory with G1.
        in_g1: bool,
    },
    /// A program or driver that runs inside of the game crashed.
    NativeCode {
        /// File name of the library.
        module: String,
    },
    /// The game was gone from one moment to the next.
    Vanished,
}

/// What can be offered as a one-click fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrashAction {
    UseOpenGl,
    IncreaseMemory,
    UseAutomaticJava,
    /// Clean up memory in another way.
    UseZgc,
    ShowMods,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashHint {
    pub kind: CrashKind,
    /// The log line that led to the result.
    pub evidence: String,
}

impl CrashHint {
    pub fn action(&self) -> Option<CrashAction> {
        match &self.kind {
            CrashKind::VulkanDriver => Some(CrashAction::UseOpenGl),
            CrashKind::OutOfMemory => Some(CrashAction::IncreaseMemory),
            CrashKind::JavaTooOld { .. } => Some(CrashAction::UseAutomaticJava),
            CrashKind::JavaBroken { in_g1: true } => Some(CrashAction::UseZgc),
            CrashKind::MissingMods { .. }
            | CrashKind::DuplicateMod { .. }
            | CrashKind::IncompatibleMods { .. }
            | CrashKind::MixinFailed { .. }
            | CrashKind::ModCrashed { .. }
            | CrashKind::WrongVersion { .. } => Some(CrashAction::ShowMods),
            _ => None,
        }
    }

    /// Whether a mod could be behind it that is not known for sure.
    pub fn may_be_a_mod(&self) -> bool {
        matches!(
            self.kind,
            CrashKind::MixinFailed { .. }
                | CrashKind::ModCrashed { .. }
                | CrashKind::WrongVersion { .. }
                | CrashKind::BrokenEntity { .. }
                | CrashKind::BrokenBlock { .. }
                | CrashKind::Hung
                | CrashKind::HungAtExit { .. }
                | CrashKind::Vanished
        )
    }
}

/// Libraries of graphics drivers: NVIDIA, AMD, Intel and Mesa.
const DRIVERS: [&str; 14] = [
    "nvoglv",
    "nvwgf2",
    "nvgpucomp",
    "nvcuda",
    "nvldumd",
    "atio",
    "atid",
    "atig",
    "amdxx",
    "amdvlk",
    "amdxc",
    "ig",
    "libnvidia",
    "libgallium",
];

/// Name of a library in a line such as `# C  [nvoglv64.dll+0xe5cf89]`.
fn module_of(frame: &str) -> Option<String> {
    let name = frame.split_once('[')?.1.split(['+', ']']).next()?;
    let file = name.rsplit(['/', '\\']).next()?.trim();
    (!file.is_empty()).then(|| file.to_string())
}

/// Explains a crash outside of Java's own world, as Java reports it.
fn native_crash(all: &[&str]) -> Option<CrashHint> {
    let start = all.iter().position(|line| line.starts_with("# Problematic frame:"))?;
    let mut evidence = all.get(start + 1)?.trim_start_matches(['#', ' ']).to_string();
    let module = module_of(&evidence).unwrap_or_default();
    let lower = module.to_lowercase();
    let kind = if lower.starts_with("jvm.") || lower.starts_with("libjvm") {
        let error = all[..start].iter().rev().take(12).find(|line| line.contains("Internal Error"));
        if let Some(error) = error {
            evidence = error.trim_start_matches(['#', ' ']).to_string();
        }
        CrashKind::JavaBroken { in_g1: evidence.contains("(g1") }
    } else if DRIVERS.iter().any(|name| lower.starts_with(name)) {
        CrashKind::GraphicsDriver
    } else {
        CrashKind::NativeCode { module }
    };
    Some(CrashHint { kind, evidence })
}

/// The class an error about missing or different code is about.
fn wrong_class(error: &Exception) -> Option<String> {
    let text = error.message.lines().next()?;
    let quoted = |text: &str| text.trim_matches(['\'', '"', '[', ']']).replace('/', ".");
    let class = match error.name() {
        // `'boolean net.example.Option.show()'`
        "NoSuchMethodError" | "AbstractMethodError" => {
            let call = text.split_once('(')?.0.split_whitespace().last()?;
            quoted(call).rsplit_once('.')?.0.to_string()
        }
        // `Class net.example.Events does not have member field '...'`
        "NoSuchFieldError" => {
            quoted(text.strip_prefix("Class ").unwrap_or(text).split(' ').next()?)
        }
        "ClassNotFoundException" => quoted(text.split(' ').next()?),
        "NoClassDefFoundError" if !text.starts_with("Could not initialize") => {
            quoted(text.split(' ').next()?)
        }
        // `class net.example.Block overrides final method net.minecraft.Block.isWall(...)`
        "IncompatibleClassChangeError" | "VerifyError" | "IllegalAccessError" => {
            let mut names = text.split([' ', '(']).filter(|word| word.matches('.').count() > 1);
            let last = names.next_back()?;
            let is_method = last.rsplit('.').next()?.starts_with(char::is_lowercase);
            quoted(if is_method { last.rsplit_once('.')?.0 } else { last })
        }
        _ => return None,
    };
    class.contains('.').then_some(class)
}

/// What exceptions say about mods. The last cause knows best what went wrong.
fn from_trace(trace: &Trace, hints: &mut Vec<CrashHint>) {
    let first = hints.len();
    let chains = [&trace.chain].into_iter().chain(&trace.others);
    for error in chains.flat_map(|chain| chain.iter().rev()) {
        let evidence = format!("{}: {}", error.name(), error.message.lines().next().unwrap_or(""));
        let mut hint = |kind| hints.push(CrashHint { kind, evidence: evidence.clone() });
        if error.class.contains("spongepowered") || error.message.starts_with("Mixin") {
            let named = MIXIN_FROM_MOD.captures(&error.message);
            if let Some(found) = named.or_else(|| MIXIN_CONFIG.captures(&error.message)) {
                let id = found.iter().skip(1).flatten().next().map_or("", |id| id.as_str());
                hint(CrashKind::MixinFailed { mod_id: id.to_string() });
            }
        } else if let Some(class) = wrong_class(error) {
            hint(CrashKind::WrongVersion { class, used_by: None, part_of: None });
        }
        if let Some(found) = PROVIDED_BY.captures(&error.message) {
            hint(CrashKind::ModCrashed { name: found[1].to_string() });
        }
    }
    // Mods that could not start often only suffer from what is wrong with another one.
    hints[first..].sort_by_key(|hint| matches!(hint.kind, CrashKind::ModCrashed { .. }));
}

/// What a crash report says about the block or entity that was calculated.
fn from_details(report: &str, hints: &mut Vec<CrashHint>) {
    let value = |names: &[&str]| {
        let fields = report.lines().filter_map(|line| line.trim().split_once(": "));
        let mut found = fields.filter(|(name, _)| names.contains(name)).map(|(_, value)| value);
        found.next().unwrap_or_default().trim().to_string()
    };
    let Some(what) = report.lines().find_map(|line| line.strip_prefix("Description: ")) else {
        return;
    };
    let evidence = what.to_string();
    let kind = match what {
        "Ticking entity" => CrashKind::BrokenEntity {
            name: value(&["Entity Type", "Entity Name"]),
            place: value(&["Entity's Exact location", "Entity\u{2019}s Exact location"]),
        },
        "Ticking block entity" => CrashKind::BrokenBlock {
            name: value(&["Name", "Block type"]),
            place: value(&["Block location"]),
        },
        "Watching Server" => CrashKind::Hung,
        _ if what.starts_with("Client shutdown") => {
            CrashKind::HungAtExit { threads: waiting_threads(report) }
        }
        _ => return,
    };
    hints.push(CrashHint { kind, evidence });
}

/// The first mod a report suspects, apart from those that are part of every crash.
fn suspected(all: &[&str]) -> Option<(String, String)> {
    const ALWAYS: [&str; 7] =
        ["minecraft", "java", "fabricloader", "forge", "neoforge", "fml", "notenoughcrashes"];
    all.iter().find_map(|line| {
        let list = SUSPECTED.captures(line)?;
        let mut ids = MOD_ID.captures_iter(list.get(1)?.as_str()).map(|id| id[1].to_string());
        // Fabric API is many small mods.
        let id = ids.find(|id| !ALWAYS.contains(&id.as_str()) && !id.starts_with("fabric-"))?;
        Some((id, line.to_string()))
    })
}

/// Advice of Fabric's loader, one line for each thing to do.
fn advice(all: &[&str]) -> Vec<String> {
    let start =
        all.iter().position(|line| line.contains("A potential solution has been determined"));
    let list = all[start.map_or(all.len(), |ix| ix + 1)..].iter();
    let list = list.take_while(|line| line.starts_with(['\t', ' ']));
    list.map(|line| line.trim_start_matches(['\t', ' ', '-']).trim().to_string()).take(12).collect()
}

macro_rules! pattern {
    ($name:ident, $regex:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($regex).expect("valid regex"));
    };
}

pattern!(CLASS_VERSION, r"class file version (\d+)\.0");
pattern!(FABRIC_NEEDS_JAVA, r"requires .*version (\d+) or later of .*(?:Java|java|OpenJDK)");
// Fabric and Quilt: `Mod 'A' (a) 1.0 requires any version of fabric-api, which is missing!`
pattern!(FABRIC_MISSING, r"requires .*? of (?:mod )?(.+?), which is missing!");
// Forge and NeoForge: `Mod §ea§r requires §6lib§r 1.0 or above`
pattern!(
    FORGE_MISSING,
    r"Mod ID: '([^']+)', Requested by: '[^']+', Expected range: '[^']*', Actual version: '\[MISSING\]'"
);
// Forge: `Found a duplicate mod jei at [...]`, since 1.13 `Duplicate mods found` and then
// `Mod ID: 'jei' from mod files: a.jar, b.jar`
pattern!(
    DUPLICATE,
    r"(?:Found a duplicate mod |Duplicate mods?(?: found)?: \W*)([a-z][a-z0-9_\-]+)|Mod ID: '([^']+)' from mod files"
);
pattern!(MIXIN_FROM_MOD, r"from mod ([a-z][a-z0-9_\-]*[a-z0-9_])");
pattern!(
    MIXIN_CONFIG,
    r"Mixin apply (?:for mod ([a-z0-9_\-]+) )?failed ([\w\-.]+?)\.mixins?\.json"
);
// Forge, NeoForge and some mods: `Suspected Mods: Create (create), Minecraft (minecraft)`
pattern!(SUSPECTED, r"^\s*Suspected Mods?: (.+)$");
pattern!(MOD_ID, r"\(([a-z][a-z0-9_\-]*)\)(?:,|$)");
pattern!(LOADING_ISSUE, r"-- Mod loading issue for: ([a-z][a-z0-9_\-]*)");
// Fabric: `Could not execute entrypoint stage 'client' due to errors, provided by 'balm' at ...`
pattern!(PROVIDED_BY, r"provided by '([a-z][a-z0-9_\-]*)'");
pattern!(
    NO_ACCESS,
    r"(?:AccessDeniedException|FileSystemException): (.+?)(?:: (?:The process cannot|Der Prozess kann).*)?$"
);
pattern!(BAD_OPTION, r"(?:Unrecognized (?:VM )?option:?|Unrecognized VM option) '?([^'\s]+)'?");

/// The most likely cause of a crash. `lines` is the end of the log, `report` the crash report, if
/// the game or Java wrote one.
pub fn analyze_crash(
    exit_code: Option<i32>,
    lines: &[String],
    report: Option<&str>,
) -> Option<CrashHint> {
    // 143 and 130 are the normal answers to being asked to stop.
    if matches!(exit_code, Some(0 | 130 | 143)) && report.is_none() {
        return None;
    }
    find_causes(exit_code, lines, report).into_iter().next()
}

/// All known causes a crash may have, the most likely first.
pub fn find_causes(
    exit_code: Option<i32>,
    lines: &[String],
    report: Option<&str>,
) -> Vec<CrashHint> {
    let mut hints: Vec<CrashHint> = Vec::new();
    let all: Vec<&str> =
        lines.iter().map(String::as_str).chain(report.unwrap_or_default().lines()).collect();
    let line_with = |needles: &[&str]| {
        all.iter().copied().find(|line| needles.iter().any(|needle| line.contains(needle)))
    };
    let capture = |regex: &Regex| {
        all.iter().find_map(|line| {
            let captures = regex.captures(line)?;
            let value = captures.iter().skip(1).flatten().next()?.as_str().to_string();
            Some((value, (*line).to_string()))
        })
    };
    let mut add = |kind, evidence: &str| {
        hints.push(CrashHint { kind, evidence: evidence.trim().to_string() });
    };

    // Java did not even start.
    if let Some((option, line)) = capture(&BAD_OPTION) {
        add(CrashKind::InvalidJavaOption { option }, &line);
    }
    if let Some(line) = line_with(&[
        "Could not reserve enough space",
        "Invalid maximum heap size",
        "Initial heap size set to a larger value",
        "insufficient memory for the Java Runtime Environment",
    ]) {
        add(CrashKind::InvalidMemory, line);
    }
    if line_with(&["UnsupportedClassVersionError"]).is_some()
        && let Some((version, line)) = capture(&CLASS_VERSION)
    {
        // Class file version 52 belongs to Java 8, and every Java version adds one.
        let needed = version.parse::<u32>().unwrap_or(52).saturating_sub(44);
        add(CrashKind::JavaTooOld { needed }, &line);
    }
    if let Some((version, line)) = capture(&FABRIC_NEEDS_JAVA) {
        add(CrashKind::JavaTooOld { needed: version.parse().unwrap_or(8) }, &line);
    }
    hints.extend(native_crash(&all));
    let mut add = |kind, evidence: &str| {
        hints.push(CrashHint { kind, evidence: evidence.trim().to_string() });
    };
    if let Some(line) =
        line_with(&["VK_ERROR_DEVICE_LOST", "Failed to create Vulkan", "VulkanException"])
    {
        add(CrashKind::VulkanDriver, line);
    }
    if let Some(line) = line_with(&[
        "Pixel format not accelerated",
        "GLFW error 65542",
        "GLFW error 65543",
        "The driver does not appear to support OpenGL",
    ]) {
        add(CrashKind::GraphicsDriver, line);
    }
    if let Some(line) = line_with(&["java.lang.OutOfMemoryError"]) {
        add(CrashKind::OutOfMemory, line);
    }
    if let Some(line) = line_with(&[
        "No space left on device",
        "There is not enough space on the disk",
        "nicht genug Speicherplatz auf dem Datenträger",
    ]) {
        add(CrashKind::DiskFull, line);
    }

    let mut missing: Vec<String> = Vec::new();
    let mut evidence = "";
    for line in &all {
        let found = FABRIC_MISSING.captures(line).or_else(|| FORGE_MISSING.captures(line));
        if let Some(id) = found.and_then(|captures| captures.get(1)) {
            let id = id.as_str().trim_matches(['\'', '"']).to_string();
            if !missing.contains(&id) {
                missing.push(id);
            }
            evidence = line;
        }
    }
    if !missing.is_empty() {
        add(CrashKind::MissingMods { ids: missing }, evidence);
    }
    if let Some((id, line)) = capture(&DUPLICATE) {
        add(CrashKind::DuplicateMod { id }, &line);
    }
    if let Some(line) = line_with(&[
        "Some of your mods are incompatible",
        "Incompatible mods found",
        "ModResolutionException",
    ]) {
        add(CrashKind::IncompatibleMods { advice: advice(&all) }, line);
    }
    from_trace(&last_exception(lines, report), &mut hints);
    from_details(report.unwrap_or_default(), &mut hints);
    let has_mixin = hints.iter().any(|hint| matches!(hint.kind, CrashKind::MixinFailed { .. }));
    if !has_mixin
        && line_with(&["MixinApplyError", "MixinTransformerError", "Mixin apply"]).is_some()
        && let Some((mod_id, evidence)) =
            capture(&MIXIN_FROM_MOD).or_else(|| capture(&MIXIN_CONFIG))
    {
        hints.push(CrashHint { kind: CrashKind::MixinFailed { mod_id }, evidence });
    }
    let mut add = |kind, evidence: &str| {
        hints.push(CrashHint { kind, evidence: evidence.trim().to_string() });
    };
    if let Some((name, line)) = capture(&LOADING_ISSUE).or_else(|| suspected(&all)) {
        add(CrashKind::ModCrashed { name }, &line);
    }
    if let Some((path, line)) = capture(&NO_ACCESS) {
        add(CrashKind::NoAccess { path }, &line);
    }
    if let Some(line) = line_with(&["UnsatisfiedLinkError"]) {
        add(CrashKind::MissingNatives, line);
    }
    // Windows: access violation, broken stack, unknown instruction, no answer. Elsewhere: signals.
    let gone = [-1073741819, -1073740791, -1073741795, -805306369, 134, 137, 139];
    if hints.is_empty() && exit_code.is_some_and(|code| gone.contains(&code)) {
        let code = exit_code.unwrap_or_default();
        hints.push(CrashHint { kind: CrashKind::Vanished, evidence: format!("0x{code:X}") });
    }
    let mut seen: Vec<CrashKind> = Vec::new();
    hints.retain(|hint| {
        let is_new = !seen.contains(&hint.kind);
        seen.push(hint.kind.clone());
        is_new
    });
    hints
}

/// The newest report about a crash since `started_at` (Unix seconds), written by the game or by
/// Java.
pub fn read_crash_report(game_dir: &Path, started_at: i64) -> Option<String> {
    let started = UNIX_EPOCH + Duration::from_secs(started_at.max(0) as u64);
    let files = |folder: &Path| fs::read_dir(folder).into_iter().flatten().flatten();
    let is_report = |name: &str| name.starts_with("hs_err_pid") && name.ends_with(".log");
    let newest = files(&game_dir.join("crash-reports"))
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "txt"))
        .chain(files(game_dir).filter(|entry| is_report(&entry.file_name().to_string_lossy())))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .filter(|(modified, _)| *modified >= started)
        .max()?;
    let raw = fs::read(newest.1).ok()?;
    Some(String::from_utf8_lossy(&raw).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(log: &str) -> Option<CrashKind> {
        let lines: Vec<String> = log.lines().map(str::to_string).collect();
        analyze_crash(Some(1), &lines, None).map(|hint| hint.kind)
    }

    #[test]
    fn recognizes_common_causes() {
        let cases = [
            ("org.lwjgl.vulkan.VulkanException: VK_ERROR_DEVICE_LOST", CrashKind::VulkanDriver),
            (
                "java.lang.UnsupportedClassVersionError: x/Y has been compiled by a more recent version of the Java Runtime (class file version 69.0), this version recognizes up to 65.0",
                CrashKind::JavaTooOld { needed: 25 },
            ),
            ("java.lang.OutOfMemoryError: Java heap space", CrashKind::OutOfMemory),
            (
                "Unrecognized VM option 'ZGenerational'",
                CrashKind::InvalidJavaOption { option: "ZGenerational".into() },
            ),
            (
                "Error occurred during initialization of VM\nCould not reserve enough space for object heap",
                CrashKind::InvalidMemory,
            ),
            (
                " - Mod 'Mod Menu' (modmenu) 11.0 requires any version of fabric-api, which is missing!\n - Mod 'X' (x) 1.0 requires version 2.0 or later of cloth-config, which is missing!",
                CrashKind::MissingMods { ids: vec!["fabric-api".into(), "cloth-config".into()] },
            ),
            (
                "\tMod ID: 'geckolib', Requested by: 'dragons', Expected range: '[4,)', Actual version: '[MISSING]'",
                CrashKind::MissingMods { ids: vec!["geckolib".into()] },
            ),
            (
                "net.minecraftforge.fml.loading.EarlyLoadingException: Duplicate mods found\n\tMod ID: 'jei' from mod files: jei-1.jar, jei-2.jar",
                CrashKind::DuplicateMod { id: "jei".into() },
            ),
            (
                "Found a duplicate mod mantle at [/a.jar, /b.jar]\nDuplicateModsFoundException: null",
                CrashKind::DuplicateMod { id: "mantle".into() },
            ),
            (
                "Caused by: org.spongepowered.asm.mixin.transformer.throwables.MixinTransformerError\nmixin foo.mixins.json:BarMixin from mod foo failed injection check",
                CrashKind::MixinFailed { mod_id: "foo".into() },
            ),
            (
                "GLFW error 65542: WGL: The driver does not appear to support OpenGL",
                CrashKind::GraphicsDriver,
            ),
        ];
        for (log, expected) in cases {
            assert_eq!(kind(log), Some(expected), "{log}");
        }
        assert_eq!(kind("Stopping!"), None);
    }

    #[test]
    fn clean_exits_are_not_crashes_and_reports_are_used() {
        let lines = vec!["java.lang.OutOfMemoryError".to_string()];
        assert_eq!(analyze_crash(Some(0), &lines, None), None);
        let report = "Suspected Mods: Create (create), Flywheel (flywheel)";
        let hint = analyze_crash(Some(-1), &[], Some(report)).expect("hint");
        assert_eq!(hint.kind, CrashKind::ModCrashed { name: "create".into() });
        assert_eq!(hint.action(), Some(CrashAction::ShowMods));
    }

    #[test]
    fn only_reports_of_this_run_count() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let folder = tmp.path().join("crash-reports");
        fs::create_dir_all(&folder).expect("dir");
        fs::write(folder.join("crash.txt"), "boom").expect("write");
        assert_eq!(read_crash_report(tmp.path(), 0).as_deref(), Some("boom"));
        assert_eq!(read_crash_report(tmp.path(), i64::from(u32::MAX)), None);
    }
}
