//! Works out from a log and the reports about a crash what went wrong, and which mods may have
//! caused it.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use xcvoxel_core::{InstanceRecord, unix_now};
use xcvoxel_instance::{
    ContentItem, ContentKind, DependencyKind, LogFile, ModClasses, TrackedFile,
};
use xcvoxel_launch::{
    CrashHint, CrashKind, Exception, Frame, MessageGroup, find_causes, group_messages,
    last_exception, read_crash_report,
};

use crate::error::{AppResult, blocking};
use crate::instances::write_json;
use crate::launcher::Launcher;

/// The mods the last game without a crash ran with.
pub(crate) const GOOD_MODS_FILE: &str = ".index/last-good.json";
/// Shorter games say nothing about whether the mods work.
const GOOD_AFTER_SECS: i64 = 60;
const MAX_SUSPECTS: usize = 6;
/// Java's report is written a moment after the last line of the log.
const REPORT_DELAY_SECS: i64 = 120;

/// What there is to look at.
#[derive(Debug, Clone, Default)]
pub struct LogToRead {
    pub lines: Vec<String>,
    /// Where the lines are from. `None` for the game that was started last.
    pub file: Option<LogFile>,
    /// How that game ended, and when it was started.
    pub exit_code: Option<i32>,
    pub started_at: Option<i64>,
    pub crashed: bool,
}

