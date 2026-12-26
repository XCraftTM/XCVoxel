use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::error::{CoreError, CoreResult};
use crate::paths::toml_files;

const BUNDLED_EN: &str = include_str!("../../../locales/en.toml");
const BUNDLED_DE: &str = include_str!("../../../locales/de.toml");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocaleCatalog {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub strings: BTreeMap<String, String>,
}

impl LocaleCatalog {
    pub fn parse_toml(raw: &str, source_name: &Path) -> CoreResult<Self> {
        toml::from_str(raw).map_err(CoreError::toml(source_name))
    }
}

/// Registry of bundled and user-supplied UI translations.
#[derive(Debug, Clone)]
pub struct LocaleRegistry {
    locales: Vec<LocaleCatalog>,
}

impl LocaleRegistry {
    /// Bundled languages, then the files of plugins, then the user's own. Later ones win.
    pub fn load(user_locales_dir: Option<&Path>, plugin_files: &[PathBuf]) -> Self {
        let mut locales = Vec::new();
        for (name, raw) in [("bundled/en.toml", BUNDLED_EN), ("bundled/de.toml", BUNDLED_DE)] {
            match LocaleCatalog::parse_toml(raw, Path::new(name)) {
                Ok(cat) => locales.push(cat),
                Err(err) => warn!(locale = name, %err, "failed to parse bundled locale"),
            }
        }

        for path in plugin_files.iter().cloned().chain(toml_files(user_locales_dir)) {
            match fs::read_to_string(&path)
                .map_err(|source| CoreError::Io { path: path.clone(), source })
                .and_then(|raw| LocaleCatalog::parse_toml(&raw, &path))
            {
                Ok(cat) => match locales.iter_mut().find(|l| l.code == cat.code) {
                    Some(existing) => existing.strings.extend(cat.strings),
                    None => locales.push(cat),
                },
                Err(err) => warn!(?path, %err, "skipping invalid locale file"),
            }
        }

        Self { locales }
    }

    pub fn list(&self) -> &[LocaleCatalog] {
        &self.locales
    }

    /// Translate `key` for `locale_code`, falling back to English and finally the raw key.
    pub fn text<'a>(&'a self, locale_code: &str, key: &'a str) -> &'a str {
        if let Some(locale) = self.locales.iter().find(|l| l.code == locale_code)
            && let Some(val) = locale.strings.get(key)
        {
            return val.as_str();
        }
        if let Some(en) = self.locales.iter().find(|l| l.code == "en")
            && let Some(val) = en.strings.get(key)
        {
            return val.as_str();
        }
        key
    }

    /// Like [`Self::text`], replacing every `{name}` placeholder with its argument.
    pub fn text_with(&self, locale_code: &str, key: &str, args: &[(&str, &str)]) -> String {
        let mut out = self.text(locale_code, key).to_string();
        for (name, value) in args {
            out = out.replace(&format!("{{{name}}}"), value);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(text: &str) -> BTreeSet<&str> {
        text.split('{').skip(1).filter_map(|rest| rest.split_once('}').map(|(p, _)| p)).collect()
    }

    #[test]
    fn bundled_locales_have_the_same_keys_and_placeholders() {
        let reg = LocaleRegistry::load(None, &[]);
        let en = &reg.list()[0].strings;
        for locale in &reg.list()[1..] {
            let missing: Vec<_> = en.keys().filter(|k| !locale.strings.contains_key(*k)).collect();
            let extra: Vec<_> = locale.strings.keys().filter(|k| !en.contains_key(*k)).collect();
            assert!(missing.is_empty(), "{}: missing {missing:?}", locale.code);
            assert!(extra.is_empty(), "{}: unknown {extra:?}", locale.code);
            for (key, text) in en {
                assert_eq!(
                    placeholders(text),
                    placeholders(&locale.strings[key]),
                    "{}: placeholders differ in {key}",
                    locale.code
                );
            }
        }
    }

    #[test]
    fn placeholders_are_filled_in() {
        let reg = LocaleRegistry::load(None, &[]);
        assert_eq!(reg.text_with("en", "time.hours_ago", &[("n", "3")]), "3 h ago");
    }

    #[test]
    fn bundled_locales_translate_and_fallback() {
        let reg = LocaleRegistry::load(None, &[]);
        assert_eq!(reg.text("en", "nav.library"), "Library");
        assert_eq!(reg.text("de", "nav.library"), "Bibliothek");
        assert_eq!(reg.text("fr", "nav.library"), "Library");
        assert_eq!(reg.text("de", "missing.key"), "missing.key");
    }
}
