//! License texts of all crates that end up in the programs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::TaskResult;

const PROGRAMS: [&str; 2] = ["xcvoxel-ui", "xcvoxel-cli"];
const RULE: &str =
    "\n\n--------------------------------------------------------------------------------\n\n";

pub fn write(target: &Path) -> TaskResult {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--locked"])
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into());
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let packages = contained_packages(&metadata);

    // Many crates share the same text, which is needed only once.
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut without_text = Vec::new();
    for package in packages.iter().filter(|package| !package["source"].is_null()) {
        let text = |key: &str| package[key].as_str().unwrap_or_default();
        let license = text("license");
        let title = format!("{} {} ({license})", text("name"), text("version"));
        let found = license_texts(Path::new(text("manifest_path")));
        if found.is_empty() {
            without_text.push(format!("{title} {}", text("repository")));
        }
        for text in found {
            texts.entry(text).or_default().push(title.clone());
        }
    }

    let mut out = String::from("Licenses of the software that XCVoxel contains\n");
    if !without_text.is_empty() {
        write!(out, "\nWithout a license text of their own:\n  {}", without_text.join("\n  "))?;
    }
    let mut texts: Vec<(String, Vec<String>)> = texts.into_iter().collect();
    texts.sort_by(|a, b| a.1.cmp(&b.1));
    for (text, users) in texts {
        write!(out, "{RULE}{}\n\n{text}", users.join("\n"))?;
    }
    out.push('\n');
    fs::write(target, out)?;
    println!("{}: {} crates", target.display(), packages.len());
    Ok(())
}

/// The packages the programs need while they run, but not those for building and testing.
fn contained_packages(metadata: &Value) -> Vec<&Value> {
    let list = |value: &'static str| metadata[value].as_array().into_iter().flatten();
    let nodes: BTreeMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| Some((node["id"].as_str()?, node)))
        .collect();
    let mut open: Vec<&str> = list("packages")
        .filter(|package| package["name"].as_str().is_some_and(|name| PROGRAMS.contains(&name)))
        .filter_map(|package| package["id"].as_str())
        .collect();
    let mut seen = BTreeSet::new();
    while let Some(id) = open.pop() {
        if !seen.insert(id) {
            continue;
        }
        let dependencies = nodes.get(id).and_then(|node| node["deps"].as_array());
        for dependency in dependencies.into_iter().flatten() {
            let kinds = dependency["dep_kinds"].as_array().into_iter().flatten();
            if kinds.into_iter().any(|kind| kind["kind"].is_null()) {
                open.extend(dependency["pkg"].as_str());
            }
        }
    }
    list("packages")
        .filter(|package| package["id"].as_str().is_some_and(|id| seen.contains(id)))
        .collect()
}

fn license_texts(manifest: &Path) -> Vec<String> {
    let entries = manifest.parent().map(fs::read_dir);
    let Some(Ok(entries)) = entries else {
        return Vec::new();
    };
    let mut texts: Vec<String> = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_uppercase();
            ["LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE"]
                .iter()
                .any(|start| name.starts_with(start))
        })
        .filter_map(|entry| fs::read_to_string(entry.path()).ok())
        .map(|text| text.replace("\r\n", "\n").trim().to_string())
        .filter(|text| !text.is_empty())
        .collect();
    texts.sort();
    texts
}