/// What a log is about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diagnosis {
    pub crashed: bool,
    /// Likely causes of the crash, the best first.
    pub causes: Vec<CrashHint>,
    /// What the game was doing, in its own words.
    pub activity: Option<String>,
    /// The exception and what led to it, which is last.
    pub chain: Vec<Exception>,
    /// The calls that were going on when it started, and the mods they belong to.
    pub calls: Vec<(String, Option<String>)>,
    /// Mods that may have caused it, the most likely first.
    pub suspects: Vec<Suspect>,
    /// What is different since the last game that did not crash.
    pub changes: Vec<ModChange>,
    /// Warnings and errors, each with the mod it is about.
    pub messages: Vec<(MessageGroup, Option<String>)>,
    pub facts: Vec<(Fact, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suspect {
    pub id: String,
    pub name: String,
    /// The mod itself, if it is installed.
    pub item: Option<ContentItem>,
    /// Name of the version that was there before the last update.
    pub previous: Option<String>,
    /// Almost certainly the one.
    pub is_likely: bool,
    pub reasons: Vec<Reason>,
}

/// Why a mod is suspected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// The game or its loader says so.
    Named,
    /// Its changes to the game did not work.
    Mixin,
    /// It was running when it happened.
    Running,
    /// It changed the part of the game that was running.
    Involved,
    /// It is not made for something that is installed.
    DoesNotFit,
    Changed(Change),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Added,
    Removed,
    Updated { from: String, to: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModChange {
    pub id: String,
    pub name: String,
    pub change: Change,
}

/// Something about the computer or the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    Minecraft,
    Loader,
    Mods,
    Java,
    Memory,
    Graphics,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct GoodMod {
    id: String,
    name: String,
    version: String,
}

#[derive(Serialize, Deserialize)]
struct GoodMods {
    played_at: i64,
    mods: Vec<GoodMod>,
}

/// Part of every game, or of every report.
const NOT_TO_BLAME: [&str; 6] =
    ["minecraft", "java", "fabricloader", "forge", "neoforge", "notenoughcrashes"];

macro_rules! pattern {
    ($name:ident, $regex:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($regex).expect("valid regex"));
    };
}

pattern!(REPORT_NAME, r"crash-\d{4}-\d\d-\d\d_\d\d\.\d\d\.\d\d-[a-z]+\.txt");
pattern!(MIXIN_CONFIG, r"([\w\-.]*mixins?[\w\-.]*\.json)");
pattern!(FROM_MOD, r"(?:from|for|Mod) (?:mod )?'?([a-z][a-z0-9_\-]*[a-z0-9_])'?");
pattern!(CLASS_NAME, r"(?:[a-z_][\w$]*[./]){2,}[A-Z][\w$]*");
pattern!(NAMESPACE, r"\b([a-z][a-z0-9_\-]*):[a-z0-9_/.\-]+");
pattern!(MOD_IN_ADVICE, r"mod '[^']+' \(([a-z][a-z0-9_\-]*)\)");
pattern!(FILE_IN_ADVICE, r" \((?:[A-Z]:\\|/)[^)]*\)");
pattern!(JAVA_VERSION, r"\d+[\d._]*");
pattern!(LOADER_LINE, r"Loading Minecraft (\S+) with (.+?) Loader (\S+)");

fn id_of(item: &ContentItem) -> &str {
    item.meta.as_ref().map_or_else(|| item.stem(), |meta| &meta.id)
}

/// Mods that are on, as far as they matter for comparing two games.
fn current_mods(mods: &[ContentItem]) -> Vec<GoodMod> {
    let enabled = mods.iter().filter(|item| item.enabled);
    let entry = |item: &ContentItem| GoodMod {
        id: id_of(item).to_string(),
        name: item.title().to_string(),
        version: item.version().unwrap_or_default().to_string(),
    };
    enabled.map(entry).collect()
}

fn changes(before: &[GoodMod], now: &[GoodMod]) -> Vec<ModChange> {
    let find = |list: &'_ [GoodMod], id: &str| list.iter().find(|one| one.id == id).cloned();
    let change =
        |one: &GoodMod, change| ModChange { id: one.id.clone(), name: one.name.clone(), change };
    let new = now.iter().filter_map(|one| match find(before, &one.id) {
        None => Some(change(one, Change::Added)),
        Some(old) if old.version != one.version => {
            Some(change(one, Change::Updated { from: old.version, to: one.version.clone() }))
        }
        Some(_) => None,
    });
    let gone = before.iter().filter(|old| find(now, &old.id).is_none());
    new.chain(gone.map(|old| change(old, Change::Removed))).collect()
}

/// Knows the installed mods and adds up what speaks against each of them.
struct Investigation {
    mods: Vec<ContentItem>,
    /// Names of the mods in the report by id, of which some may be gone by now.
    names: HashMap<String, String>,
    classes: ModClasses,
    /// Id, reasons and how much they weigh.
    found: Vec<(String, Vec<Reason>, u32)>,
}

impl Investigation {
    fn installed(&self, id: &str) -> Option<&ContentItem> {
        let is_it = |item: &&ContentItem| {
            let meta = item.meta.as_ref();
            id_of(item) == id || meta.is_some_and(|meta| meta.provides.iter().any(|one| one == id))
        };
        // Many mods consist of several small ones.
        let contains = |item: &&ContentItem| {
            item.meta.as_ref().is_some_and(|meta| meta.embedded.iter().any(|(one, _)| one == id))
        };
        self.mods.iter().find(is_it).or_else(|| self.mods.iter().find(contains))
    }

    /// Id of the mod with a class.
    fn owner(&self, class: &str) -> Option<String> {
        Some(id_of(self.mods.get(self.classes.owner(class)?)?).to_string())
    }

    fn suspect(&mut self, id: &str, reason: Reason, weight: u32) {
        let id = self.installed(id).map_or(id, id_of).to_string();
        if NOT_TO_BLAME.contains(&id.as_str()) {
            return;
        }
        let place = self.found.iter().position(|(known, ..)| *known == id).unwrap_or_else(|| {
            self.found.push((id, Vec::new(), 0));
            self.found.len() - 1
        });
        let (_, reasons, sum) = &mut self.found[place];
        // The same thing said twice does not make it more likely.
        if !reasons.contains(&reason) {
            reasons.push(reason);
            *sum += weight;
        }
    }

    /// The mod whose code a call runs.
    fn mod_of(&self, frame: &Frame) -> Option<String> {
        frame.mixin_of.clone().or_else(|| self.owner(&frame.class)).or_else(|| frame.mod_id.clone())
    }

    /// Mods that were running, the first one being the most suspicious.
    fn look_at_calls(&mut self, chain: &[Exception]) {
        const WEIGHTS: [u32; 3] = [8, 4, 2];
        let mut seen: Vec<String> = Vec::new();
        for error in chain.iter().rev() {
            for frame in &error.frames {
                let Some(id) = self.mod_of(frame) else { continue };
                if seen.contains(&id) {
                    continue;
                }
                let weight = WEIGHTS.get(seen.len()).copied().unwrap_or(1);
                let reason = match frame.mixin_of {
                    Some(_) => Reason::Involved,
                    None => Reason::Running,
                };
                // Mods many others build on are part of almost every trace.
                let weight = if self.is_library(&id) { 1 } else { weight };
                self.suspect(&id, reason, weight);
                seen.push(id);
            }
        }
    }

    /// The first calls of the exception that started it all, without those of Java itself.
    fn calls(&self, chain: &[Exception]) -> Vec<(String, Option<String>)> {
        const MAX_CALLS: usize = 8;
        let frames = chain.last().into_iter().flat_map(|error| &error.frames);
        let own = frames.filter(|frame| {
            !["java.", "jdk.", "sun."].iter().any(|start| frame.class.starts_with(start))
        });
        let call = |frame: &Frame| {
            let place = if frame.place.is_empty() { "" } else { &frame.place };
            let text = format!("{}.{} ({place})", frame.class, frame.method);
            let owner = self.mod_of(frame).map(|id| self.name(&id));
            (text.trim_end_matches(" ()").to_string(), owner)
        };
        own.take(MAX_CALLS).map(call).collect()
    }

    fn is_library(&self, id: &str) -> bool {
        const MANY: usize = 5;
        let ids: BTreeSet<&str> = match self.installed(id).and_then(|item| item.meta.as_ref()) {
            Some(meta) => {
                let inside = meta.embedded.iter().map(|(id, _)| id.as_str());
                meta.provides
                    .iter()
                    .map(String::as_str)
                    .chain([meta.id.as_str()])
                    .chain(inside)
                    .collect()
            }
            None => return id.starts_with("fabric-"),
        };
        let needs_it = |item: &&ContentItem| {
            let needs = item.meta.iter().flat_map(|meta| &meta.dependencies);
            let mut required = needs.filter(|dep| dep.kind == DependencyKind::Required);
            required.any(|dep| ids.contains(dep.id.as_str()))
        };
        self.mods.iter().filter(needs_it).count() >= MANY
    }

    /// Give causes the names of mods, and suspect those that are named.
    fn look_at_causes(&mut self, causes: &mut Vec<CrashHint>, chain: &[Exception]) {
        let named = causes.iter().find_map(|cause| match &cause.kind {
            CrashKind::ModCrashed { name } => Some(name.clone()),
            _ => None,
        });
        for (ix, cause) in causes.iter_mut().enumerate() {
            // Whatever is listed later is less certain.
            let weight = if ix == 0 { 20 } else { 6 };
            match &mut cause.kind {
                CrashKind::MixinFailed { mod_id } => {
                    let config = MIXIN_CONFIG.captures(&cause.evidence);
                    let owner = config.and_then(|found| self.classes.owner_of_mixins(&found[1]));
                    if let Some(item) = owner.and_then(|ix| self.mods.get(ix)) {
                        *mod_id = id_of(item).to_string();
                    }
                    let id = mod_id.clone();
                    self.suspect(&id, Reason::Mixin, weight);
                    *mod_id = self.name(&id);
                }
                CrashKind::ModCrashed { name } => {
                    let id = name.clone();
                    self.suspect(&id, Reason::Named, weight.min(10));
                    *name = self.name(&id);
                }
                CrashKind::WrongVersion { class, used_by, part_of } => {
                    let part = self.owner(class);
                    let mut frames = chain.iter().rev().flat_map(|error| &error.frames);
                    let user = frames.find_map(|frame| {
                        self.mod_of(frame).filter(|id| !NOT_TO_BLAME.contains(&id.as_str()))
                    });
                    let user = user.or_else(|| named.clone()).or_else(|| part.clone());
                    if let Some(id) = &user {
                        self.suspect(id, Reason::DoesNotFit, weight);
                    }
                    *used_by = user.map(|id| self.name(&id));
                    *part_of = match class.starts_with("net.minecraft.")
                        || class.starts_with("com.mojang.")
                    {
                        true => Some("Minecraft".to_string()),
                        false => part.map(|id| self.name(&id)),
                    };
                }
                CrashKind::IncompatibleMods { advice } => {
                    for (place, line) in advice.iter_mut().enumerate() {
                        if let Some(found) = MOD_IN_ADVICE.captures(line) {
                            let weight = 12_u32.saturating_sub(place as u32);
                            self.suspect(&found[1], Reason::DoesNotFit, weight);
                        }
                        // The file is one click away anyway.
                        *line = FILE_IN_ADVICE.replace(line, "").into_owned();
                    }
                }
                CrashKind::DuplicateMod { id } => {
                    let id = id.clone();
                    self.suspect(&id, Reason::Named, weight);
                }
                _ => {}
            }
        }
        // That a mod crashed says nothing new after a cause with its name.
        let told = causes.first().and_then(|cause| match &cause.kind {
            CrashKind::WrongVersion { used_by, .. } => used_by.clone(),
            CrashKind::MixinFailed { mod_id } => Some(mod_id.clone()),
            _ => None,
        });
        causes.retain(|cause| match &cause.kind {
            CrashKind::ModCrashed { name } => Some(name) != told.as_ref(),
            _ => true,
        });
    }

    fn name(&self, id: &str) -> String {
        let installed = self.installed(id).map(ContentItem::title);
        installed.or_else(|| self.names.get(id).map(String::as_str)).unwrap_or(id).to_string()
    }

    /// The mod a message is about: its writer, or something it mentions.
    fn mod_of_message(&self, message: &MessageGroup) -> Option<String> {
        let known = |id: &str| self.installed(id).map(|item| item.title().to_string());
        let logger = message
            .logger
            .as_deref()
            .and_then(|name| known(&name.to_lowercase()).or_else(|| known(&self.owner(name)?)));
        let from = FROM_MOD.captures_iter(&message.text).find_map(|found| known(&found[1]));
        let config = || {
            let config = MIXIN_CONFIG.captures(&message.text)?;
            let owner = self.classes.owner_of_mixins(&config[1])?;
            Some(self.mods.get(owner)?.title().to_string())
        };
        let class = |text: &str| {
            CLASS_NAME
                .find_iter(text)
                .find_map(|class| known(&self.owner(&class.as_str().replace('/', "."))?))
        };
        let calls = || {
            let mut frames = message.details.iter().filter_map(|line| Frame::parse(line));
            frames.find_map(|frame| known(&self.mod_of(&frame)?))
        };
        let namespace =
            || NAMESPACE.captures_iter(&message.text).find_map(|found| known(&found[1]));
        from.or_else(config)
            .or_else(|| class(&message.text))
            .or(logger)
            .or_else(calls)
            .or_else(namespace)
    }

    /// `cause` is the most likely one of the crash. If it has nothing to do with mods, those
    /// that were only running are left out.
    fn suspects(mut self, cause: Option<&CrashHint>, previous: &[TrackedFile]) -> Vec<Suspect> {
        if cause.is_some_and(|cause| !cause.may_be_a_mod()) {
            self.found.retain(|(_, reasons, _)| {
                reasons.iter().any(|reason| !matches!(reason, Reason::Running | Reason::Involved))
            });
        }
        self.found.sort_by_key(|(_, _, weight)| Reverse(*weight));
        let found = std::mem::take(&mut self.found);
        let second = found.get(1).map_or(0, |(_, _, weight)| *weight);
        let suspects = found.into_iter().take(MAX_SUSPECTS).enumerate();
        suspects
            .map(|(ix, (id, reasons, weight))| {
                let item = self.installed(&id).cloned();
                let tracked = item.as_ref().and_then(|item| item.tracked.as_ref());
                let mut kept = previous.iter();
                let kept = tracked.and_then(|now| kept.find(|old| old.is_same_project(now)));
                Suspect {
                    name: self.name(&id),
                    previous: kept.map(|old| old.version_name.clone()),
                    item,
                    is_likely: ix == 0 && weight >= 10 && weight > second,
                    reasons,
                    id,
                }
            })
            .collect()
    }
}

/// Names of the mods a report lists, by their ids.
fn mods_of_report(report: &str) -> HashMap<String, String> {
    let entry = |line: &str| {
        // Forge: `create-6.0.1.jar |Create |create |6.0.1 |DONE`
        let columns: Vec<&str> = line.split('|').map(str::trim).collect();
        if let [_, name, id, _, ..] = columns[..] {
            return Some((id.to_string(), name.to_string()));
        }
        // Fabric: `sodium: Sodium 0.6.5+mc1.21.1`
        let (id, rest) = line.strip_prefix("\t\t")?.trim_start().split_once(": ")?;
        let (name, _) = rest.rsplit_once(' ')?;
        Some((id.to_string(), name.to_string()))
    };
    let is_start = |line: &&str| !line.contains("Fabric Mods:") && !line.contains("Mod List:");
    report
        .lines()
        .skip_while(is_start)
        .skip(1)
        .map_while(|line| {
            entry(line).map(Some).or_else(|| line.starts_with("\t\t").then_some(None))
        })
        .flatten()
        .collect()
}

/// What the log and the report say about the game and the computer.
fn facts(lines: &[String], report: &str, mods: usize) -> Vec<(Fact, String)> {
    let field = |name: &str| {
        let line = report.lines().find_map(|line| line.trim().strip_prefix(name))?;
        let value = line.trim_start_matches([':', ' ']).trim();
        (!value.is_empty()).then(|| value.to_string())
    };
    let in_log = |start: &str| {
        let line = lines.iter().find(|line| line.contains(start))?;
        Some(line.split_once(start)?.1.trim().to_string())
    };
    let loader = lines.iter().find_map(|line| LOADER_LINE.captures(line));
    let minecraft = loader.as_ref().map(|found| found[1].to_string());
    let loader = loader.map(|found| format!("{} {}", &found[2], &found[3]));
    let graphics =
        field("Graphics card #0 name").map(|name| match field("Graphics card #0 versionInfo") {
            Some(driver) => format!("{name} ({driver})"),
            None => name,
        });
    let memory = field("Memory: ").and_then(|text| {
        // `186646528 bytes (178 MiB) / 2147483648 bytes (2048 MiB) up to 8589934592 bytes (8192 MiB)`
        let sizes: Vec<&str> =
            text.split('(').skip(1).filter_map(|part| part.split(')').next()).collect();
        let [free, now, max] = sizes.as_slice() else { return None };
        Some(format!("{free} / {now} / {max}"))
    });
    let java = field("# JRE version:").and_then(|text| {
        let (_, build) = text.rsplit_once("(build ")?;
        Some(JAVA_VERSION.find(build)?.as_str().to_string())
    });
    let system = field("Operating System").or_else(|| {
        let host = field("Host")?;
        Some(host.split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ","))
    });
    let facts = [
        (Fact::Minecraft, field("Minecraft Version").or(minecraft)),
        (Fact::Loader, loader),
        (Fact::Mods, (mods > 0).then(|| mods.to_string())),
        (Fact::Java, java.or_else(|| field("Java Version"))),
        (Fact::Memory, memory),
        (Fact::Graphics, graphics.or_else(|| in_log("Using graphics device: "))),
        (Fact::System, system),
    ];
    facts.into_iter().filter_map(|(fact, value)| Some((fact, value?))).collect()
}

