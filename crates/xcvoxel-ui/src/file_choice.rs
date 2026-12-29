//! Which files of a folder the user picked, with folders that can be picked as a whole.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    All,
    Some,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    name: String,
    folder: bool,
}

/// One visible line of the tree.
pub struct Row {
    /// Relative to the root, separated by `/`.
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub folder: bool,
    pub open: bool,
}

pub struct FileChoice {
    root: PathBuf,
    /// Contents of the folders the user has looked into. The root is the empty path.
    known: HashMap<String, Vec<Entry>>,
    open: HashSet<String>,
    /// Chosen files and folders. A folder stands for everything in it.
    chosen: BTreeSet<String>,
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn is_inside(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

impl FileChoice {
    /// `entries` are the names in `root` and whether they are chosen at first.
    pub fn new(root: &Path, entries: Vec<(String, bool)>) -> Self {
        let chosen = entries.iter().filter(|(_, on)| *on).map(|(name, _)| name.clone()).collect();
        let known = entries
            .into_iter()
            .map(|(name, _)| Entry { folder: root.join(&name).is_dir(), name })
            .collect();
        Self {
            root: root.to_path_buf(),
            known: HashMap::from([(String::new(), known)]),
            open: HashSet::new(),
            chosen,
        }
    }

    pub fn selected(&self) -> Vec<String> {
        self.chosen.iter().cloned().collect()
    }

    pub fn top_level_names(&self) -> Vec<String> {
        self.known.get("").into_iter().flatten().map(|entry| entry.name.clone()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.known.get("").is_none_or(Vec::is_empty)
    }

    pub fn select_all(&mut self) {
        self.chosen = self.top_level_names().into_iter().collect();
    }

    pub fn clear_all(&mut self) {
        self.chosen.clear();
    }

    pub fn set_selected(&mut self, path: &str, on: bool) {
        if on {
            if self.choice(path) == Choice::All {
                return;
            }
            self.chosen.retain(|chosen| !is_inside(chosen, path));
            self.chosen.insert(path.to_string());
            self.merge_up(parent(path));
        } else {
            self.chosen.remove(path);
            self.chosen.retain(|chosen| !is_inside(chosen, path));
            if self.chosen_folder(path).is_some() {
                self.toggle(path);
            }
        }
    }

    /// Combined state of all top-level entries matching `predicate`, or `None` when none exist.
    pub fn group_choice(&self, predicate: impl Fn(&str) -> bool) -> Option<Choice> {
        let mut saw_all = false;
        let mut saw_none = false;
        let mut saw_some = false;
        for name in self.top_level_names() {
            if !predicate(&name) {
                continue;
            }
            match self.choice(&name) {
                Choice::All => saw_all = true,
                Choice::None => saw_none = true,
                Choice::Some => saw_some = true,
            }
        }
        if !saw_all && !saw_none && !saw_some {
            return None;
        }
        if saw_some || (saw_all && saw_none) {
            Some(Choice::Some)
        } else if saw_all {
            Some(Choice::All)
        } else {
            Some(Choice::None)
        }
    }

    pub fn choice(&self, path: &str) -> Choice {
        if self.chosen.contains(path) || self.chosen_folder(path).is_some() {
            Choice::All
        } else if self.chosen.iter().any(|chosen| is_inside(chosen, path)) {
            Choice::Some
        } else {
            Choice::None
        }
    }

    /// The chosen folder a path is in.
    fn chosen_folder(&self, path: &str) -> Option<String> {
        self.chosen.iter().find(|folder| is_inside(path, folder)).cloned()
    }

    pub fn toggle(&mut self, path: &str) {
        if self.chosen.remove(path) {
            return;
        }
        if let Some(folder) = self.chosen_folder(path) {
            // Everything in the folder stays chosen, except for this path.
            self.chosen.remove(&folder);
            let mut current = path;
            while current != folder {
                let above = parent(current);
                for entry in self.known.get(above).into_iter().flatten() {
                    let sibling = join(above, &entry.name);
                    if sibling != current {
                        self.chosen.insert(sibling);
                    }
                }
                current = above;
            }
            return;
        }
        self.chosen.retain(|chosen| !is_inside(chosen, path));
        self.chosen.insert(path.to_string());
        self.merge_up(parent(path));
    }

    /// A folder whose contents are all chosen counts as chosen itself.
    fn merge_up(&mut self, folder: &str) {
        let Some(entries) = self.known.get(folder).filter(|_| !folder.is_empty()) else {
            return;
        };
        let paths: Vec<_> = entries.iter().map(|entry| join(folder, &entry.name)).collect();
        if paths.iter().all(|path| self.chosen.contains(path)) {
            for path in paths {
                self.chosen.remove(&path);
            }
            self.chosen.insert(folder.to_string());
            self.merge_up(parent(folder));
        }
    }

    pub fn toggle_open(&mut self, folder: &str) {
        if self.open.remove(folder) {
            return;
        }
        self.open.insert(folder.to_string());
        if !self.known.contains_key(folder) {
            let mut entries = read(&self.root.join(folder));
            entries.sort_by_cached_key(|entry| (!entry.folder, entry.name.to_lowercase()));
            self.known.insert(folder.to_string(), entries);
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.add_rows("", 0, &mut rows);
        rows
    }

    fn add_rows(&self, folder: &str, depth: usize, rows: &mut Vec<Row>) {
        for entry in self.known.get(folder).into_iter().flatten() {
            let path = join(folder, &entry.name);
            let open = self.open.contains(&path);
            rows.push(Row {
                path: path.clone(),
                name: entry.name.clone(),
                depth,
                folder: entry.folder,
                open,
            });
            if open {
                self.add_rows(&path, depth + 1, rows);
            }
        }
    }
}

fn read(folder: &Path) -> Vec<Entry> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let entry = |entry: std::fs::DirEntry| Entry {
        name: entry.file_name().to_string_lossy().into_owned(),
        folder: entry.path().is_dir(),
    };
    entries.flatten().map(entry).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> (tempfile::TempDir, FileChoice) {
        let dir = tempfile::tempdir().expect("temp dir");
        for file in ["config/a.toml", "config/sub/b.toml", "config/sub/c.toml", "options.txt"] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
            std::fs::write(path, "").expect("write");
        }
        let entries = vec![("config".to_string(), true), ("options.txt".to_string(), false)];
        let choice = FileChoice::new(dir.path(), entries);
        (dir, choice)
    }

    #[test]
    fn leaving_out_one_file_keeps_the_rest_of_the_folder() {
        let (_dir, mut files) = files();
        files.toggle_open("config");
        files.toggle_open("config/sub");
        assert_eq!(files.choice("config/sub/b.toml"), Choice::All);

        files.toggle("config/sub/b.toml");
        assert_eq!(files.selected(), ["config/a.toml", "config/sub/c.toml"]);
        assert_eq!(files.choice("config"), Choice::Some);
        assert_eq!(files.choice("config/sub"), Choice::Some);
        assert_eq!(files.choice("config/sub/b.toml"), Choice::None);

        // Adding it again leads back to where it started.
        files.toggle("config/sub/b.toml");
        assert_eq!(files.selected(), ["config"]);
    }

    #[test]
    fn a_partly_chosen_folder_becomes_chosen_and_then_empty() {
        let (_dir, mut files) = files();
        files.toggle_open("config");
        files.toggle("config/a.toml");
        assert_eq!(files.choice("config"), Choice::Some);
        files.toggle("config");
        assert_eq!(files.selected(), ["config"]);
        files.toggle("config");
        assert!(files.selected().is_empty());
    }

    #[test]
    fn rows_follow_the_open_folders() {
        let (_dir, mut files) = files();
        let names = |files: &FileChoice| {
            files.rows().into_iter().map(|row| (row.name, row.depth)).collect::<Vec<_>>()
        };
        assert_eq!(names(&files), [("config".into(), 0), ("options.txt".into(), 0)]);
        files.toggle_open("config");
        assert_eq!(
            names(&files),
            [
                ("config".into(), 0),
                ("sub".into(), 1),
                ("a.toml".into(), 1),
                ("options.txt".into(), 0)
            ]
        );
    }

    #[test]
    fn set_selected_and_group_choice_stay_in_sync() {
        let (_dir, mut files) = files();
        assert_eq!(files.group_choice(|n| n == "config"), Some(Choice::All));
        files.toggle_open("config");
        files.toggle("config/a.toml");
        assert_eq!(files.group_choice(|n| n == "config"), Some(Choice::Some));
        files.set_selected("config", false);
        assert_eq!(files.choice("config"), Choice::None);
        files.set_selected("config", true);
        assert_eq!(files.choice("config"), Choice::All);
        files.clear_all();
        assert!(files.selected().is_empty());
        files.select_all();
        assert_eq!(files.selected(), ["config", "options.txt"]);
    }
}
