use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::error::{CoreError, CoreResult};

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
        toml::from_str(raw)
            .map_err(|source| CoreError::TomlParse { path: source_name.to_path_buf(), source })
    }
}

/// Registry of bundled and user-supplied UI translations.
#[derive(Debug, Clone)]
pub struct LocaleRegistry {
    locales: Vec<LocaleCatalog>,
}

impl LocaleRegistry {
    pub fn load(user_locales_dir: Option<&Path>) -> Self {
        let mut locales = Vec::new();
        for (name, raw) in [("bundled/en.toml", BUNDLED_EN), ("bundled/de.toml", BUNDLED_DE)] {
            match LocaleCatalog::parse_toml(raw, Path::new(name)) {
                Ok(cat) => locales.push(cat),
                Err(err) => warn!(locale = name, %err, "failed to parse bundled locale"),
            }
        }

        if let Some(dir) = user_locales_dir
            && let Ok(entries) = fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                    continue;
                }
                match fs::read_to_string(&path)
                    .map_err(|source| CoreError::Io { path: path.clone(), source })
                    .and_then(|raw| LocaleCatalog::parse_toml(&raw, &path))
                {
                    Ok(cat) => {
                        if let Some(existing) = locales.iter_mut().find(|l| l.code == cat.code) {
                            existing.strings.extend(cat.strings);
                        } else {
                            locales.push(cat);
                        }
                    }
                    Err(err) => warn!(?path, %err, "skipping invalid user locale file"),
                }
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_locales_translate_and_fallback() {
        let reg = LocaleRegistry::load(None);
        assert_eq!(reg.text("en", "nav.discover"), "Discover");
        assert_eq!(reg.text("de", "nav.discover"), "Entdecken");
        assert_eq!(reg.text("fr", "nav.discover"), "Discover");
        assert_eq!(reg.text("de", "missing.key"), "missing.key");
    }
}