/// Whether a log ends in a crash, for those of which nothing else is known.
fn looks_crashed(lines: &[String]) -> bool {
    let has = |part: &str| lines.iter().rev().take(400).any(|line| line.contains(part));
    let ends = [
        "Incompatible mods found!",
        "Minecraft has crashed!",
        "---- Minecraft Crash Report ----",
        "A fatal error has been detected by the Java Runtime",
    ];
    ends.iter().any(|part| has(part))
}

impl Launcher {
    /// Find out what a log says about problems of an instance.
    pub async fn diagnose(&self, inst: &InstanceRecord, log: LogToRead) -> AppResult<Diagnosis> {
        let (launcher, inst) = (self.clone(), inst.clone());
        blocking(move || Ok(launcher.look_at_log(&inst, log))).await
    }

    fn look_at_log(&self, inst: &InstanceRecord, log: LogToRead) -> Diagnosis {
        let (game_dir, index) = (self.game_dir(inst), self.instance_dir(inst).join(GOOD_MODS_FILE));
        let LogToRead { mut lines, file, exit_code, started_at, crashed } = log;
        let report = match &file {
            Some(file) if file.crash_report => Some(std::mem::take(&mut lines).join("\n")),
            Some(file) => report_of(&lines, file, &game_dir),
            None if crashed => read_crash_report(&game_dir, started_at.unwrap_or(i64::MAX)),
            None => None,
        };
        let crashed = crashed || report.is_some() || (file.is_some() && looks_crashed(&lines));
        let (report, exit_code) = (report.unwrap_or_default(), exit_code.filter(|_| crashed));

        let mut mods = self.scan_content(inst, ContentKind::Mod);
        let now = current_mods(&mods);
        // Those that are off may have been on. Of two versions, the one that is on counts.
        mods.retain(|item| item.enabled || now.iter().all(|one| one.id != id_of(item)));
        let files: Vec<_> = mods.iter().map(|item| item.path.clone()).collect();
        let mut search = Investigation {
            mods,
            names: mods_of_report(&report),
            classes: ModClasses::read(&files),
            found: Vec::new(),
        };
        let report_text = (!report.is_empty()).then_some(report.as_str());

        let mut diagnosis = Diagnosis { crashed, ..Diagnosis::default() };
        if crashed {
            let trace = last_exception(&lines, report_text);
            diagnosis.causes = find_causes(exit_code, &lines, report_text);
            search.look_at_causes(&mut diagnosis.causes, &trace.chain);
            search.look_at_calls(&trace.chain);
            diagnosis.calls = search.calls(&trace.chain);
            diagnosis.chain = trace.chain;
            let activity = report.lines().find_map(|line| line.strip_prefix("Description: "));
            diagnosis.activity = activity.map(str::to_string);
            // Changes explain a crash that is newer than them.
            let good = fs::read(index).ok().and_then(|raw| serde_json::from_slice(&raw).ok());
            let happened_at = file.as_ref().map_or_else(unix_now, |file| file.modified);
            if let Some(good) = good.filter(|good: &GoodMods| happened_at >= good.played_at) {
                diagnosis.changes = changes(&good.mods, &now);
                for one in &diagnosis.changes {
                    search.suspect(&one.id, Reason::Changed(one.change.clone()), 3);
                }
            }
        }
        let messages = group_messages(lines.iter().map(String::as_str)).into_iter();
        diagnosis.messages = messages
            .map(|message| {
                // Harmless ones are often about many mods.
                let owner =
                    if message.is_harmless { None } else { search.mod_of_message(&message) };
                (message, owner)
            })
            .collect();
        diagnosis.facts = facts(&lines, &report, now.len());
        let previous = self.previous_versions(inst, ContentKind::Mod);
        diagnosis.suspects = search.suspects(diagnosis.causes.first(), &previous);
        diagnosis
    }

