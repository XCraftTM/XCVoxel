use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use xcvoxel_core::LauncherPaths;

/// Metadata for a discovered or launcher-managed JVM executable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JavaInstallation {
    pub path: PathBuf,
    pub version_string: String,
    pub major: u32,
    pub vendor: String,
    pub arch: String,
    pub managed: bool,
}

impl JavaInstallation {
    pub fn is_64_bit(&self) -> bool {
        let lower = self.arch.to_ascii_lowercase();
        lower.contains("64") || lower.contains("aarch64") || lower.contains("amd64")
    }

    /// Whether it is made for a processor: `x86_64`, `aarch64` or `x86`, as Rust calls them.
    pub fn is_for(&self, arch: &str) -> bool {
        let own = match self.arch.to_ascii_lowercase().as_str() {
            "amd64" | "x64" | "x86_64" => "x86_64",
            "aarch64" | "arm64" => "aarch64",
            _ => "x86",
        };
        own == arch
    }
}

/// How long a program may take to say which version of Java it is.
const PROBE_TIME: Duration = Duration::from_secs(10);

/// File in the folder of a runtime that is not complete yet.
pub(crate) const UNFINISHED_MARK: &str = ".unfinished";

/// Platform executable filename (`java.exe` on Windows, `java` elsewhere).
pub fn java_binary_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "java.exe"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "java"
    }
}

/// Scan launcher-managed runtimes, `JAVA_HOME`, `PATH`, and OS standard JVM directories.
pub fn detect_installations(paths: &LauncherPaths) -> Vec<JavaInstallation> {
    let mut candidates: Vec<(PathBuf, bool)> = Vec::new();

    // 1. Launcher-managed runtimes first (`<data_dir>/runtimes/`).
    collect_java_bins_under(&paths.runtimes_dir(), 4, true, &mut candidates);

    // 2. JAVA_HOME
    if let Ok(java_home) = std::env::var("JAVA_HOME") {
        let home = PathBuf::from(java_home);
        candidates.push((home.join("bin").join(java_binary_name()), false));
    }

    // 3. PATH entries
    if let Ok(path_env) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_env) {
            let bin = dir.join(java_binary_name());
            if bin.is_file() {
                candidates.push((bin, false));
            }
        }
    }

    // 4. Platform-specific well-known JVM directories
    for root in platform_jvm_roots() {
        collect_java_bins_under(&root, 4, false, &mut candidates);
    }

    let mut seen_canonical = HashSet::new();
    let mut found = Vec::new();

    for (candidate, managed) in candidates {
        if !candidate.is_file() {
            continue;
        }
        let canonical = normalize_display_path(fs::canonicalize(&candidate).unwrap_or(candidate));
        if !seen_canonical.insert(canonical.clone()) {
            continue;
        }
        if let Some(info) = probe_java_executable(&canonical, managed) {
            found.push(info);
        }
    }

    found.sort_by(|a, b| {
        b.major
            .cmp(&a.major)
            .then_with(|| b.managed.cmp(&a.managed))
            .then_with(|| b.is_64_bit().cmp(&a.is_64_bit()))
            .then_with(|| version_key(&b.version_string).cmp(&version_key(&a.version_string)))
    });
    found
}

/// Select an exact major-version JVM match (preferred for Minecraft compatibility).
pub fn select_exact_runtime<'a>(
    installations: &'a [JavaInstallation],
    required_major: u32,
    arch: &str,
) -> Option<&'a JavaInstallation> {
    installations
        .iter()
        .filter(|j| j.major == required_major && j.is_for(arch))
        .max_by_key(|j| (j.managed, version_key(&j.version_string)))
}

/// The numbers of a version, because `21.0.10` is newer than `21.0.9`.
fn version_key(version: &str) -> Vec<u32> {
    let numbers = version.split(|c: char| !c.is_ascii_digit());
    numbers.filter_map(|number| number.parse().ok()).collect()
}

/// Inspect a `java` binary, preferring the fast `<home>/release` file before falling back
/// to executing `java -version`.
pub fn probe_java_executable(java_bin: &Path, managed: bool) -> Option<JavaInstallation> {
    if let Some(home) = java_bin.parent().and_then(Path::parent) {
        let release_file = home.join("release");
        if let Ok(contents) = fs::read_to_string(&release_file)
            && let Some(parsed) = parse_release_file(&contents, java_bin, managed)
        {
            return Some(parsed);
        }
    }

    let output = output_within(Command::new(java_bin).arg("-version"), PROBE_TIME).ok()?;
    parse_java_version_output(&output, java_bin, managed)
}

