//! Packages of a release and their signed description.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use ed25519_dalek::{Signer, SigningKey};
use xcvoxel_core::ZipBuilder;
use xcvoxel_net::{HashAlgorithm, hash_file, verify_signature};
use xcvoxel_update::{FORMAT_VERSION, PackageKind, Release, ReleaseFile};

use crate::TaskResult;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const PRIVATE_KEY: &str = "XCVOXEL_UPDATE_PRIVATE_KEY";
const PUBLIC_KEY: &str = "XCVOXEL_UPDATE_KEY";

const PORTABLE_NOTE: &str = "XCVoxel keeps its data in the folder \"data\" next to this file.\n\
    Delete this file to use the data folder of your user account instead.\n";

pub fn create_key(file: &Path) -> TaskResult {
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).map_err(|err| err.to_string())?;
    let key = SigningKey::from_bytes(&secret);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(file).map_err(|err| format!("{}: {err}", file.display()))?;
    file.write_all(BASE64_STANDARD.encode(secret).as_bytes())?;
    println!("Public key for {PUBLIC_KEY}: {}", public_key(&key));
    println!("Keep the file with the private key secret. It belongs into {PRIVATE_KEY}.");
    Ok(())
}

fn public_key(key: &SigningKey) -> String {
    BASE64_STANDARD.encode(key.verifying_key().as_bytes())
}

fn read_key(text: &str) -> TaskResult<SigningKey> {
    let secret: Option<[u8; 32]> =
        BASE64_STANDARD.decode(text.trim()).ok().and_then(|bytes| bytes.try_into().ok());
    Ok(SigningKey::from_bytes(&secret.ok_or("the private key is not valid")?))
}

pub fn portable(programs: &Path, with: &[PathBuf], target: &Path) -> TaskResult {
    let mut zip = ZipBuilder::create(target)?;
    for name in ["xcvoxel.exe", "xcvoxel-cli.exe"] {
        zip.add_file(name, &programs.join(name))?;
    }
    for file in with {
        zip.add_file(&file_name(file), file)?;
    }
    zip.add_bytes("portable.txt", PORTABLE_NOTE.as_bytes())?;
    Ok(zip.finish()?)
}