    /// Remember the mods of a game that ended without a crash, to see later what is different.
    /// Call it on a worker thread.
    pub(crate) fn remember_good_mods(&self, inst: &InstanceRecord, seconds: i64) {
        // Only a part of the mods is on during a search, which says nothing about the others.
        if seconds < GOOD_AFTER_SECS || self.culprit_search(inst).is_some() {
            return;
        }
        let mods = current_mods(&self.scan_content(inst, ContentKind::Mod));
        let file = self.instance_dir(inst).join(GOOD_MODS_FILE);
        if mods.is_empty() {
            let _ = fs::remove_file(file);
        } else if let Err(err) = write_json(&file, &GoodMods { played_at: unix_now(), mods }) {
            tracing::warn!(%err, "could not remember the mods of a good game");
        }
    }
}

/// The report that belongs to a log: the one it mentions, or one that was written at its end.
fn report_of(lines: &[String], file: &LogFile, game_dir: &Path) -> Option<String> {
    let named = lines.iter().rev().take(400).find_map(|line| REPORT_NAME.find(line));
    if let Some(name) = named {
        let raw = fs::read(game_dir.join("crash-reports").join(name.as_str())).ok()?;
        return Some(String::from_utf8_lossy(&raw).into_owned());
    }
    // Older logs are packed when the next game starts, so nobody knows when they ended.
    if file.name.ends_with(".gz") {
        return None;
    }
    let reports = xcvoxel_instance::logs::list_logs(game_dir).into_iter();
    let mut near = reports.filter(|report| {
        let delay = report.modified - file.modified;
        report.crash_report && (-5..=REPORT_DELAY_SECS).contains(&delay)
    });
    xcvoxel_instance::logs::read_log(&near.next()?.path).ok()
}

