//! Maven coordinates (`group:artifact:version[:classifier][@extension]`).

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MavenCoord {
    pub group: String,
    pub artifact: String,
    pub version: String,
    pub classifier: Option<String>,
    pub extension: String,
}

impl MavenCoord {
    pub fn parse(raw: &str) -> Option<Self> {
        let (coords, extension) = match raw.split_once('@') {
            Some((coords, ext)) if !ext.is_empty() => (coords, ext),
            Some(_) => return None,
            None => (raw, "jar"),
        };
        let mut parts = coords.split(':');
        let mut next = || parts.next().filter(|part| !part.is_empty()).map(str::to_string);
        let coord = Self {
            group: next()?,
            artifact: next()?,
            version: next()?,
            classifier: next(),
            extension: extension.to_string(),
        };
        parts.next().is_none().then_some(coord)
    }

    pub fn with_classifier(mut self, classifier: impl Into<String>) -> Self {
        self.classifier = Some(classifier.into());
        self
    }

    pub fn file_name(&self) -> String {
        let classifier = self.classifier.as_ref().map(|c| format!("-{c}")).unwrap_or_default();
        format!("{}-{}{classifier}.{}", self.artifact, self.version, self.extension)
    }

    /// Path below a repository root, always with forward slashes.
    pub fn path(&self) -> String {
        format!(
            "{}/{}/{}/{}",
            self.group.replace('.', "/"),
            self.artifact,
            self.version,
            self.file_name()
        )
    }

    /// Everything except the version: two libraries with the same key replace each other.
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}@{}",
            self.group,
            self.artifact,
            self.classifier.as_deref().unwrap_or_default(),
            self.extension
        )
    }
}

impl fmt::Display for MavenCoord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.group, self.artifact, self.version)?;
        if let Some(classifier) = &self.classifier {
            write!(f, ":{classifier}")?;
        }
        if self.extension != "jar" {
            write!(f, "@{}", self.extension)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_builds_paths() {
        let plain = MavenCoord::parse("net.fabricmc:fabric-loader:0.20.1").expect("plain");
        assert_eq!(plain.path(), "net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar");

        let mappings =
            MavenCoord::parse("net.neoforged:neoform:1.21.1-2024:mappings@txt").expect("full");
        assert_eq!(
            mappings.path(),
            "net/neoforged/neoform/1.21.1-2024/neoform-1.21.1-2024-mappings.txt"
        );
        assert_eq!(mappings.to_string(), "net.neoforged:neoform:1.21.1-2024:mappings@txt");

        assert!(MavenCoord::parse("only:two").is_none());
        assert!(MavenCoord::parse("a:b:c:d:e").is_none());
        assert!(MavenCoord::parse("a::c").is_none());
    }

    #[test]
    fn the_key_ignores_only_the_version() {
        let key = |raw: &str| MavenCoord::parse(raw).expect("coord").key();
        assert_eq!(key("org.ow2.asm:asm:9.8"), key("org.ow2.asm:asm:9.10.1"));
        assert_ne!(key("org.lwjgl:lwjgl:3.3.3"), key("org.lwjgl:lwjgl:3.3.3:natives-linux"));
    }
}
