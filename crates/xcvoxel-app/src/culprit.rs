//! Search for the mods behind a problem: only a part of them is on for each start of the game, and
//! the user tells whether the problem is still there.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::{Deserialize, Serialize};
use xcvoxel_core::{InstanceRecord, write_file_atomic};
use xcvoxel_instance::content::DISABLED_SUFFIX;
use xcvoxel_instance::index::enabled_name;
use xcvoxel_instance::{ContentItem, ContentKind, DependencyKind};

use crate::error::{AppError, AppResult, blocking};
use crate::instances::write_json;
use crate::launcher::Launcher;

/// Next to what is known about the mods, so a copy of the instance can end the search as well.
pub(crate) const SEARCH_FILE: &str = ".index/culprit.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Suspect {
    name: String,
    /// Name of the file while the mod is on.
    file: String,
    /// Mods it does not start without, as places in the list.
    needs: Vec<usize>,
}

/// A search that goes on until the mods behind a problem are known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CulpritSearch {
    /// Mods that were on, each behind those it needs.
    suspects: Vec<Suspect>,
    /// Whether the problem was there in each of the tests so far.
    answers: Vec<bool>,
}

/// Where a search is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CulpritStep {
    /// The game has to be tried with these mods.
    Test {
        on: BTreeSet<usize>,
        /// About how many tests are left, with this one.
        left: usize,
    },
    /// Only all of these together cause the problem. Without any, no mod is to blame.
    Found(Vec<usize>),
}

impl CulpritSearch {
    pub fn new(mods: &[ContentItem]) -> Self {
        let mods: Vec<&ContentItem> = mods.iter().filter(|item| item.enabled).collect();
        let mut files: HashMap<&str, usize> = HashMap::new();
        // Mods inside of other files come last, because the real one counts if there are both.
        for (ix, item) in mods.iter().enumerate() {
            let ids = item.meta.iter().flat_map(|meta| meta.provides.iter().chain([&meta.id]));
            for id in ids {
                files.entry(id).or_insert(ix);
            }
        }
        for (ix, item) in mods.iter().enumerate() {
            for (id, _) in item.meta.iter().flat_map(|meta| &meta.embedded) {
                files.entry(id).or_insert(ix);
            }
        }
        let needs = |ix: usize| {
            let dependencies = mods[ix].meta.iter().flat_map(|meta| &meta.dependencies);
            let required = dependencies.filter(|dep| dep.kind == DependencyKind::Required);
            required
                .filter_map(|dep| files.get(dep.id.as_str()).copied())
                .filter(move |on| *on != ix)
        };

        let mut order: Vec<usize> = Vec::new();
        let mut seen = vec![false; mods.len()];
        for first in 0..mods.len() {
            // Goes down to the last mod something needs, and lists them on the way back.
            let mut path = vec![(first, false)];
            while let Some((ix, is_done)) = path.pop() {
                if is_done {
                    order.push(ix);
                } else if !std::mem::replace(&mut seen[ix], true) {
                    path.push((ix, true));
                    path.extend(needs(ix).map(|other| (other, false)));
                }
            }
        }
        let place = |ix: usize| order.iter().position(|one| *one == ix);
        let suspect = |ix: &usize| Suspect {
            name: mods[*ix].title().to_string(),
            file: enabled_name(&mods[*ix].file_name).to_string(),
            needs: needs(*ix).filter_map(place).collect(),
        };
        Self { suspects: order.iter().map(suspect).collect(), answers: Vec::new() }
    }

    /// Number of mods that are looked at.
    pub fn len(&self) -> usize {
        self.suspects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.suspects.is_empty()
    }

    pub fn name(&self, ix: usize) -> &str {
        self.suspects.get(ix).map_or("", |suspect| &suspect.name)
    }

    /// Number of tests so far.
    pub fn tests(&self) -> usize {
        self.answers.len()
    }

    /// Go on after a test.
    pub fn answered(mut self, is_there: bool) -> Self {
        self.answers.push(is_there);
        self
    }

    /// Go back to the last test.
    pub fn undone(mut self) -> Self {
        self.answers.pop();
        self
    }

    /// Mods together with everything they need.
    fn with_needs(&self, mods: impl IntoIterator<Item = usize>) -> BTreeSet<usize> {
        let mut all = BTreeSet::new();
        let mut open: Vec<usize> = mods.into_iter().collect();
        while let Some(ix) = open.pop() {
            if let Some(suspect) = self.suspects.get(ix).filter(|_| all.insert(ix)) {
                open.extend(&suspect.needs);
            }
        }
        all
    }