pub fn mac_update(app: &Path, target: &Path) -> TaskResult {
    let mut zip = ZipBuilder::create(target)?;
    zip.add_dir(&format!("{}/", file_name(app)), app)?;
    Ok(zip.finish()?)
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

pub fn describe(tag: &str, folder: &Path) -> TaskResult {
    if tag != format!("v{VERSION}") {
        return Err(format!("the tag is {tag}, but this is version {VERSION}").into());
    }
    let key =
        read_key(&std::env::var(PRIVATE_KEY).map_err(|_| format!("{PRIVATE_KEY} is not set"))?)?;
    let expected = std::env::var(PUBLIC_KEY).unwrap_or_default();
    if expected.trim() != public_key(&key) {
        return Err(format!("{PRIVATE_KEY} does not belong to {PUBLIC_KEY}").into());
    }
    write_description(tag, folder, &key, current_notes()?)
}

pub fn print_notes() -> TaskResult {
    println!("{}", current_notes()?);
    Ok(())
}

fn current_notes() -> TaskResult<String> {
    let changelog = fs::read_to_string("CHANGELOG.md")?;
    Ok(notes(&changelog, VERSION).ok_or("the changelog has no text for this version")?)
}

fn write_description(tag: &str, folder: &Path, key: &SigningKey, notes: String) -> TaskResult {
    let mut files = Vec::new();
    for (name, path) in xcvoxel_core::list_files(folder)? {
        let Some((kind, targets)) = recognize(&name) else {
            continue;
        };
        println!("{name}: {kind:?} for {}", targets.join(", "));
        files.push(ReleaseFile {
            kind,
            targets,
            url: format!("{REPOSITORY}/releases/download/{tag}/{name}"),
            size: fs::metadata(&path)?.len(),
            sha256: hash_file(&path, HashAlgorithm::Sha256)?,
            name,
        });
    }
    if files.is_empty() {
        return Err("the folder has no packages for the updater".into());
    }
    let release = Release {
        format_version: FORMAT_VERSION,
        version: tag.trim_start_matches('v').parse()?,
        notes,
        page: format!("{REPOSITORY}/releases/tag/{tag}"),
        files,
    };
    let raw = serde_json::to_vec_pretty(&release)?;
    let signature = BASE64_STANDARD.encode(key.sign(&raw).to_bytes());
    verify_signature(&public_key(key), &signature, &raw)?;
    fs::write(folder.join("update.json"), raw)?;
    Ok(fs::write(folder.join("update.json.sig"), signature)?)
}

/// What a package is for, by its name. Others, like `.deb`, are not installed by the launcher.
fn recognize(name: &str) -> Option<(PackageKind, Vec<String>)> {
    let kinds = [
        ("-setup.exe", PackageKind::Installer, "windows"),
        ("_portable.zip", PackageKind::Portable, "windows"),
        (".AppImage", PackageKind::AppImage, "linux"),
        (".app.zip", PackageKind::MacApp, "macos"),
    ];
    let (_, kind, system) = kinds.into_iter().find(|(suffix, ..)| name.ends_with(suffix))?;
    let has = |parts: &[&str]| parts.iter().any(|part| name.contains(part));
    let is_universal = has(&["universal"]);
    let mut targets = Vec::new();
    if is_universal || has(&["x64", "x86_64", "amd64"]) {
        targets.push(format!("{system}-x86_64"));
    }
    if is_universal || has(&["arm64", "aarch64"]) {
        targets.push(format!("{system}-aarch64"));
    }
    (!targets.is_empty()).then_some((kind, targets))
}

/// Text below the heading of a version in the changelog.
fn notes(changelog: &str, version: &str) -> Option<String> {
    let heading = format!("## [{version}]");
    let (_, rest) = changelog.split_once(&heading)?;
    let (_, body) = rest.split_once('\n')?;
    let end = body.find("\n## [").unwrap_or(body.len());
    Some(body[..end].trim().to_string()).filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn packages_are_recognized_by_their_name() {
        let found = |name: &str| {
            recognize(name).map(|(kind, targets)| format!("{kind:?} {}", targets.join("+")))
        };
        for (name, expected) in [
            ("XCVoxel_1.0.0_x64-setup.exe", Some("Installer windows-x86_64")),
            ("XCVoxel_1.0.0_windows-x64_portable.zip", Some("Portable windows-x86_64")),
            ("xcvoxel_1.0.0_x86_64.AppImage", Some("AppImage linux-x86_64")),
            ("XCVoxel_1.0.0_universal.app.zip", Some("MacApp macos-x86_64+macos-aarch64")),
            ("xcvoxel_1.0.0_amd64.deb", None),
            ("LICENSES.txt", None),
        ] {
            assert_eq!(found(name).as_deref(), expected, "{name}");
        }
    }

    #[test]
    fn notes_are_the_part_about_one_version() {
        let changelog = "# Changelog\n\n## [Unreleased]\n\n## [1.1.0] - 2027-01-01\n\n- New\n\n## [1.0.0]\n\n- First\n";
        assert_eq!(notes(changelog, "1.1.0").as_deref(), Some("- New"));
        assert_eq!(notes(changelog, "1.0.0").as_deref(), Some("- First"));
        assert_eq!(notes(changelog, "Unreleased"), None);
        assert_eq!(notes(changelog, "2.0.0"), None);
    }

    #[test]
    fn a_description_can_be_read_by_the_launcher() {
        let tmp = TempDir::new().expect("temp dir");
        let file = tmp.path().join("private.key");
        create_key(&file).expect("key");
        assert!(create_key(&file).is_err(), "an existing key is never replaced");
        let key = read_key(&fs::read_to_string(&file).expect("read")).expect("valid");

        let folder = tmp.path().join("dist");
        fs::create_dir(&folder).expect("dir");
        fs::write(folder.join("XCVoxel_1.0.0_x64-setup.exe"), "program").expect("write");
        fs::write(folder.join("notes.txt"), "ignored").expect("write");
        write_description("v1.0.0", &folder, &key, "- New".into()).expect("describe");

        let raw = fs::read(folder.join("update.json")).expect("read");
        let signature = fs::read_to_string(folder.join("update.json.sig")).expect("read");
        verify_signature(&public_key(&key), &signature, &raw).expect("signed");
        let release = Release::parse(&raw).expect("valid");
        assert_eq!((release.version.to_string(), release.files.len()), ("1.0.0".into(), 1));
        assert_eq!(release.files[0].size, 7);
        assert!(
            release.files[0].url.ends_with("/releases/download/v1.0.0/XCVoxel_1.0.0_x64-setup.exe")
        );
    }
}