/// What a program writes, if it ends in time. It writes into a file: other programs it started
/// could keep a pipe open.
fn output_within(command: &mut Command, limit: Duration) -> io::Result<String> {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(command, 0x0800_0000); // CREATE_NO_WINDOW
    let mut output = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output.try_clone()?)
        .spawn()?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > limit {
            child.kill()?;
            child.wait()?;
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    output.rewind()?;
    let mut raw = Vec::new();
    output.read_to_end(&mut raw)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

/// Parse `<java_home>/release` key-value metadata without spawning a JVM process.
pub fn parse_release_file(
    contents: &str,
    java_bin: &Path,
    managed: bool,
) -> Option<JavaInstallation> {
    let mut version_string = None;
    let mut vendor = None;
    let mut arch = None;

    for line in contents.lines() {
        let trimmed = line.trim();
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let clean_val = val.trim().trim_matches('"').to_string();
        match key.trim() {
            "JAVA_VERSION" => version_string = Some(clean_val),
            "IMPLEMENTOR" => vendor = Some(clean_val),
            "OS_ARCH" => arch = Some(clean_val),
            _ => {}
        }
    }

    let version_string = version_string?;
    let major = parse_java_major(&version_string)?;
    Some(JavaInstallation {
        path: java_bin.to_path_buf(),
        version_string,
        major,
        vendor: vendor.unwrap_or_else(|| "OpenJDK".to_string()),
        arch: arch.unwrap_or_else(|| std::env::consts::ARCH.to_string()),
        managed,
    })
}

/// Parse `java -version` output (handles Oracle/OpenJDK/Adoptium/Zulu formats for Java 8..25+).
pub fn parse_java_version_output(
    output: &str,
    java_bin: &Path,
    managed: bool,
) -> Option<JavaInstallation> {
    let mut version_string = None;
    for line in output.lines() {
        if let Some(start) = line.find('"')
            && let Some(end) = line[start + 1..].find('"')
        {
            let candidate = &line[start + 1..start + 1 + end];
            if parse_java_major(candidate).is_some() {
                version_string = Some(candidate.to_string());
                break;
            }
        }
    }

    let version_string = version_string?;
    let major = parse_java_major(&version_string)?;
    let lower = output.to_ascii_lowercase();
    let arch = if lower.contains("aarch64") || lower.contains("arm64") {
        "aarch64"
    } else if lower.contains("64-bit") || lower.contains("x86_64") || lower.contains("amd64") {
        "amd64"
    } else {
        "x86"
    };
    let vendor = if lower.contains("temurin") || lower.contains("adoptium") {
        "Eclipse Adoptium"
    } else if lower.contains("microsoft") {
        "Microsoft"
    } else if lower.contains("zulu") {
        "Azul Zulu"
    } else if lower.contains("corretto") {
        "Amazon Corretto"
    } else {
        "OpenJDK"
    };

    Some(JavaInstallation {
        path: java_bin.to_path_buf(),
        version_string,
        major,
        vendor: vendor.to_string(),
        arch: arch.to_string(),
        managed,
    })
}

/// Extract major Java version from strings like `"1.8.0_412"`, `"17.0.12"`, `"21.0.4"`, `"25.0.1"`.
pub fn parse_java_major(version: &str) -> Option<u32> {
    let clean = version.trim().split(['-', '+', '_']).next()?;
    let mut parts = clean.split('.');
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 { parts.next()?.parse().ok() } else { Some(first) }
}

fn normalize_display_path(path: PathBuf) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let s = path.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path
}

fn collect_java_bins_under(
    dir: &Path,
    max_depth: usize,
    managed: bool,
    out: &mut Vec<(PathBuf, bool)>,
) {
    if !dir.is_dir() || dir.join(UNFINISHED_MARK).exists() {
        return;
    }
    let bin = dir.join("bin").join(java_binary_name());
    if bin.is_file() {
        out.push((bin, managed));
        return;
    }
    if max_depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_java_bins_under(&path, max_depth - 1, managed, out);
        }
    }
}