    /// What the answers so far lead to.
    ///
    /// The first mods of the list up to a certain one are enough for the problem, and halving the
    /// list again and again finds that one. It is to blame. Then the same happens with those in
    /// front of it, as long as the problem does not show up without them.
    pub fn step(&self) -> CulpritStep {
        let mut answers = self.answers.iter().copied();
        let mut found: Vec<usize> = Vec::new();
        let mut count = self.suspects.len();
        let mut bad = vec![self.with_needs(0..count)];
        let mut good: Vec<BTreeSet<usize>> = Vec::new();
        loop {
            let (mut low, mut high) = (0, count);
            while low < high {
                // Most problems have a single cause, so look for others only if it is not enough.
                let is_first_look = !found.is_empty() && low == 0 && high == count;
                let middle = if is_first_look { 0 } else { (low + high) / 2 };
                let on = self.with_needs((0..middle).chain(found.iter().copied()));
                let known = match () {
                    () if bad.iter().any(|less| less.is_subset(&on)) => Some(true),
                    () if good.iter().any(|more| on.is_subset(more)) => Some(false),
                    () => None,
                };
                let is_there = match known.or_else(|| answers.next()) {
                    Some(answer) => answer,
                    None if is_first_look => return CulpritStep::Test { on, left: 1 },
                    None => {
                        let halvings = (high - low + 1).next_power_of_two().ilog2() as usize;
                        return CulpritStep::Test { on, left: halvings + 1 };
                    }
                };
                match is_there {
                    true => high = middle,
                    false => low = middle + 1,
                }
                if known.is_none() {
                    if is_there { bad.push(on) } else { good.push(on) }
                }
            }
            if high == 0 {
                return CulpritStep::Found(found);
            }
            count = high - 1;
            found.push(count);
        }
    }

    /// Mods that do not work without one of them, and that one.
    pub fn depending_on(&self, ix: usize) -> Vec<usize> {
        (0..self.len()).filter(|other| self.with_needs([*other]).contains(&ix)).collect()
    }

    /// Switch the mods on or off. Those that were deleted meanwhile are left out. Returns what
    /// did not work, but nothing keeps the other mods from being switched.
    fn apply(&self, game_dir: &Path, is_on: impl Fn(usize) -> bool) -> Vec<String> {
        let folder = game_dir.join(ContentKind::Mod.dir_name());
        let mut problems = Vec::new();
        for (ix, suspect) in self.suspects.iter().enumerate() {
            let file = folder.join(&suspect.file);
            let off = folder.join(format!("{}{DISABLED_SUFFIX}", suspect.file));
            // A file can be there twice, on and off. Then the one that is on goes here.
            let aside = folder.join(format!("copy-of-{}{DISABLED_SUFFIX}", suspect.file));
            let (from, to) = match (is_on(ix), file.is_file()) {
                (true, false) if aside.is_file() => (aside, file),
                (true, false) => (off, file),
                (false, true) if off.exists() => (file, aside),
                (false, true) => (file, off),
                _ => continue,
            };
            let result = match to.try_exists() {
                Ok(true) => Err(ErrorKind::AlreadyExists.into()),
                _ if !from.is_file() => Ok(()),
                _ => fs::rename(&from, &to),
            };
            if let Err(err) = result {
                problems.push(format!("{}: {err}", suspect.name));
            }
        }
        problems
    }
}

impl Launcher {
    /// Look at the mods of an instance for a search. Nothing changes yet.
    pub async fn plan_culprit_search(&self, inst: &InstanceRecord) -> AppResult<CulpritSearch> {
        let mods = self.scan_in_background(inst, ContentKind::Mod).await?;
        Ok(CulpritSearch::new(&mods))
    }

