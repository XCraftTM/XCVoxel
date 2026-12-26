use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OsKind {
    Windows,
    Osx,
    Linux,
}

impl OsKind {
    pub fn current() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "macos")]
        {
            Self::Osx
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            Self::Linux
        }
    }

    pub fn mojang_name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Osx => "osx",
            Self::Linux => "linux",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchKind {
    X86,
    X64,
    Arm64,
}

impl ArchKind {
    pub fn current() -> Self {
        match std::env::consts::ARCH {
            "x86" => Self::X86,
            "aarch64" => Self::Arm64,
            _ => Self::X64,
        }
    }

    /// The name Rust uses.
    pub fn name(self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X64 => "x86_64",
            Self::Arm64 => "aarch64",
        }
    }

    pub fn bits_str(self) -> &'static str {
        match self {
            Self::X86 => "32",
            Self::X64 | Self::Arm64 => "64",
        }
    }

    pub fn mojang_name(self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X64 => "x86_64",
            Self::Arm64 => "arm64",
        }
    }

    pub fn matches_mojang(self, raw: &str) -> bool {
        match raw.to_ascii_lowercase().as_str() {
            "x86" | "i386" | "i686" => self == Self::X86,
            "x64" | "x86_64" | "amd64" => self == Self::X64,
            "arm64" | "aarch64" => self == Self::Arm64,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleAction {
    Allow,
    Disallow,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct OsRule {
    pub name: Option<String>,
    pub arch: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Rule {
    pub action: RuleAction,
    pub os: Option<OsRule>,
    #[serde(default)]
    pub features: HashMap<String, bool>,
}

/// Evaluation environment for Mojang `rules` arrays on libraries and JVM/game arguments.
#[derive(Debug, Clone)]
pub struct RuleContext {
    pub os: OsKind,
    pub arch: ArchKind,
    pub os_version: String,
    pub features: HashMap<String, bool>,
}

impl RuleContext {
    pub fn current() -> Self {
        let os = OsKind::current();
        let os_version = match os {
            // Windows 10 and Windows 11 both report NT major version 10.0 for Mojang's `^10\.` rule.
            OsKind::Windows => "10.0".to_string(),
            OsKind::Osx => "14.0".to_string(),
            OsKind::Linux => "6.0".to_string(),
        };

        Self { os, arch: ArchKind::current(), os_version, features: HashMap::new() }
    }

    pub fn with_feature(mut self, key: impl Into<String>, enabled: bool) -> Self {
        self.features.insert(key.into(), enabled);
        self
    }
}

/// Evaluate a Mojang `rules` list against `ctx`.
///
/// An empty rule list always evaluates to `true`. Otherwise, rules are evaluated in order
/// starting from `false`; each matching rule overwrites the decision with its `action`.
pub fn rules_match(rules: &[Rule], ctx: &RuleContext) -> bool {
    if rules.is_empty() {
        return true;
    }

    let mut allowed = false;
    for rule in rules {
        if single_rule_matches(rule, ctx) {
            allowed = rule.action == RuleAction::Allow;
        }
    }
    allowed
}

fn single_rule_matches(rule: &Rule, ctx: &RuleContext) -> bool {
    if let Some(os_rule) = &rule.os {
        if let Some(name) = &os_rule.name
            && !os_name_matches(name, ctx)
        {
            return false;
        }
        if let Some(arch) = &os_rule.arch
            && !ctx.arch.matches_mojang(arch)
        {
            return false;
        }
        if let Some(pattern) = &os_rule.version
            && !version_pattern_matches(pattern, &ctx.os_version)
        {
            return false;
        }
    }

    for (feat, expected) in &rule.features {
        let actual = ctx.features.get(feat).copied().unwrap_or(false);
        if actual != *expected {
            return false;
        }
    }

    true
}

/// Match `windows`, or the more exact `windows-arm64` used by Prism-style components.
fn os_name_matches(name: &str, ctx: &RuleContext) -> bool {
    match name.split_once('-') {
        Some((os, arch)) => {
            os.eq_ignore_ascii_case(ctx.os.mojang_name()) && ctx.arch.matches_mojang(arch)
        }
        None => name.eq_ignore_ascii_case(ctx.os.mojang_name()),
    }
}

/// Minimal regex-compatible matcher for Mojang OS version rules such as `^10\.`.
fn version_pattern_matches(pattern: &str, actual: &str) -> bool {
    let unescaped = pattern.replace(r"\.", ".");
    if let Some(prefix) = unescaped.strip_prefix('^') {
        let trimmed = prefix.trim_end_matches('$');
        if prefix.ends_with('$') { actual == trimmed } else { actual.starts_with(trimmed) }
    } else {
        actual.contains(&unescaped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_os_and_feature_rules_accurately() {
        let win_ctx = RuleContext {
            os: OsKind::Windows,
            arch: ArchKind::X64,
            os_version: "10.0".into(),
            features: HashMap::from([("has_custom_resolution".into(), true)]),
        };
        let mac_ctx = RuleContext {
            os: OsKind::Osx,
            arch: ArchKind::Arm64,
            os_version: "15.0".into(),
            features: HashMap::new(),
        };

        // Allow all except macOS.
        let non_mac = vec![
            Rule { action: RuleAction::Allow, os: None, features: HashMap::new() },
            Rule {
                action: RuleAction::Disallow,
                os: Some(OsRule { name: Some("osx".into()), arch: None, version: None }),
                features: HashMap::new(),
            },
        ];
        assert!(rules_match(&non_mac, &win_ctx));
        assert!(!rules_match(&non_mac, &mac_ctx));

        // Windows 10+ rule (`^10\.`).
        let win10 = vec![Rule {
            action: RuleAction::Allow,
            os: Some(OsRule {
                name: Some("windows".into()),
                arch: None,
                version: Some(r"^10\.".into()),
            }),
            features: HashMap::new(),
        }];
        assert!(rules_match(&win10, &win_ctx));
        assert!(!rules_match(&win10, &mac_ctx));

        // Feature rule.
        let custom_res = vec![Rule {
            action: RuleAction::Allow,
            os: None,
            features: HashMap::from([("has_custom_resolution".into(), true)]),
        }];
        assert!(rules_match(&custom_res, &win_ctx));
        assert!(!rules_match(&custom_res, &mac_ctx));
    }
}
