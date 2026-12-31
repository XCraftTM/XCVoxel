//! Export an instance's mod list as Markdown, HTML, plain text or CSV.

use crate::content::ContentItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModListFormat {
    Markdown,
    Html,
    PlainText,
    Csv,
}

impl ModListFormat {
    pub const ALL: [Self; 4] = [Self::Markdown, Self::Html, Self::PlainText, Self::Csv];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Html => "html",
            Self::PlainText => "txt",
            Self::Csv => "csv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Html => "HTML",
            Self::PlainText => "Text",
            Self::Csv => "CSV",
        }
    }
}

/// Format installed mods as a clean, shareable document.
pub fn export_mod_list(
    items: &[ContentItem],
    format: ModListFormat,
    include_disabled: bool,
) -> String {
    let mut rows: Vec<&ContentItem> =
        items.iter().filter(|item| include_disabled || item.enabled).collect();
    rows.sort_by_cached_key(|item| (item.title().to_lowercase(), item.file_name.clone()));

    match format {
        ModListFormat::Markdown => render_markdown(&rows, include_disabled),
        ModListFormat::Html => render_html(&rows, include_disabled),
        ModListFormat::PlainText => render_plain(&rows, include_disabled),
        ModListFormat::Csv => render_csv(&rows),
    }
}

fn project_url(item: &ContentItem) -> Option<String> {
    if let Some(tracked) = &item.tracked {
        match tracked.store_id.as_str() {
            "modrinth" if !tracked.project_id.is_empty() => {
                return Some(format!("https://modrinth.com/project/{}", tracked.project_id));
            }
            "github-releases" if !tracked.project_id.is_empty() => {
                return Some(format!("https://github.com/{}", tracked.project_id));
            }
            _ => {}
        }
    }
    item.meta
        .as_ref()
        .and_then(|meta| meta.homepage.clone())
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
}

fn authors(item: &ContentItem) -> String {
    item.meta.as_ref().map(|meta| meta.authors.join(", ")).unwrap_or_default()
}

fn render_markdown(items: &[&ContentItem], include_disabled: bool) -> String {
    let mut out = String::new();
    for item in items {
        let title = escape_md(item.title());
        let name = match project_url(item) {
            Some(url) => format!("[{title}]({url})"),
            None => title,
        };
        let version =
            item.version().map(|v| format!(" `{}`", v.replace('`', "'"))).unwrap_or_default();
        let by = authors(item);
        let by = if by.is_empty() { String::new() } else { format!(" — {}", escape_md(&by)) };
        let status = if include_disabled && !item.enabled { " *(disabled)*" } else { "" };
        out.push_str(&format!("- {name}{version}{by}{status}\n"));
    }
    out
}

fn render_html(items: &[&ContentItem], include_disabled: bool) -> String {
    let mut out = String::from("<!doctype html>\n<html>\n<body>\n<ul>\n");
    for item in items {
        let title = escape_html(item.title());
        let name = match project_url(item) {
            Some(url) => format!("<a href=\"{}\">{title}</a>", escape_html(&url)),
            None => title,
        };
        let version =
            item.version().map(|v| format!(" <code>{}</code>", escape_html(v))).unwrap_or_default();
        let by = authors(item);
        let by =
            if by.is_empty() { String::new() } else { format!(" &mdash; {}", escape_html(&by)) };
        let status = if include_disabled && !item.enabled { " <em>(disabled)</em>" } else { "" };
        out.push_str(&format!("  <li>{name}{version}{by}{status}</li>\n"));
    }
    out.push_str("</ul>\n</body>\n</html>\n");
    out
}

fn render_plain(items: &[&ContentItem], include_disabled: bool) -> String {
    let mut out = String::new();
    for item in items {
        out.push_str(item.title());
        if let Some(version) = item.version() {
            out.push_str(&format!(" ({version})"));
        }
        let by = authors(item);
        if !by.is_empty() {
            out.push_str(&format!(" - {by}"));
        }
        if include_disabled && !item.enabled {
            out.push_str(" [disabled]");
        }
        out.push('\n');
    }
    out
}

fn render_csv(items: &[&ContentItem]) -> String {
    let mut out = String::from("name,version,file,enabled,authors,store,url\n");
    for item in items {
        let version = item.version().unwrap_or("");
        let by = authors(item);
        let store = item.tracked.as_ref().map(|t| t.store_id.as_str()).unwrap_or("");
        let url = project_url(item).unwrap_or_default();
        let enabled = if item.enabled { "true" } else { "false" };
        let cols = [
            csv_cell(item.title()),
            csv_cell(version),
            csv_cell(&item.file_name),
            enabled.to_string(),
            csv_cell(&by),
            csv_cell(store),
            csv_cell(&url),
        ];
        out.push_str(&cols.join(","));
        out.push('\n');
    }
    out
}

fn escape_md(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('[', "\\[").replace(']', "\\]")
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn csv_cell(raw: &str) -> String {
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::content::ContentKind;
    use crate::index::TrackedFile;
    use crate::mod_meta::ModMetadata;

    fn sample(name: &str, version: &str, enabled: bool) -> ContentItem {
        ContentItem {
            kind: ContentKind::Mod,
            file_name: format!("{name}.jar"),
            path: PathBuf::from(format!("{name}.jar")),
            enabled,
            size: 123,
            modified: 0,
            meta: Some(ModMetadata {
                id: name.to_lowercase(),
                name: name.into(),
                version: version.into(),
                authors: vec!["Alice, Jr.".into()],
                homepage: Some("https://example.org/mod".into()),
                ..ModMetadata::default()
            }),
            pack: None,
            icon: None,
            tracked: Some(TrackedFile {
                store_id: "modrinth".into(),
                project_id: "AANobbMI".into(),
                ..TrackedFile::default()
            }),
        }
    }

    #[test]
    fn projects_on_github_are_linked() {
        let mut item = sample("Tool", "1", true);
        item.tracked = Some(TrackedFile {
            store_id: "github-releases".into(),
            project_id: "owner/tool".into(),
            ..TrackedFile::default()
        });
        assert_eq!(project_url(&item).as_deref(), Some("https://github.com/owner/tool"));
    }

    #[test]
    fn exports_all_four_formats_cleanly() {
        let items = [sample("Sodium", "0.6.0", true), sample("DisabledMod", "1.0", false)];

        let md = export_mod_list(&items, ModListFormat::Markdown, false);
        assert!(md.contains("[Sodium](https://modrinth.com/project/AANobbMI) `0.6.0`"));
        assert!(!md.contains("DisabledMod"));

        let md_all = export_mod_list(&items, ModListFormat::Markdown, true);
        assert!(md_all.contains("DisabledMod") && md_all.contains("*(disabled)*"));

        let html = export_mod_list(&items, ModListFormat::Html, false);
        assert!(html.contains("<a href=\"https://modrinth.com/project/AANobbMI\">Sodium</a>"));

        let txt = export_mod_list(&items, ModListFormat::PlainText, true);
        assert!(txt.contains("Sodium (0.6.0) - Alice, Jr."));
        assert!(txt.contains("[disabled]"));

        let csv = export_mod_list(&items, ModListFormat::Csv, true);
        assert!(csv.contains("\"Alice, Jr.\""));
        assert!(csv.starts_with("name,version,file,enabled,authors,store,url\n"));
    }
}
