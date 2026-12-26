//! Keeps the translations and the source code in step: every key the interface asks for exists,
//! and no translation is left over.

use std::collections::BTreeSet;
use std::path::Path;

fn collect_sources(dir: &Path, out: &mut String) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push_str(&std::fs::read_to_string(&path).unwrap());
        }
    }
}

fn is_key(literal: &str) -> bool {
    literal.split_once('.').is_some_and(|(section, name)| {
        let valid = |part: &str| {
            !part.is_empty()
                && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        };
        // `icon.png` and `options.txt` are files, not texts.
        valid(section) && valid(name) && !["png", "txt"].contains(&name)
    })
}

#[test]
fn every_translation_key_is_defined_and_used() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let english = std::fs::read_to_string(root.join("../../locales/en.toml")).unwrap();
    let defined: BTreeSet<&str> = english
        .lines()
        .filter_map(|line| line.strip_prefix('"')?.split_once("\" = ").map(|(key, _)| key))
        .collect();
    let sections: BTreeSet<&str> =
        defined.iter().filter_map(|key| key.split_once('.').map(|(section, _)| section)).collect();

    let mut source = String::new();
    collect_sources(&root.join("src"), &mut source);
    // Texts about a number of things have a second form for a single one.
    let single: Vec<String> = source
        .split(".tn(\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(|key| format!("{key}_one"))
        .collect();
    let used: BTreeSet<&str> = source
        .lines()
        .flat_map(|line| line.split('"').skip(1).step_by(2))
        .filter(|literal| is_key(literal))
        .filter(|key| key.split_once('.').is_some_and(|(section, _)| sections.contains(section)))
        .chain(single.iter().map(String::as_str))
        .collect();

    let missing: Vec<_> = used.difference(&defined).collect();
    let is_form_of_used =
        |key: &str| key.strip_suffix("_one").is_some_and(|base| used.contains(base));
    let unused: Vec<_> = defined.difference(&used).filter(|key| !is_form_of_used(key)).collect();
    assert!(missing.is_empty(), "missing in locales/en.toml: {missing:?}");
    assert!(unused.is_empty(), "never used by the interface: {unused:?}");
}
