//! packwiz packs: a `pack.toml` with an index, in a folder, a ZIP or on a web server.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use futures_util::{StreamExt, TryStreamExt};
use serde::Deserialize;
use url::Url;
use xcvoxel_core::ZipReader;
use xcvoxel_net::{FileHashes, HashAlgorithm, NetClient};
use xcvoxel_store::{FileSource, ManualReason, PackFile, PackPlan, VersionFile};

use super::{find_shallow, invalid, loader_from_id};
use crate::model::{Overrides, PackError, PackResult, PreparedPack};

const MAX_TEXT: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct Pack {
    name: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    description: Option<String>,
    index: IndexRef,
    versions: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct IndexRef {
    file: String,
    #[serde(default)]
    hash_format: String,
    #[serde(default)]
    hash: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Index {
    #[serde(default)]
    hash_format: String,
    #[serde(default)]
    files: Vec<IndexFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct IndexFile {
    file: String,
    #[serde(default)]
    hash: String,
    #[serde(default)]
    hash_format: Option<String>,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    metafile: bool,
}

#[derive(Deserialize)]
struct Meta {
    name: String,
    filename: String,
    #[serde(default)]
    side: String,
    download: Download,
    #[serde(default)]
    option: Option<Choice>,
    #[serde(default)]
    update: BTreeMap<String, toml::Table>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Download {
    #[serde(default)]
    url: Option<String>,
    hash_format: String,
    hash: String,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    default: bool,
}

fn hashes(format: &str, hash: &str) -> (FileHashes, Option<u32>) {
    let mut hashes = FileHashes::default();
    let value = Some(hash.to_lowercase()).filter(|hash| !hash.is_empty());
    match format {
        "sha1" => hashes.sha1 = value,
        "sha256" => hashes.sha256 = value,
        "sha512" => hashes.sha512 = value,
        "md5" => hashes.md5 = value,
        "murmur2" => return (hashes, hash.parse().ok()),
        _ => {}
    }
    (hashes, None)
}

fn parse_pack(raw: &str) -> PackResult<(PreparedPack, IndexRef)> {
    let pack: Pack = toml::from_str(raw).map_err(invalid)?;
    let mut plan = PackPlan {
        name: pack.name,
        version: pack.version.unwrap_or_default(),
        ..PackPlan::default()
    };
    for (id, version) in pack.versions {
        if id == "minecraft" {
            plan.mc_version = version;
        } else if let Some(loader) = loader_from_id(&id) {
            plan.loader = loader;
            plan.loader_version = Some(version);
        }
    }
    if plan.mc_version.is_empty() {
        return Err(PackError::Invalid("no Minecraft version".into()));
    }
    let summary = pack.description.unwrap_or_default();
    Ok((PreparedPack { plan, summary, ..PreparedPack::default() }, pack.index))
}

/// Folder of a path, with a slash at the end or empty.
fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |index| &path[..=index])
}

/// A `.pw.toml` file. `None` for things only a server needs.
pub(crate) fn meta_file(path: &str, raw: &str) -> PackResult<Option<PackFile>> {
    let meta: Meta = toml::from_str(raw).map_err(invalid)?;
    if meta.side == "server" {
        return Ok(None);
    }
    let text = |store: &str, key: &str| -> Option<String> {
        let value = meta.update.get(store)?.get(key)?;
        value.as_str().map(str::to_string).or_else(|| Some(value.as_integer()?.to_string()))
    };
    let id = |store: &str, project: &str, version: &str| {
        Some((store.to_string(), text(store, project)?, text(store, version)?))
    };
    let origin =
        id("modrinth", "mod-id", "version").or_else(|| id("curseforge", "project-id", "file-id"));
    let (hashes, fingerprint) = hashes(&meta.download.hash_format, &meta.download.hash);
    let source = match (meta.download.url, &origin) {
        (Some(url), _) => FileSource::url(url),
        // CurseForge files have no link here. They are looked up while installing.
        (None, Some((store, project, _))) if store == "curseforge" => FileSource::Manual {
            page_url: format!("https://www.curseforge.com/projects/{project}"),
            reason: ManualReason::AuthorOptOut,
        },
        _ => return Err(PackError::Invalid(format!("no download for {}", meta.name))),
    };
    let choice = meta.option.unwrap_or(Choice { optional: false, default: true });
    Ok(Some(PackFile {
        path: format!("{}{}", parent(path), meta.filename),
        file: VersionFile { file_name: meta.filename, source, size: None, hashes, fingerprint },
        optional: choice.optional,
        enabled: !choice.optional || choice.default,
        title: Some(meta.name),
        origin,
    }))
}

/// Reads a text file of the pack by its name.
type Load = Box<dyn FnMut(&str) -> PackResult<String>>;

pub(super) fn read(path: &Path) -> PackResult<PreparedPack> {
    let (root, mut load): (String, Load) = if path.is_dir() {
        let dir = path.to_path_buf();
        let load = move |name: &str| {
            let file = xcvoxel_core::safe_join(&dir, name)?;
            std::fs::read_to_string(&file).map_err(PackError::io(file))
        };
        (String::new(), Box::new(load))
    } else {
        let mut zip = ZipReader::open(path)?;
        let root = find_shallow(&zip, "pack.toml").ok_or(PackError::UnknownFormat)?;
        let prefix = root.clone();
        (root, Box::new(move |name: &str| Ok(zip.read_text(&format!("{prefix}{name}"))?)))
    };
    let (mut pack, index_ref) = parse_pack(&load("pack.toml")?)?;
    let index: Index = toml::from_str(&load(&index_ref.file)?).map_err(invalid)?;
    let base = parent(&index_ref.file).to_string();

    let mut listed = HashSet::new();
    for file in &index.files {
        let full = format!("{base}{}", file.file);
        if file.metafile {
            pack.plan.files.extend(meta_file(&file.file, &load(&full)?)?);
        } else {
            listed.insert(file.file.clone());
        }
    }
    // Everything that is not in the index stays where it is.
    let skip = if path.is_dir() {
        let dir = xcvoxel_core::safe_join(path, base.trim_end_matches('/')).unwrap_or(path.into());
        xcvoxel_core::list_files(&dir)?.into_iter().map(|(name, _)| name).collect::<Vec<_>>()
    } else {
        let prefix = format!("{root}{base}");
        let zip = ZipReader::open(path)?;
        zip.files().filter_map(|name| name.strip_prefix(&prefix)).map(str::to_string).collect()
    };
    pack.overrides.push(Overrides {
        skip: skip.into_iter().filter(|name| !listed.contains(name)).collect(),
        ..Overrides::new(path, format!("{root}{base}"))
    });
    Ok(pack)
}

pub(super) async fn read_url(url: &str, net: &NetClient) -> PackResult<PreparedPack> {
    let base = Url::parse(url).map_err(invalid)?;
    let secure = base.scheme() == "https"
        || (base.scheme() == "http" && matches!(base.host_str(), Some("localhost" | "127.0.0.1")));
    if !secure {
        return Err(PackError::Invalid("the address has to start with https://".into()));
    }
    let load = async |url: &Url, format: &str, hash: &str| -> PackResult<String> {
        let bytes = net.get_bytes_limited(url.as_str(), &Vec::new(), MAX_TEXT).await?;
        let algorithm = match format {
            "sha256" => Some(HashAlgorithm::Sha256),
            "sha512" => Some(HashAlgorithm::Sha512),
            "sha1" => Some(HashAlgorithm::Sha1),
            _ => None,
        };
        if let Some(algorithm) = algorithm.filter(|_| !hash.is_empty()) {
            let actual = xcvoxel_net::hash_bytes(&bytes, algorithm);
            if !actual.eq_ignore_ascii_case(hash) {
                return Err(PackError::Invalid(format!("{url} does not match its checksum")));
            }
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let (mut pack, index_ref) = parse_pack(&load(&base, "", "").await?)?;
    let join = |base: &Url, path: &str| -> PackResult<Url> {
        // Paths are relative, so they can neither change the server nor leave the pack.
        xcvoxel_core::safe_join(Path::new("pack"), path)?;
        base.join(path).map_err(invalid)
    };
    let index_url = join(&base, &index_ref.file)?;
    let index: Index =
        toml::from_str(&load(&index_url, &index_ref.hash_format, &index_ref.hash).await?)
            .map_err(invalid)?;
    let (metafiles, files): (Vec<IndexFile>, Vec<IndexFile>) =
        index.files.into_iter().partition(|file| file.metafile);
    let format_of =
        |file: &IndexFile| file.hash_format.clone().unwrap_or(index.hash_format.clone());
    // Collected first: a lazy iterator would keep this function from running on other threads.
    let requests: Vec<_> = metafiles
        .iter()
        .map(async |file| {
            let raw = load(&join(&index_url, &file.file)?, &format_of(file), &file.hash).await?;
            meta_file(&file.file, &raw)
        })
        .collect();
    let found: Vec<Option<PackFile>> =
        futures_util::stream::iter(requests).buffered(16).try_collect().await?;
    pack.plan.files.extend(found.into_iter().flatten());
    for file in files {
        let file_url = join(&index_url, &file.file)?;
        let format = format_of(&file);
        let path = file.alias.unwrap_or(file.file);
        let (hashes, fingerprint) = hashes(&format, &file.hash);
        pack.plan.files.push(PackFile {
            file: VersionFile {
                file_name: path.rsplit('/').next().unwrap_or(&path).to_string(),
                source: FileSource::url(file_url),
                size: None,
                hashes,
                fingerprint,
            },
            path,
            optional: false,
            enabled: true,
            title: None,
            origin: None,
        });
    }
    Ok(pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_files_name_their_origin() {
        let raw = r#"
name = "Sodium"
filename = "sodium.jar"
side = "client"
[download]
url = "https://cdn.modrinth.com/data/AANobbMI/versions/abc/sodium.jar"
hash-format = "sha512"
hash = "AA"
[update.modrinth]
mod-id = "AANobbMI"
version = "abc"
[option]
optional = true
"#;
        let file = meta_file("mods/sodium.pw.toml", raw).expect("parse").expect("file");
        assert_eq!(file.path, "mods/sodium.jar");
        assert!(file.optional && !file.enabled);
        assert_eq!(file.file.hashes.sha512.as_deref(), Some("aa"));
        assert_eq!(file.origin, Some(("modrinth".into(), "AANobbMI".into(), "abc".into())));

        let curse = raw
            .replace(
                "url = \"https://cdn.modrinth.com/data/AANobbMI/versions/abc/sodium.jar\"",
                "mode = \"metadata:curseforge\"",
            )
            .replace(
                "[update.modrinth]\nmod-id = \"AANobbMI\"\nversion = \"abc\"",
                "[update.curseforge]\nfile-id = 5\nproject-id = 7",
            );
        let file = meta_file("mods/sodium.pw.toml", &curse).expect("parse").expect("file");
        assert_eq!(file.origin, Some(("curseforge".into(), "7".into(), "5".into())));
        let server = raw.replace("side = \"client\"", "side = \"server\"");
        assert!(meta_file("mods/sodium.pw.toml", &server).expect("parse").is_none());
    }
}
