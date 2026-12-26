//! The contract every store implements, built in or not.

use std::collections::HashMap;

use async_trait::async_trait;
use xcvoxel_core::{ContentType, StoreKind, StoreTrustTier};

use crate::error::{StoreError, StoreResult};
use crate::model::{
    FilterGroup, FormattedText, LocalFile, PackSource, ProjectDetails, ProjectSummary, SearchPage,
    SearchQuery, Target, Version,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoreCapabilities {
    /// Recognizes files by their checksum.
    pub identify: bool,
    /// Asks for updates of many files at once.
    pub batch_updates: bool,
    /// Finds projects by a mod id used as slug.
    pub lookup_by_slug: bool,
    /// Can leave out what matches a filter, and look for what depends on a project.
    pub fine_search: bool,
}

impl StoreCapabilities {
    pub const FULL: Self =
        Self { identify: true, batch_updates: true, lookup_by_slug: true, fine_search: true };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreInfo {
    pub id: String,
    pub name: String,
    pub kind: StoreKind,
    pub trust: StoreTrustTier,
    pub accent_color: String,
    pub content_types: Vec<ContentType>,
    pub capabilities: StoreCapabilities,
}

#[async_trait]
pub trait StoreProvider: Send + Sync {
    fn info(&self) -> &StoreInfo;

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage>;

    /// `id` can be the project's id or its slug.
    async fn project(&self, id: &str) -> StoreResult<ProjectDetails>;

    /// Versions that fit `target`, newest first.
    async fn versions(
        &self,
        project_id: &str,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>>;

    async fn version(&self, project_id: &str, version_id: &str) -> StoreResult<Version> {
        self.versions(project_id, ContentType::Mod, &Target::default())
            .await?
            .into_iter()
            .find(|version| version.id == version_id)
            .ok_or_else(|| StoreError::NotFound(version_id.to_string()))
    }

    /// What a search can be narrowed down to.
    async fn filters(&self, _content_type: ContentType) -> StoreResult<Vec<FilterGroup>> {
        Ok(Vec::new())
    }

    async fn changelog(
        &self,
        project_id: &str,
        version_id: &str,
    ) -> StoreResult<Option<FormattedText>> {
        let version = self.version(project_id, version_id).await?;
        Ok(version.changelog.map(FormattedText::Markdown))
    }

    /// Find the versions local files belong to. Keys are indexes into `files`.
    async fn identify(&self, _files: &[LocalFile]) -> StoreResult<HashMap<usize, Version>> {
        Ok(HashMap::new())
    }

    /// Load many versions at once, as `(project id, version id)`. Unknown ones are left out.
    async fn versions_by_id(
        &self,
        ids: &[(String, String)],
    ) -> StoreResult<Vec<(ProjectSummary, Version)>> {
        let mut found = Vec::with_capacity(ids.len());
        for (project, version) in ids {
            match (self.project(project).await, self.version(project, version).await) {
                (Ok(details), Ok(version)) => found.push((details.summary, version)),
                (Err(StoreError::NotFound(_)), _) | (_, Err(StoreError::NotFound(_))) => {}
                (Err(err), _) | (_, Err(err)) => return Err(err),
            }
        }
        Ok(found)
    }

    /// The newest fitting version for each file. Keys are indexes into `files`; files this store
    /// does not know are left out. Only called with [`StoreCapabilities::batch_updates`].
    async fn latest_for(
        &self,
        _files: &[LocalFile],
        _content_type: ContentType,
        _target: &Target,
    ) -> StoreResult<HashMap<usize, Version>> {
        Ok(HashMap::new())
    }

    /// How to install a modpack version. By default its main file is the pack.
    async fn modpack(&self, project_id: &str, version_id: &str) -> StoreResult<PackSource> {
        let version = self.version(project_id, version_id).await?;
        version
            .files
            .into_iter()
            .next()
            .map(|file| PackSource::Archive(Box::new(file)))
            .ok_or_else(|| StoreError::NotFound(version_id.to_string()))
    }
}