#[cfg(test)]
mod tests {
    use xcvoxel_core::ZipBuilder;
    use xcvoxel_instance::content::set_enabled;

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    fn add_mod(launcher: &Launcher, inst: &InstanceRecord, id: &str, version: &str) {
        let path = launcher.game_dir(inst).join("mods").join(format!("{id}.jar"));
        let mut zip = ZipBuilder::create(&path).expect("create");
        let name = id.to_uppercase();
        let json = format!(r#"{{"id": "{id}", "name": "{name}", "version": "{version}"}}"#);
        zip.add_bytes("fabric.mod.json", json.as_bytes()).expect("add");
        zip.add_bytes(&format!("org/{id}/Main.class"), b"x").expect("add");
        zip.add_bytes(&format!("{id}.mixins.json"), b"{}").expect("add");
        zip.finish().expect("finish");
    }

    fn report(trace: &str) -> LogToRead {
        let text = format!(
            "---- Minecraft Crash Report ----\nDescription: Rendering screen\n\n{trace}\n\n\nA detailed walkthrough of the error\n\tMinecraft Version: 26.4\n\tJava Version: 25.0.1, Microsoft\n\tFabric Mods: \n\t\tgone: Gone Mod 1.0\n"
        );
        let name = "crash-2026-12-08_19.40.24-client.txt";
        LogToRead {
            lines: text.lines().map(str::to_string).collect(),
            file: Some(LogFile {
                path: name.into(),
                name: name.into(),
                modified: unix_now() + 5,
                crash_report: true,
            }),
            ..LogToRead::default()
        }
    }

    #[tokio::test]
    async fn the_mod_behind_a_crash_is_found() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        for id in ["options", "sodium", "other", "notenoughcrashes"] {
            add_mod(&launcher, &inst, id, "1");
        }
        let look = async |log| launcher.diagnose(&inst, log).await.expect("diagnosis");

        let found = look(report(
            "java.lang.NoSuchMethodError: 'boolean org.sodium.Option.show()'\n\tat knot//org.options.Main.draw(Main.java:5)\n\tat net.minecraft.Game.handler$abc123$other$onDraw(Game.java:1)",
        ))
        .await;
        let CrashKind::WrongVersion { used_by, part_of, .. } = &found.causes[0].kind else {
            panic!("{:?}", found.causes)
        };
        assert_eq!((used_by.as_deref(), part_of.as_deref()), (Some("OPTIONS"), Some("SODIUM")));
        let first = &found.suspects[0];
        assert_eq!((first.name.as_str(), first.is_likely), ("OPTIONS", true));
        assert_eq!(first.reasons, [Reason::DoesNotFit, Reason::Running]);
        assert_eq!(found.suspects[1].reasons, [Reason::Involved]);
        assert_eq!(
            found.calls[0],
            ("org.options.Main.draw (Main.java:5)".into(), Some("OPTIONS".into()))
        );
        assert_eq!(found.activity.as_deref(), Some("Rendering screen"));
        assert!(found.facts.contains(&(Fact::Java, "25.0.1, Microsoft".into())));

        // A mod that is not installed any more still has its name.
        let found = look(report(
            "java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'gone' at 'x.Y'!\n\tat a.B.c(D.java:1)",
        ))
        .await;
        assert_eq!(found.causes[0].kind, CrashKind::ModCrashed { name: "Gone Mod".into() });
        assert_eq!((found.suspects[0].id.as_str(), &found.suspects[0].item), ("gone", &None));

        // Something of a mod is missing, and another one only passes that on.
        let found = look(report(
            "java.lang.RuntimeException: Could not execute entrypoint stage 'main' due to errors, provided by 'other' at 'org.other.Start'!\n\tat knot//org.notenoughcrashes.Main.start(Main.java:5)\nCaused by: java.lang.ClassNotFoundException: org.other.Start\n\tat net.fabricmc.Loader.load(Loader.java:1)",
        ))
        .await;
        let CrashKind::WrongVersion { used_by, part_of, .. } = &found.causes[0].kind else {
            panic!("{:?}", found.causes)
        };
        assert_eq!((used_by.as_deref(), part_of.as_deref()), (Some("OTHER"), Some("OTHER")));
        assert!(found.causes.len() == 1 && found.suspects.len() == 1);

        // Nobody blames mods for the graphics driver.
        let found = look(report(
            "com.example.GpuException: VK_ERROR_DEVICE_LOST\n\tat knot//org.other.Main.draw(Main.java:5)",
        ))
        .await;
        assert_eq!(found.causes[0].kind, CrashKind::VulkanDriver);
        assert!(found.suspects.is_empty());
    }