fn platform_jvm_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();

    #[cfg(target_os = "windows")]
    {
        for base in [
            r"C:\Program Files\Java",
            r"C:\Program Files\Eclipse Adoptium",
            r"C:\Program Files\Microsoft",
            r"C:\Program Files\Zulu",
            r"C:\Program Files\BellSoft",
            r"C:\Program Files\Amazon Corretto",
            r"C:\Program Files\Semeru",
            r"C:\Program Files (x86)\Java",
        ] {
            roots.push(PathBuf::from(base));
        }
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let local = PathBuf::from(&local_app_data);
            roots.push(local.join("Programs").join("Eclipse Adoptium"));
            roots.push(
                local
                    .join("Packages")
                    .join("Microsoft.4297127D64EC6_8wekyb3d8bbwe")
                    .join("LocalCache")
                    .join("Local")
                    .join("runtime"),
            );
        }
        if let Ok(user_profile) = std::env::var("USERPROFILE") {
            let home = PathBuf::from(user_profile);
            roots.push(home.join("scoop").join("apps"));
            roots.push(home.join(".jdks"));
        }
    }

    #[cfg(target_os = "macos")]
    {
        roots.push(PathBuf::from("/Library/Java/JavaVirtualMachines"));
        if let Ok(home) = std::env::var("HOME") {
            roots.push(PathBuf::from(&home).join("Library/Java/JavaVirtualMachines"));
            roots.push(PathBuf::from(home).join(".sdkman/candidates/java"));
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        roots.push(PathBuf::from("/usr/lib/jvm"));
        roots.push(PathBuf::from("/usr/local/lib/jvm"));
        if let Ok(home) = std::env::var("HOME") {
            roots.push(PathBuf::from(&home).join(".sdkman/candidates/java"));
            roots.push(PathBuf::from(home).join(".jdks"));
        }
    }

    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_java_major_versions() {
        assert_eq!(parse_java_major("1.8.0_412"), Some(8));
        assert_eq!(parse_java_major("17.0.12"), Some(17));
        assert_eq!(parse_java_major("21.0.5+11-LTS"), Some(21));
        assert_eq!(parse_java_major("25.0.1"), Some(25));
    }

    #[test]
    fn parses_release_file_and_stderr_output() {
        let release = r#"
IMPLEMENTOR="Oracle Corporation"
JAVA_VERSION="25.0.1"
OS_ARCH="amd64"
"#;
        let info = parse_release_file(release, Path::new("/jdk-25/bin/java"), false).unwrap();
        assert_eq!(info.major, 25);
        assert_eq!(info.vendor, "Oracle Corporation");
        assert!(info.is_64_bit());

        let stderr = r#"openjdk version "1.8.0_412"
OpenJDK Runtime Environment (Temurin)(build 1.8.0_412-b08)
OpenJDK 64-Bit Server VM (build 25.412-b08, mixed mode)"#;
        let legacy = parse_java_version_output(stderr, Path::new("/jdk8/bin/java"), false).unwrap();
        assert_eq!(legacy.major, 8);
        assert_eq!(legacy.vendor, "Eclipse Adoptium");
        assert!(legacy.is_64_bit());
    }

    #[test]
    fn versions_are_compared_by_their_numbers() {
        assert!(version_key("21.0.10") > version_key("21.0.9"));
        assert!(version_key("1.8.0_412") > version_key("1.8.0_51"));
        assert!(version_key("21.0.5+11-LTS") > version_key("21.0.5"));
    }

    #[test]
    fn programs_that_never_answer_are_ended() {
        let run = |program: &str, args: &[&str], limit| {
            output_within(Command::new(program).args(args), Duration::from_millis(limit))
        };
        let (shell, option) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
        let answer = run(shell, &[option, "echo out&& echo err 1>&2"], 10_000).expect("answer");
        assert_eq!(answer.split_whitespace().collect::<Vec<_>>(), ["out", "err"]);
        let start = Instant::now();
        let (program, args): (_, &[&str]) =
            if cfg!(windows) { ("ping", &["-n", "30", "127.0.0.1"]) } else { ("sleep", &["30"]) };
        assert!(run(program, args, 200).is_err());
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn incomplete_runtimes_are_not_used() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("temurin-21");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin").join(java_binary_name()), "").unwrap();
        fs::write(root.join(UNFINISHED_MARK), "").unwrap();
        let count = || {
            let mut found = Vec::new();
            collect_java_bins_under(tmp.path(), 4, true, &mut found);
            found.len()
        };
        assert_eq!(count(), 0);
        fs::remove_file(root.join(UNFINISHED_MARK)).unwrap();
        assert_eq!(count(), 1);
    }

    #[test]
    fn selects_exact_major_first() {
        let list = vec![
            JavaInstallation {
                path: PathBuf::from("/java25/bin/java"),
                version_string: "25.0.1".into(),
                major: 25,
                vendor: "OpenJDK".into(),
                arch: "amd64".into(),
                managed: false,
            },
            JavaInstallation {
                path: PathBuf::from("/java21/bin/java"),
                version_string: "21.0.5".into(),
                major: 21,
                vendor: "Microsoft".into(),
                arch: "amd64".into(),
                managed: true,
            },
        ];

        assert_eq!(select_exact_runtime(&list, 25, "x86_64").unwrap().major, 25);
        assert_eq!(select_exact_runtime(&list, 21, "x86_64").unwrap().major, 21);
        assert!(select_exact_runtime(&list, 17, "x86_64").is_none());
        assert!(select_exact_runtime(&list, 21, "aarch64").is_none());
    }
}
