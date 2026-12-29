//! What the page of a project tells besides the text of its author: what it needs, which modpacks
//! contain it, and what other services know about it.

use futures_util::future::join_all;
use serde::Deserialize;
use xcvoxel_core::{ContentType, InstanceRecord, McVersion, StoreKind, parse_rfc3339};
use xcvoxel_store::resolve::pick;
use xcvoxel_store::{DependencyKind, ProjectDetails, ProjectSummary, SearchQuery, SortBy, Target};

use crate::content::target_of;
use crate::error::AppResult;
use crate::launcher::Launcher;

/// Other services are asked again after this time.
const TTL: i64 = 6 * 60 * 60;
const MODPACKS: usize = 10;
const MODGRADE: &str = "https://modgrade.com";

/// Public numbers of a source code repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub url: String,
    pub stars: u64,
    pub forks: u64,
    pub issues: u64,
    pub pull_requests: u64,
}

/// What Modgrade found in the files of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecurityCheck {
    pub result: SecurityResult,
    /// How many of the current files were checked.
    pub checked: u32,
    pub files: u32,
    pub checked_at: Option<i64>,
    pub page_url: String,
    /// The same project on CurseForge, if there is one.
    pub curseforge_id: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecurityResult {
    Passed,
    Warning,
    Malware,
    #[serde(other)]
    NotChecked,
}

#[derive(Deserialize)]
struct RawRepository {
    html_url: String,
    // Codeberg uses other names for some of the numbers.
    #[serde(alias = "stars_count")]
    stargazers_count: u64,
    forks_count: u64,
    /// GitHub counts pull requests as issues.
    open_issues_count: u64,
    #[serde(default)]
    open_pr_counter: Option<u64>,
}

#[derive(Deserialize)]
struct Counted {
    total_count: u64,
}

#[derive(Deserialize)]
struct Checks {
    results: Vec<Check>,
}

#[derive(Deserialize)]
struct Check {
    project: Option<CheckedProject>,
}

#[derive(Deserialize)]
struct CheckedProject {
    url: String,
    security: SecurityResult,
    coverage: Option<Coverage>,
    checked_at: Option<String>,
    #[serde(default)]
    curseforge_id: Option<u64>,
}

#[derive(Deserialize)]
struct Coverage {
    latest_files: u32,
    checked: u32,
}

impl Launcher {
    /// What the newest version needs that fits the instance, or the newest one at all.
    pub async fn project_needs(
        &self,
        inst: Option<&InstanceRecord>,
        details: &ProjectDetails,
    ) -> AppResult<Vec<(ProjectSummary, DependencyKind)>> {
        let project = &details.summary;
        let target = inst.map(target_of).unwrap_or_else(|| {
            // Popular projects have thousands of versions, so only ask for the newest Minecraft.
            let versions =
                details.mc_versions.iter().filter(|raw| raw.parse::<McVersion>().is_ok());
            let newest = versions.max_by_key(|raw| raw.parse::<McVersion>().ok());
            Target { mc_version: newest.cloned(), loaders: Vec::new() }
        });
        let registry = self.registry();
        let store = registry.get(&project.store_id)?;
        let versions = store.versions(&project.id, project.content_type, &target).await?;
        let mut needs = pick(versions).map(|version| version.dependencies).unwrap_or_default();
        needs.retain(|need| need.kind != DependencyKind::Embedded);
        needs.sort_by_key(|need| need.kind != DependencyKind::Required);
        let projects = needs.into_iter().map(async |need| {
            let store = need.store_id.as_deref().unwrap_or(&project.store_id);
            let details = registry.get(store).ok()?.project(&need.project_id?).await.ok()?;
            Some((details.summary, need.kind))
        });
        Ok(join_all(projects).await.into_iter().flatten().collect())
    }

    /// The most popular modpacks with a project in them.
    pub async fn modpacks_with(&self, project: &ProjectSummary) -> AppResult<Vec<ProjectSummary>> {
        let registry = self.registry();
        let store = registry.get(&project.store_id)?;
        if !store.info().capabilities.fine_search || project.content_type == ContentType::Modpack {
            return Ok(Vec::new());
        }
        let query = SearchQuery {
            depends_on: vec![xcvoxel_store::DependencyFilter::any(project.id.clone())],
            sort: SortBy::Downloads,
            limit: MODPACKS,
            ..SearchQuery::new(ContentType::Modpack)
        };
        Ok(store.search(&query).await?.items)
    }

