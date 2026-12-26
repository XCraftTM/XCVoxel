//! Tells which mod a class of a stack trace is from.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use xcvoxel_core::{ZipReader, in_parallel};

use crate::mod_meta::{MAX_NESTED_BYTES, MAX_NESTING, nested_jars};

/// Packages of the game, its loaders and what comes with them.
const NO_MOD: [&str; 9] = [
    "java.",
    "javax.",
    "net.minecraft",
    "com.mojang.",
    "org.spongepowered.asm",
    "net.fabricmc.loader",
    "net.neoforged.fml",
    "net.minecraftforge.fml",
    "cpw.mods.",
];

/// Packages and lists of mixins of some mods.
#[derive(Debug, Default)]
pub struct ModClasses {
    /// The mod is known by its place in the list. `None` for what several mods contain.
    packages: HashMap<String, Option<usize>>,
    mixins: HashMap<String, usize>,
}

impl ModClasses {
    /// Look into the files of mods. That takes a moment, so call it on a worker thread.
    pub fn read(files: &[PathBuf]) -> Self {
        let numbered: Vec<(usize, &PathBuf)> = files.iter().enumerate().collect();
        let contents = in_parallel(&numbered, |part| {
            part.iter().map(|(ix, file)| (*ix, Contents::of_file(file))).collect()
        });
        let mut all = Self::default();
        for (ix, contents) in contents {
            for package in contents.packages {
                let owner = all.packages.entry(package).or_insert(Some(ix));
                if *owner != Some(ix) {
                    *owner = None;
                }
            }
            for config in contents.mixins {
                all.mixins.entry(config).or_insert(ix);
            }
        }
        all
    }

    /// The mod a class such as `net.example.Main` belongs to.
    pub fn owner(&self, class: &str) -> Option<usize> {
        let (package, _) = class.rsplit_once('.')?;
        self.packages.get(package).copied().flatten()
    }

    /// The mod with a list of mixins such as `example.mixins.json`.
    pub fn owner_of_mixins(&self, config: &str) -> Option<usize> {
        self.mixins.get(config).copied()
    }
}

#[derive(Default)]
struct Contents {
    packages: HashSet<String>,
    mixins: HashSet<String>,
}

impl Contents {
    fn of_file(path: &Path) -> Self {
        let mut contents = Self::default();
        if let Ok(mut zip) = ZipReader::open(path) {
            contents.add(&mut zip, 0);
        }
        contents
    }

    fn add<R: Read + Seek>(&mut self, zip: &mut ZipReader<R>, depth: usize) {
        for name in zip.files() {
            if let Some((folder, file)) = name.rsplit_once('/')
                && file.ends_with(".class")
                && !folder.starts_with("META-INF")
            {
                let package = folder.replace('/', ".");
                if !NO_MOD.iter().any(|known| package.starts_with(known)) {
                    self.packages.insert(package);
                }
            } else if name.ends_with(".json") && name.contains("mixin") && !name.contains('/') {
                self.mixins.insert(name.to_string());
            }
        }
        if depth == MAX_NESTING {
            return;
        }
        for name in nested_jars(zip) {
            let Ok(bytes) = zip.read_limited(&name, MAX_NESTED_BYTES) else { continue };
            if let Ok(mut inner) = ZipReader::from_bytes(bytes, Path::new(&name)) {
                self.add(&mut inner, depth + 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;

    use super::*;

    #[test]
    fn classes_lead_to_their_mod() {
        let tmp = TempDir::new().expect("temp dir");
        let jar = |name: &str, entries: &[(&str, &[u8])]| {
            let path = tmp.path().join(name);
            let mut zip = ZipBuilder::create(&path).expect("create");
            for (entry, bytes) in entries {
                zip.add_bytes(entry, bytes).expect("add");
            }
            zip.finish().expect("finish");
            path
        };
        let inner = jar("inner.jar", &[("lib/part/Tool.class", b"x")]);
        let inner = std::fs::read(inner).expect("read");
        let first = jar(
            "a.jar",
            &[
                ("a/main/Main.class", b"x"),
                ("shared/Helper.class", b"x"),
                ("net/minecraft/Fake.class", b"x"),
                ("a.mixins.json", b"{}"),
                ("META-INF/jars/inner.jar", &inner),
            ],
        );
        let second = jar("b.jar", &[("shared/Helper.class", b"x"), ("b/Main.class", b"x")]);

        let classes = ModClasses::read(&[first, second, tmp.path().join("gone.jar")]);
        let owners = ["a.main.Main", "a.main.Main$Inner", "lib.part.Tool", "b.Main"];
        assert_eq!(owners.map(|class| classes.owner(class)), [Some(0), Some(0), Some(0), Some(1)]);
        let nobody = ["shared.Helper", "net.minecraft.Fake", "a.Other", "Main"];
        assert!(nobody.iter().all(|class| classes.owner(class).is_none()));
        assert_eq!(classes.owner_of_mixins("a.mixins.json"), Some(0));
    }
}
