//! Reads names, versions, dependencies and icons straight from mod JARs and resource packs.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek};
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;
use xcvoxel_core::{CoreResult, LoaderKind, ZipReader};

use crate::pack_format::Formats;

/// Nested JARs are followed this deep to learn which mods a file brings along.
pub(crate) const MAX_NESTING: usize = 2;
pub(crate) const MAX_NESTED_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyKind {
    Required,
    Optional,
    /// The mods must not be installed together.
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModDependency {
    pub id: String,
    /// Alternatives, any of which is enough. Empty means every version.
    pub versions: Vec<String>,
    pub kind: DependencyKind,
}

impl ModDependency {
    pub fn accepts(&self, version: &str) -> bool {
        self.versions.is_empty()
            || self.versions.iter().any(|range| crate::version_range::matches(range, version))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModMetadata {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    pub homepage: Option<String>,
    pub loaders: Vec<LoaderKind>,
    pub dependencies: Vec<ModDependency>,
    /// Other mod ids this file stands in for.
    pub provides: Vec<String>,
    /// Ids and versions of mods packed inside this file.
    pub embedded: Vec<(String, String)>,
    /// Path of the icon inside the archive.
    pub icon: Option<String>,
}

/// Metadata of a resource pack or data pack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackMetadata {
    pub description: String,
    pub formats: Option<Formats>,
    pub icon: Option<String>,
}

/// Inspect a mod file like `loader` does. Returns `None` for archives without known metadata.
pub fn inspect_mod(path: &Path, loader: LoaderKind) -> CoreResult<Option<ModMetadata>> {
    Ok(for_loader(&descriptions(path)?, loader).cloned())
}

/// What a mod file says about itself. One for several loaders has a description for each of them,
/// often with other dependencies. The loader it is for comes first in its `loaders`.
pub(crate) fn descriptions(path: &Path) -> CoreResult<Vec<ModMetadata>> {
    Ok(inspect_archive(&mut ZipReader::open(path)?, 0))
}

/// The description a loader reads, or any if there is none for it.
pub(crate) fn for_loader(found: &[ModMetadata], loader: LoaderKind) -> Option<&ModMetadata> {
    let of = |loader| found.iter().find(|meta| meta.loaders.first() == Some(loader));
    let shared = loader.shares_description_with();
    loader.compatible_mod_loaders().iter().chain(&shared).find_map(of).or(found.first())
}

fn inspect_archive<R: Read + Seek>(zip: &mut ZipReader<R>, depth: usize) -> Vec<ModMetadata> {
    let mut found: Vec<ModMetadata> = Vec::new();
    if zip.contains("quilt.mod.json") {
        found.extend(read_json(zip, "quilt.mod.json").and_then(|json| parse_quilt(&json)));
    }
    if zip.contains("fabric.mod.json") {
        found.extend(read_json(zip, "fabric.mod.json").and_then(|json| parse_fabric(&json)));
    }
    let jar_version = jar_version(zip);
    for (file, loader) in [
        ("META-INF/neoforge.mods.toml", LoaderKind::NeoForge),
        ("META-INF/mods.toml", LoaderKind::Forge),
    ] {
        if zip.contains(file)
            && let Ok(text) = zip.read_text(file)
        {
            found.extend(parse_mods_toml(&text, loader, jar_version.as_deref()));
        }
    }
    if found.is_empty() {
        for (file, loader) in
            [("mcmod.info", LoaderKind::Forge), ("litemod.json", LoaderKind::LiteLoader)]
        {
            if zip.contains(file) {
                found.extend(read_json(zip, file).and_then(|json| parse_mcmod(&json, loader)));
            }
        }
    }

    if found.is_empty() {
        return found;
    }

    let loaders: Vec<LoaderKind> = found.iter().flat_map(|meta| meta.loaders.clone()).collect();
    let any_icon = found.iter().find_map(|meta| meta.icon.clone());
    let embedded = if depth < MAX_NESTING { embedded_mods(zip, depth) } else { Vec::new() };
    for meta in &mut found {
        let others = loaders.iter().filter(|loader| !meta.loaders.contains(loader));
        meta.loaders = meta.loaders.iter().chain(others).copied().collect();
        let icon = meta.icon.take().or_else(|| any_icon.clone());
        meta.icon = icon
            .map(|icon| icon.trim_start_matches(['.', '/']).to_string())
            .filter(|icon| zip.contains(icon));
        meta.embedded.clone_from(&embedded);
    }
    found
}

/// Names of the JARs a mod brings along.
pub(crate) fn nested_jars<R: Read + Seek>(zip: &ZipReader<R>) -> Vec<String> {
    let is_nested = |name: &&str| name.starts_with("META-INF/jar") && name.ends_with(".jar");
    zip.files().filter(is_nested).map(str::to_string).collect()
}

fn embedded_mods<R: Read + Seek>(zip: &mut ZipReader<R>, depth: usize) -> Vec<(String, String)> {
    let mut mods = BTreeMap::new();
    for name in nested_jars(zip) {
        let Ok(bytes) = zip.read_limited(&name, MAX_NESTED_BYTES) else { continue };
        let Ok(mut inner) = ZipReader::from_bytes(bytes, Path::new(&name)) else { continue };
        for meta in inspect_archive(&mut inner, depth + 1) {
            for id in &meta.provides {
                mods.insert(id.clone(), meta.version.clone());
            }
            mods.extend(meta.embedded);
            mods.insert(meta.id, meta.version);
        }
    }
    mods.into_iter().collect()
}

pub fn inspect_pack(path: &Path) -> CoreResult<Option<PackMetadata>> {
    let (text, has_icon) = if path.is_dir() {
        let Ok(text) = std::fs::read_to_string(path.join("pack.mcmeta")) else {
            return Ok(None);
        };
        (text, path.join("pack.png").is_file())
    } else {
        let mut zip = ZipReader::open(path)?;
        if !zip.contains("pack.mcmeta") {
            return Ok(None);
        }
        (zip.read_text("pack.mcmeta")?, zip.contains("pack.png"))
    };
    Ok(parse_pack_mcmeta(&text, has_icon))
}

fn parse_pack_mcmeta(text: &str, has_icon: bool) -> Option<PackMetadata> {
    let json = parse_lenient(text)?;
    let pack = json.get("pack")?;
    Some(PackMetadata {
        description: plain_text(pack.get("description").unwrap_or(&Value::Null)),
        formats: formats(pack),
        icon: has_icon.then(|| "pack.png".to_string()),
    })
}

/// There were three ways to write down the formats of a pack, and most packs use several.
fn formats(pack: &Value) -> Option<Formats> {
    // `97`, `97.1` or `[97, 1]`. Nothing breaks when only the second number changes.
    let format = |value: &Value| Some(value.get(0).unwrap_or(value).as_f64()? as u32);
    let supported = pack.get("supported_formats");
    let (min, max) = match supported {
        Some(Value::Array(range)) => (range.first(), range.last()),
        Some(Value::Object(range)) => (range.get("min_inclusive"), range.get("max_inclusive")),
        one => (one, one),
    };
    let first = |ways: [Option<&Value>; 3]| ways.into_iter().flatten().find_map(format);
    let oldest = first([pack.get("min_format"), min, pack.get("pack_format")])?;
    Some((oldest, first([pack.get("max_format"), max, pack.get("pack_format")]).unwrap_or(oldest)))
}

/// Text of a Minecraft text component without formatting codes.
pub fn plain_text(value: &Value) -> String {
    fn collect(value: &Value, out: &mut String) {
        match value {
            Value::String(text) => out.push_str(text),
            Value::Array(parts) => parts.iter().for_each(|part| collect(part, out)),
            Value::Object(map) => {
                for key in ["text", "fallback", "translate"] {
                    if let Some(Value::String(text)) = map.get(key) {
                        out.push_str(text);
                        break;
                    }
                }
                if let Some(extra) = map.get("extra") {
                    collect(extra, out);
                }
            }
            _ => {}
        }
    }
    let mut raw = String::new();
    collect(value, &mut raw);
    strip_formatting(&raw)
}

/// Remove `§x` color and style codes.
pub fn strip_formatting(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

fn read_json<R: Read + Seek>(zip: &mut ZipReader<R>, name: &str) -> Option<Value> {
    parse_lenient(&zip.read_text(name).ok()?)
}

/// Many mods ship JSON with raw line breaks inside strings. The game accepts it, so do we.
fn parse_lenient(text: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str(text) {
        return Some(value);
    }
    let mut fixed = String::with_capacity(text.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in text.chars() {
        if in_string && !escaped && c.is_control() {
            fixed.push_str(if c == '\n' { "\\n" } else { " " });
            continue;
        }
        if c == '"' && !escaped {
            in_string = !in_string;
        }
        escaped = c == '\\' && !escaped;
        fixed.push(c);
    }
    serde_json::from_str(&fixed).ok()
}

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

/// Strings, or objects with a `name`, as used for author lists.
fn names(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|entry| entry.as_str().or_else(|| entry.get("name")?.as_str()))
            .map(str::to_string)
            .collect(),
        Some(Value::String(one)) => vec![one.clone()],
        // Quilt: `{"Name": "Role"}`.
        Some(Value::Object(map)) => map.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::String(one) => vec![one.clone()],
        Value::Array(list) => list.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

/// A path, or a map from size to path: take the largest.
fn icon_path(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(path) => Some(path.clone()),
        Value::Object(sizes) => sizes
            .iter()
            .max_by_key(|(size, _)| size.parse::<u32>().unwrap_or(0))
            .and_then(|(_, path)| path.as_str())
            .map(str::to_string),
        _ => None,
    }
}

fn parse_fabric(json: &Value) -> Option<ModMetadata> {
    // Very old files wrap the object in a list.
    let json = json.as_array().and_then(|list| list.first()).unwrap_or(json);
    let id = text(json.get("id"));
    let mut dependencies = Vec::new();
    for (key, kind) in [
        ("depends", DependencyKind::Required),
        ("recommends", DependencyKind::Optional),
        ("suggests", DependencyKind::Optional),
        ("breaks", DependencyKind::Conflict),
    ] {
        let Some(map) = json.get(key).and_then(Value::as_object) else { continue };
        dependencies.extend(map.iter().map(|(id, versions)| ModDependency {
            id: id.clone(),
            versions: strings(versions),
            kind,
        }));
    }
    (!id.is_empty()).then(|| ModMetadata {
        name: non_empty(text(json.get("name")), &id),
        version: text(json.get("version")),
        description: text(json.get("description")),
        authors: names(json.get("authors")),
        homepage: json.pointer("/contact/homepage").and_then(Value::as_str).map(str::to_string),
        loaders: vec![LoaderKind::Fabric],
        dependencies,
        provides: json.get("provides").map(strings).unwrap_or_default(),
        embedded: Vec::new(),
        icon: icon_path(json.get("icon")),
        id,
    })
}

fn parse_quilt(json: &Value) -> Option<ModMetadata> {
    let loader = json.get("quilt_loader")?;
    let meta = loader.get("metadata").unwrap_or(&Value::Null);
    let id = text(loader.get("id"));
    let mut dependencies = Vec::new();
    for (key, kind) in [("depends", DependencyKind::Required), ("breaks", DependencyKind::Conflict)]
    {
        for entry in loader.get(key).and_then(Value::as_array).into_iter().flatten() {
            // Lists mean "any of these"; the first one is as good as the others.
            let entry = entry.as_array().and_then(|any| any.first()).unwrap_or(entry);
            let name = entry.as_str().map(str::to_string).unwrap_or_else(|| text(entry.get("id")));
            if name.is_empty() {
                continue;
            }
            let optional = entry.get("optional").and_then(Value::as_bool).unwrap_or(false);
            dependencies.push(ModDependency {
                // Quilt ids may carry their Maven group: `org.quiltmc:quilt_loader`.
                id: name.rsplit(':').next().unwrap_or(&name).to_string(),
                versions: entry.get("versions").map(strings).unwrap_or_default(),
                kind: if optional { DependencyKind::Optional } else { kind },
            });
        }
    }
    let provides = loader
        .get("provides")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.as_str().or_else(|| entry.get("id")?.as_str()))
        .map(str::to_string)
        .collect();
    (!id.is_empty()).then(|| ModMetadata {
        name: non_empty(text(meta.get("name")), &id),
        version: text(loader.get("version")),
        description: text(meta.get("description")),
        authors: names(meta.get("contributors")),
        homepage: meta.pointer("/contact/homepage").and_then(Value::as_str).map(str::to_string),
        loaders: vec![LoaderKind::Quilt],
        dependencies,
        provides,
        embedded: Vec::new(),
        icon: icon_path(meta.get("icon")),
        id,
    })
}

#[derive(Deserialize)]
struct ModsToml {
    #[serde(default, rename = "logoFile")]
    logo_file: Option<String>,
    #[serde(default)]
    mods: Vec<ModsTomlEntry>,
    #[serde(default)]
    dependencies: BTreeMap<String, toml::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModsTomlEntry {
    mod_id: String,
    version: Option<toml::Value>,
    display_name: Option<String>,
    description: Option<String>,
    authors: Option<toml::Value>,
    #[serde(rename = "displayURL")]
    display_url: Option<String>,
    logo_file: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModsTomlDependency {
    mod_id: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    mandatory: Option<bool>,
    version_range: Option<String>,
}

fn parse_mods_toml(
    raw: &str,
    loader: LoaderKind,
    jar_version: Option<&str>,
) -> Option<ModMetadata> {
    let parsed: ModsToml = toml::from_str(raw).ok()?;
    let first = parsed.mods.into_iter().next()?;
    let mut dependencies = Vec::new();
    let mut seen = BTreeSet::new();
    let listed = parsed.dependencies.get(&first.mod_id).and_then(toml::Value::as_array);
    for entry in listed.into_iter().flatten() {
        let Ok(dep) = entry.clone().try_into::<ModsTomlDependency>() else { continue };
        let kind = match dep.kind.as_deref().map(str::to_ascii_lowercase).as_deref() {
            Some("incompatible") => DependencyKind::Conflict,
            Some("optional" | "discouraged") => DependencyKind::Optional,
            Some(_) => DependencyKind::Required,
            None if dep.mandatory == Some(false) => DependencyKind::Optional,
            None => DependencyKind::Required,
        };
        if seen.insert(dep.mod_id.clone()) {
            // A version without brackets is only a recommendation in Maven.
            let is_range = |range: &String| range.trim_start().starts_with(['[', '(']);
            let versions = dep.version_range.into_iter().filter(is_range).collect();
            dependencies.push(ModDependency { id: dep.mod_id, versions, kind });
        }
    }
    let version = match first.version {
        Some(toml::Value::String(version)) if !version.contains("${") => version,
        Some(toml::Value::Float(version)) => version.to_string(),
        _ => jar_version.unwrap_or_default().to_string(),
    };
    let authors = match first.authors {
        Some(toml::Value::String(list)) => {
            list.split(',').map(|name| name.trim().to_string()).filter(|n| !n.is_empty()).collect()
        }
        Some(toml::Value::Array(list)) => {
            list.iter().filter_map(toml::Value::as_str).map(str::to_string).collect()
        }
        _ => Vec::new(),
    };
    Some(ModMetadata {
        name: non_empty(first.display_name.unwrap_or_default(), &first.mod_id),
        version,
        description: first.description.unwrap_or_default().trim().to_string(),
        authors,
        homepage: first.display_url,
        loaders: vec![loader],
        dependencies,
        provides: Vec::new(),
        embedded: Vec::new(),
        icon: first.logo_file.or(parsed.logo_file).filter(|logo| !logo.is_empty()),
        id: first.mod_id,
    })
}

/// `mcmod.info` of Forge up to Minecraft 1.12, and the similar `litemod.json`.
fn parse_mcmod(json: &Value, loader: LoaderKind) -> Option<ModMetadata> {
    let list = json.get("modList").unwrap_or(json);
    let entry = list.as_array().and_then(|list| list.first()).unwrap_or(list);
    let name = text(entry.get("name"));
    let id = non_empty(text(entry.get("modid")), &name);
    let clean_version =
        |version: String| if version.contains("${") { String::new() } else { version };
    (!id.is_empty()).then(|| ModMetadata {
        name: non_empty(name, &id),
        version: clean_version(text(entry.get("version"))),
        description: text(entry.get("description")),
        authors: names(
            entry
                .get("authorList")
                .or_else(|| entry.get("authors"))
                .or_else(|| entry.get("author")),
        ),
        homepage: Some(text(entry.get("url"))).filter(|url| !url.is_empty()),
        loaders: vec![loader],
        dependencies: Vec::new(),
        provides: Vec::new(),
        embedded: Vec::new(),
        icon: Some(text(entry.get("logoFile"))).filter(|logo| !logo.is_empty()),
        id,
    })
}

fn jar_version<R: Read + Seek>(zip: &mut ZipReader<R>) -> Option<String> {
    let manifest = zip.read_text("META-INF/MANIFEST.MF").ok()?;
    manifest
        .lines()
        .find_map(|line| line.strip_prefix("Implementation-Version:"))
        .map(|version| version.trim().to_string())
}

fn non_empty(value: String, fallback: &str) -> String {
    if value.is_empty() { fallback.to_string() } else { value }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;

    use super::*;

    fn jar(dir: &TempDir, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.path().join(name);
        let mut builder = ZipBuilder::create(&path).expect("create");
        for (name, content) in entries {
            builder.add_bytes(name, content).expect("add");
        }
        builder.finish().expect("finish");
        path
    }

    #[test]
    fn reads_fabric_mods_with_nested_jars_and_sloppy_json() {
        let tmp = TempDir::new().expect("temp dir");
        let inner = jar(
            &tmp,
            "inner.jar",
            &[("fabric.mod.json", br#"{"id": "inner-lib", "version": "2.0"}"#)],
        );
        let inner_bytes = std::fs::read(inner).expect("inner");
        let outer = jar(
            &tmp,
            "outer.jar",
            &[
                (
                    "fabric.mod.json",
                    b"{\"id\": \"outer\", \"version\": \"1.2\", \"name\": \"Outer\",
                      \"description\": \"two\nlines\", \"icon\": {\"16\": \"a.png\", \"128\": \"b.png\"},
                      \"authors\": [\"One\", {\"name\": \"Two\"}],
                      \"depends\": {\"fabricloader\": \">=0.16\", \"minecraft\": [\"1.21\", \"1.21.1\"]},
                      \"breaks\": {\"bad\": \"<2\"}}",
                ),
                ("b.png", b"png"),
                ("META-INF/jars/inner.jar", &inner_bytes),
            ],
        );
        let meta = inspect_mod(&outer, LoaderKind::Fabric).expect("read").expect("metadata");
        assert_eq!((meta.name.as_str(), meta.version.as_str()), ("Outer", "1.2"));
        assert_eq!(meta.description, "two\nlines");
        assert_eq!(meta.authors, ["One", "Two"]);
        assert_eq!(meta.icon.as_deref(), Some("b.png"));
        assert_eq!(meta.embedded, [("inner-lib".to_string(), "2.0".to_string())]);
        let conflict = meta.dependencies.iter().find(|d| d.id == "bad").expect("conflict");
        assert_eq!(conflict.kind, DependencyKind::Conflict);
        assert!(conflict.accepts("1.9") && !conflict.accepts("2.0"));
        let minecraft = meta.dependencies.iter().find(|d| d.id == "minecraft").expect("mc");
        assert!(minecraft.accepts("1.21.1") && !minecraft.accepts("1.20"));
    }

    #[test]
    fn reads_forge_family_files_and_merges_loaders() {
        let tmp = TempDir::new().expect("temp dir");
        let toml = br#"
            modLoader = "javafml"
            [[mods]]
            modId = "jei"
            version = "${file.jarVersion}"
            displayName = "Just Enough Items"
            authors = "mezz, others"
            logoFile = "logo.png"
            [[dependencies.jei]]
            modId = "minecraft"
            mandatory = true
            versionRange = "[1.20.1,1.21)"
            [[dependencies.jei]]
            modId = "other"
            type = "incompatible"
            [[dependencies.jei]]
            modId = "recommended"
            versionRange = "1.2"
        "#;
        let path = jar(
            &tmp,
            "jei.jar",
            &[
                ("META-INF/MANIFEST.MF", b"Implementation-Version: 15.2\r\n"),
                ("META-INF/mods.toml", toml),
                ("META-INF/neoforge.mods.toml", toml),
            ],
        );
        let meta = inspect_mod(&path, LoaderKind::NeoForge).expect("read").expect("metadata");
        assert_eq!((meta.id.as_str(), meta.version.as_str()), ("jei", "15.2"));
        assert_eq!(meta.loaders, [LoaderKind::NeoForge, LoaderKind::Forge]);
        assert_eq!(meta.authors, ["mezz", "others"]);
        assert_eq!(meta.icon, None, "missing icon files are ignored");
        assert_eq!(meta.dependencies[1].kind, DependencyKind::Conflict);
        assert!(meta.dependencies[2].accepts("1.1"), "no range, only a recommendation");
    }

    #[test]
    fn every_loader_gets_its_own_description() {
        let tmp = TempDir::new().expect("temp dir");
        let toml = b"[[mods]]\nmodId = \"both\"\n[[dependencies.both]]\nmodId = \"neo_lib\"\n";
        let path = jar(
            &tmp,
            "both.jar",
            &[
                ("fabric.mod.json", br#"{"id": "both", "depends": {"fabric-api": "*"}}"#),
                ("META-INF/neoforge.mods.toml", toml),
            ],
        );
        for (loader, needs) in [
            (LoaderKind::Fabric, "fabric-api"),
            (LoaderKind::Quilt, "fabric-api"),
            (LoaderKind::NeoForge, "neo_lib"),
        ] {
            let meta = inspect_mod(&path, loader).expect("read").expect("metadata");
            assert_eq!((meta.dependencies.len(), meta.dependencies[0].id.as_str()), (1, needs));
            assert_eq!(meta.loaders.len(), 2);
        }
    }

    #[test]
    fn reads_quilt_and_old_forge_mods() {
        let quilt = parse_quilt(
            &serde_json::from_str(
                r#"{"quilt_loader": {"id": "q", "version": "1", "depends": ["a",
                    {"id": "org.x:b", "versions": ">=2", "optional": true}],
                    "metadata": {"name": "Q", "contributors": {"Ann": "Owner"}}}}"#,
            )
            .expect("json"),
        )
        .expect("quilt");
        assert_eq!(quilt.authors, ["Ann"]);
        assert_eq!(quilt.dependencies[1].id, "b");
        assert_eq!(quilt.dependencies[1].kind, DependencyKind::Optional);

        let old = parse_mcmod(
            &serde_json::from_str(
                r#"{"modListVersion": 2, "modList": [{"modid": "ic2", "name": "IC2",
                    "version": "${version}", "authorList": ["Alblaka"]}]}"#,
            )
            .expect("json"),
            LoaderKind::Forge,
        )
        .expect("mcmod");
        assert_eq!((old.name.as_str(), old.version.as_str()), ("IC2", ""));
    }

    #[test]
    fn reads_resource_pack_descriptions() {
        let meta = parse_pack_mcmeta(
            r#"{"pack": {"pack_format": 34, "description":
                [{"text": "§6Faithful"}, " ", {"translate": "x", "fallback": "32x"}]}}"#,
            true,
        )
        .expect("pack");
        assert_eq!(meta.description, "Faithful 32x");
        assert_eq!(meta.formats, Some((34, 34)));
    }

    #[test]
    fn reads_every_way_to_write_pack_formats() {
        let read = |fields: &str| {
            let text = format!(r#"{{"pack": {{"description": "", {fields}}}}}"#);
            parse_pack_mcmeta(&text, false).expect("pack").formats
        };
        let range = r#""pack_format": 34, "supported_formats": "#;
        assert_eq!(read(&format!("{range}[42, 97.1]")), Some((42, 97)));
        let object = r#"{"min_inclusive": 8, "max_inclusive": 69}"#;
        assert_eq!(read(&format!("{range}{object}")), Some((8, 69)));
        assert_eq!(read(&format!("{range}40")), Some((40, 40)));
        assert_eq!(read(r#""min_format": 84, "max_format": [97, 1]"#), Some((84, 97)));
        assert_eq!(read(r#""min_format": [84, 0]"#), Some((84, 84)));
        assert_eq!(read(r#""x": 1"#), None);
    }

    #[test]
    fn unknown_archives_have_no_metadata() {
        let tmp = TempDir::new().expect("temp dir");
        let path = jar(&tmp, "lib.jar", &[("com/x/A.class", b"x")]);
        assert_eq!(inspect_mod(&path, LoaderKind::Fabric).expect("read"), None);
    }
}