    /// Stars, issues and so on of a repository on GitHub or Codeberg.
    pub async fn repository(&self, address: &str) -> Option<Repository> {
        let (on_github, name) = repository_name(address)?;
        let api = match on_github {
            true => "https://api.github.com",
            false => "https://codeberg.org/api/v1",
        };
        let net = self.net();
        let found: RawRepository =
            net.get_json_cached(&format!("{api}/repos/{name}"), TTL, None).await.ok()?;
        let pull_requests = match found.open_pr_counter {
            Some(count) => count,
            None => {
                let search = format!("{api}/search/issues?q=repo:{name}+is:pr+is:open&per_page=1");
                net.get_json_cached::<Counted>(&search, TTL, None).await.ok()?.total_count
            }
        };
        let issues = match on_github {
            true => found.open_issues_count.saturating_sub(pull_requests),
            false => found.open_issues_count,
        };
        Some(Repository {
            url: found.html_url,
            stars: found.stargazers_count,
            forks: found.forks_count,
            issues,
            pull_requests,
        })
    }

    /// Ask Modgrade, which looks for malware in the files on Modrinth and CurseForge.
    pub async fn security_check(&self, project: &ProjectSummary) -> Option<SecurityCheck> {
        let registry = self.registry();
        let store = match registry.get(&project.store_id).ok()?.info().kind {
            StoreKind::BuiltinModrinth => "modrinth",
            StoreKind::BuiltinCurseForge => "curseforge",
            _ => return None,
        };
        let address = format!("{MODGRADE}/api/v1/projects?{store}={}", project.id);
        let answer: Checks = self.net().get_json_cached(&address, TTL, None).await.ok()?;
        let found = answer.results.into_iter().next()?.project?;
        let (checked, files) =
            found.coverage.map_or((0, 0), |coverage| (coverage.checked, coverage.latest_files));
        Some(SecurityCheck {
            result: found.security,
            checked,
            files,
            checked_at: found.checked_at.as_deref().and_then(parse_rfc3339),
            curseforge_id: found.curseforge_id,
            // The page is opened in the browser, so it has to be theirs.
            page_url: Some(found.url).filter(|url| url.starts_with(MODGRADE))?,
        })
    }
}

/// `owner/name` of an address, and whether it is on GitHub rather than Codeberg.
fn repository_name(address: &str) -> Option<(bool, String)> {
    let rest = address.strip_prefix("https://")?.trim_start_matches("www.");
    let mut parts = rest.split(['/', '?', '#']);
    let on_github = match parts.next()? {
        "github.com" => true,
        "codeberg.org" => false,
        _ => return None,
    };
    let (owner, name) = (parts.next()?, parts.next()?.trim_end_matches(".git"));
    let valid = |part: &str| {
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        !part.trim_matches('.').is_empty() && part.chars().all(allowed)
    };
    (valid(owner) && valid(name)).then(|| (on_github, format!("{owner}/{name}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_are_recognized_by_their_address() {
        let name = |address: &str| repository_name(address);
        let zoomify = Some((true, "isXander/Zoomify".to_string()));
        assert_eq!(name("https://github.com/isXander/Zoomify"), zoomify);
        assert_eq!(name("https://www.github.com/isXander/Zoomify.git"), zoomify);
        assert_eq!(name("https://github.com/isXander/Zoomify/tree/main?x#y"), zoomify);
        assert_eq!(name("https://codeberg.org/a/b"), Some((false, "a/b".into())));
        for other in [
            "https://gitlab.com/a/b",
            "http://github.com/a/b",
            "https://github.com/a",
            "https://github.com/../b",
            "https://github.com/a/b%2Fc",
        ] {
            assert_eq!(name(other), None, "{other}");
        }
    }

    #[test]
    fn new_results_of_modgrade_count_as_unchecked() {
        let result = |raw: &str| serde_json::from_str::<SecurityResult>(raw).expect("result");
        assert_eq!(result("\"malware\""), SecurityResult::Malware);
        assert_eq!(result("\"something_new\""), SecurityResult::NotChecked);
    }
}