    #[tokio::test]
    async fn changes_since_the_last_good_game_are_suspicious() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        for id in ["same", "old", "off"] {
            add_mod(&launcher, &inst, id, "1");
        }
        launcher.remember_good_mods(&inst, 5);
        assert!(!launcher.instance_dir(&inst).join(GOOD_MODS_FILE).exists());
        launcher.remember_good_mods(&inst, 500);

        add_mod(&launcher, &inst, "old", "2");
        add_mod(&launcher, &inst, "new", "1");
        set_enabled(&launcher.game_dir(&inst).join("mods/off.jar"), false).expect("off");
        let crash = "java.lang.Error: Boom\n\tat net.minecraft.Game.run(Game.java:1)";
        let found = launcher.diagnose(&inst, report(crash)).await.expect("diagnosis");
        let changes: Vec<_> =
            found.changes.iter().map(|one| (one.id.as_str(), one.change.clone())).collect();
        let update = Change::Updated { from: "1".into(), to: "2".into() };
        assert_eq!(changes, [("new", Change::Added), ("old", update), ("off", Change::Removed)]);
        assert!(found.suspects.len() == 3 && found.suspects.iter().all(|one| one.item.is_some()));
        assert!(!found.suspects[0].is_likely);

        // They say nothing about a crash from before.
        let mut log = report(crash);
        log.file.as_mut().expect("file").modified = unix_now() - 5000;
        let found = launcher.diagnose(&inst, log).await.expect("diagnosis");
        assert!(found.changes.is_empty());
    }

    #[tokio::test]
    async fn messages_of_a_log_lead_to_their_mods() {
        let (_tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("A")).expect("create");
        for id in ["chat", "maps", "sky"] {
            add_mod(&launcher, &inst, id, "1");
        }
        let log = "[1:00] [main/INFO]: Loading Minecraft 26.4 with Fabric Loader 0.20.1
[1:00] [main/WARN]: Broken setting in maps.mixins.json:Foo
[1:01] [main/WARN] (chat) No connection
[1:02] [main/ERROR]: Bad texture sky:block/cloud
[1:03] [main/ERROR]: Failed
java.lang.Error: x
\tat org.chat.Main.a(Main.java:1)
[1:04] [main/INFO]: Stopping!";
        let lines = log.lines().map(str::to_string).collect();
        let log = LogToRead { lines, ..LogToRead::default() };
        let found = launcher.diagnose(&inst, log).await.expect("diagnosis");
        assert!(!found.crashed && found.causes.is_empty() && found.suspects.is_empty());
        let owners: Vec<_> =
            found.messages.iter().map(|(one, owner)| (one.line, owner.as_deref())).collect();
        let expected = [(3, Some("SKY")), (4, Some("CHAT")), (1, Some("MAPS")), (2, Some("CHAT"))];
        assert_eq!(owners, expected);
        assert_eq!(found.facts[1], (Fact::Loader, "Fabric 0.20.1".into()));
    }
}