    /// The search that is going on in an instance.
    pub fn culprit_search(&self, inst: &InstanceRecord) -> Option<CulpritSearch> {
        let raw = fs::read(self.instance_dir(inst).join(SEARCH_FILE)).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    /// A search only finds something as long as nobody else replaces or switches mods.
    pub(crate) fn refuse_during_search(&self, inst: &InstanceRecord) -> AppResult<()> {
        match self.culprit_search(inst) {
            Some(_) => Err(AppError::Searching),
            None => Ok(()),
        }
    }

    /// Start a search or go on with it: switch on what its next test needs, and nothing else. All
    /// mods are on again once the search is over.
    pub async fn go_on_with_culprit_search(
        &self,
        inst: &InstanceRecord,
        search: CulpritSearch,
    ) -> AppResult<CulpritSearch> {
        let guard = self.hold(&inst.id)?;
        let (file, game_dir) = (self.instance_dir(inst).join(SEARCH_FILE), self.game_dir(inst));
        blocking(move || {
            let _guard = guard;
            let before = fs::read(&file).ok();
            // Saved first: whatever goes wrong after that, the search still knows all mods.
            write_json(&file, &search)?;
            let problems = match search.step() {
                CulpritStep::Test { on, .. } => search.apply(&game_dir, |ix| on.contains(&ix)),
                CulpritStep::Found(_) => search.apply(&game_dir, |_| true),
            };
            if problems.is_empty() {
                return Ok(search);
            }
            // The test would be worth nothing. Back to where it can be tried again.
            match before {
                Some(before) => write_file_atomic(&file, &before)?,
                None => {
                    search.apply(&game_dir, |_| true);
                    let _ = fs::remove_file(&file);
                }
            }
            Err(AppError::Other(problems.join("\n")))
        })
        .await
    }

    /// End a search. All mods are on afterwards, except for `without` and those that need it.
    /// This always ends it. Returns what could not be switched.
    pub async fn end_culprit_search(
        &self,
        inst: &InstanceRecord,
        search: CulpritSearch,
        without: Option<usize>,
    ) -> AppResult<Vec<String>> {
        let guard = self.hold(&inst.id)?;
        let (file, game_dir) = (self.instance_dir(inst).join(SEARCH_FILE), self.game_dir(inst));
        blocking(move || {
            let _guard = guard;
            let off = without.map(|ix| search.depending_on(ix)).unwrap_or_default();
            let problems = search.apply(&game_dir, |ix| !off.contains(&ix));
            let _ = fs::remove_file(file);
            Ok(problems)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use xcvoxel_core::ZipBuilder;

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    /// Mods called by their number that need others.
    fn search(needs: &[&[usize]]) -> CulpritSearch {
        let suspect = |(ix, needs): (usize, &&[usize])| Suspect {
            name: ix.to_string(),
            file: format!("{ix}.jar"),
            needs: needs.to_vec(),
        };
        CulpritSearch {
            suspects: needs.iter().enumerate().map(suspect).collect(),
            answers: Vec::new(),
        }
    }

    /// Mods that need no others.
    fn independent(count: usize) -> CulpritSearch {
        search(&vec![[].as_slice(); count])
    }

    /// Answer truthfully until the search is over. Returns what it found and the number of tests.
    fn run(mut search: CulpritSearch, culprits: &[usize]) -> (Vec<usize>, usize) {
        loop {
            match search.step() {
                CulpritStep::Found(found) => return (found, search.tests()),
                CulpritStep::Test { on, left } => {
                    for ix in &on {
                        let needs = &search.suspects[*ix].needs;
                        assert!(needs.iter().all(|need| on.contains(need)), "{ix} cannot start");
                    }
                    assert!(left > 0 && search.tests() < 40);
                    search = search.answered(culprits.iter().all(|culprit| on.contains(culprit)));
                }
            }
        }
    }

    #[test]
    fn a_single_culprit_is_found_quickly() {
        let mods = independent(109);
        let CulpritStep::Test { left, .. } = mods.step() else { panic!("nothing to test") };
        assert_eq!(left, 8);
        for culprit in 0..109 {
            let (found, tests) = run(mods.clone(), &[culprit]);
            assert_eq!(found, [culprit]);
            assert!(tests <= left, "{tests} tests for {culprit}");
        }
    }

    #[test]
    fn mods_that_only_fail_together_are_found() {
        let mods = independent(50);
        assert_eq!(run(mods.clone(), &[7, 31]).0, [31, 7]);
        assert_eq!(run(mods.clone(), &[0, 1, 49]).0, [49, 1, 0]);
        // The problem is there without any mod.
        assert!(run(mods, &[]).0.is_empty());
        assert_eq!(independent(0).step(), CulpritStep::Found(Vec::new()));
        assert_eq!(run(independent(1), &[0]), (vec![0], 1));
    }

    #[test]
    fn mods_are_never_on_without_what_they_need() {
        let mods = search(&[&[], &[0], &[], &[1, 2], &[], &[0], &[5]]);
        for culprit in 0..7 {
            assert_eq!(run(mods.clone(), &[culprit]).0, [culprit]);
        }
        assert_eq!(run(mods.clone(), &[4, 6]).0, [6, 4]);
        assert_eq!(mods.depending_on(1), [1, 3]);
        assert_eq!(mods.depending_on(0), [0, 1, 3, 5, 6]);
        // The last answer can be taken back.
        assert_eq!(mods.clone().answered(true).undone(), mods);
    }

    #[tokio::test]
    async fn files_are_switched_off_and_on_again() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        let mods = launcher.game_dir(&inst).join("mods");
        for (file, json) in [
            ("a.jar", r#"{"id": "a", "version": "1", "depends": {"part": "*", "minecraft": "*"}}"#),
            ("b.jar", r#"{"id": "b", "version": "1"}"#),
            ("z-lib.jar", r#"{"id": "lib", "version": "1", "provides": ["part"]}"#),
            ("off.jar.disabled", r#"{"id": "off", "version": "1"}"#),
        ] {
            let mut zip = ZipBuilder::create(&mods.join(file)).expect("create");
            zip.add_bytes("fabric.mod.json", json.as_bytes()).expect("add");
            zip.finish().expect("finish");
        }
        let files = || {
            let mut names: Vec<_> = fs::read_dir(&mods)
                .expect("mods")
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let before = files();

        let plan = launcher.plan_culprit_search(&inst).await.expect("plan");
        let names: Vec<_> = plan.suspects.iter().map(|suspect| suspect.file.as_str()).collect();
        assert_eq!(names, ["z-lib.jar", "a.jar", "b.jar"]);
        assert_eq!(files(), before);
        let search = launcher.go_on_with_culprit_search(&inst, plan).await.expect("start");
        assert_eq!(files(), ["a.jar.disabled", "b.jar.disabled", "off.jar.disabled", "z-lib.jar"]);
        assert_eq!(launcher.culprit_search(&inst), Some(search.clone()));

        // The library is to blame, and the mod that needs it has to go as well.
        let search = launcher.go_on_with_culprit_search(&inst, search.answered(true)).await;
        let search = search.expect("test").answered(false);
        let search = launcher.go_on_with_culprit_search(&inst, search).await.expect("found");
        assert_eq!(search.step(), CulpritStep::Found(vec![0]));
        assert_eq!(files(), before);
        launcher.end_culprit_search(&inst, search, Some(0)).await.expect("end");
        assert_eq!(files(), ["a.jar.disabled", "b.jar", "off.jar.disabled", "z-lib.jar.disabled"]);
        assert_eq!(launcher.culprit_search(&inst), None);
    }

    /// Two mods that are on, and one of them also off.
    fn two_mods(folder: &Path) {
        for file in ["a.jar", "b.jar", "b.jar.disabled"] {
            fs::write(folder.join(file), file).expect("mod");
        }
    }

    #[tokio::test]
    async fn files_that_are_there_twice_do_not_stop_a_search() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        let mods = launcher.game_dir(&inst).join("mods");
        two_mods(&mods);
        let read = |file: &str| fs::read_to_string(mods.join(file)).unwrap_or_default();
        let plan = launcher.plan_culprit_search(&inst).await.expect("plan");
        assert_eq!(plan.len(), 2);
        let search = launcher.go_on_with_culprit_search(&inst, plan).await.expect("start");
        assert!(mods.join("a.jar").is_file() && !mods.join("b.jar").exists());
        let problems = launcher.end_culprit_search(&inst, search, None).await.expect("end");
        assert!(problems.is_empty());
        assert_eq!([read("b.jar"), read("b.jar.disabled")], ["b.jar", "b.jar.disabled"]);
        assert_eq!(fs::read_dir(&mods).expect("mods").count(), 3);
    }

    #[tokio::test]
    async fn a_search_can_always_be_ended() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        let mods = launcher.game_dir(&inst).join("mods");
        two_mods(&mods);
        // There is no name left for the mod that is on.
        fs::write(mods.join("copy-of-b.jar.disabled"), "").expect("mod");
        let mut plan = launcher.plan_culprit_search(&inst).await.expect("plan");
        plan.suspects.reverse();
        let failed = launcher.go_on_with_culprit_search(&inst, plan.clone()).await;
        assert!(failed.is_ok(), "b is on in the first test");
        let failed = launcher.go_on_with_culprit_search(&inst, plan.clone().answered(true)).await;
        assert!(failed.is_err_and(|err| err.to_string().contains('b')));
        assert_eq!(launcher.culprit_search(&inst), Some(plan.clone()), "can be tried again");
        let problems = launcher.end_culprit_search(&inst, plan, Some(0)).await.expect("end");
        assert_eq!(problems.len(), 1);
        assert_eq!(launcher.culprit_search(&inst), None);
        assert!(mods.join("a.jar").is_file(), "the others are on again");
    }

    #[tokio::test]
    async fn mods_stay_as_they_are_during_a_search() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        let mods = launcher.game_dir(&inst).join("mods");
        fs::write(mods.join("a.jar"), "").expect("mod");
        let items = launcher.scan_content(&inst, ContentKind::Mod);
        let plan = launcher.plan_culprit_search(&inst).await.expect("plan");
        let search = launcher.go_on_with_culprit_search(&inst, plan).await.expect("start");
        let refused = launcher.switch_content(&inst, items.clone(), false).await;
        assert!(matches!(refused, Err(AppError::Searching)));
        launcher.end_culprit_search(&inst, search, None).await.expect("end");
        launcher.switch_content(&inst, items, false).await.expect("free again");
    }
}
