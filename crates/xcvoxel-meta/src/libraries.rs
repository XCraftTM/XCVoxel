//! Turning library files into verified downloads.

use std::path::Path;

use futures_util::future::join_all;
use xcvoxel_core::safe_join;
use xcvoxel_net::{DownloadRequest, ExpectedHash, NetClient};

use crate::error::MetaResult;
use crate::mojang::LibraryFile;

const CHECKSUM_TTL_SECS: i64 = 30 * 24 * 60 * 60;

/// Build downloads for `files` below `libraries_dir`. Files without a source are skipped: an
/// installer creates them. Missing checksums are looked up on the file's own Maven server.
pub async fn library_downloads(
    net: &NetClient,
    libraries_dir: &Path,
    files: Vec<LibraryFile>,
) -> MetaResult<Vec<DownloadRequest>> {
    let requests = files.into_iter().filter_map(|file| {
        let url = current_url(file.url.as_deref()?);
        Some(async move {
            let dest = safe_join(libraries_dir, &file.path)?;
            let hash = match (file.sha256, file.sha1) {
                (Some(sha256), _) => Some(ExpectedHash::sha256(sha256)),
                (None, Some(sha1)) => Some(ExpectedHash::sha1(sha1)),
                (None, None) => published_sha1(net, &url).await,
            };
            // Without a checksum there is nothing to compare, and published builds never change.
            if hash.is_none() && std::fs::metadata(&dest).is_ok_and(|meta| meta.len() > 0) {
                return Ok(None);
            }
            let label = file.path.rsplit('/').next().unwrap_or(&file.path).to_string();
            Ok(Some(DownloadRequest::new(url, dest, label).hash(hash).size(file.size)))
        })
    });
    join_all(requests).await.into_iter().filter_map(Result::transpose).collect()
}

/// The checksum a Maven server publishes next to each file, if it has one.
pub(crate) async fn published_sha1(net: &NetClient, url: &str) -> Option<ExpectedHash> {
    let bytes = net.get_bytes_cached(&format!("{url}.sha1"), CHECKSUM_TTL_SECS, None).await.ok()?;
    parse_sha1(&String::from_utf8_lossy(&bytes)).map(ExpectedHash::sha1)
}

/// Accepts the bare digest as well as `digest  filename`.
fn parse_sha1(text: &str) -> Option<String> {
    let digest = text.split_whitespace().next()?;
    (digest.len() == 40 && digest.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| digest.to_ascii_lowercase())
}

/// Repositories named in old profiles that have moved since.
fn current_url(url: &str) -> String {
    const MOVED: &[(&str, &str)] = &[
        ("http://files.minecraftforge.net/maven/", "https://maven.minecraftforge.net/"),
        ("https://files.minecraftforge.net/maven/", "https://maven.minecraftforge.net/"),
        ("http://maven.minecraftforge.net/", "https://maven.minecraftforge.net/"),
        ("http://libraries.minecraft.net/", "https://libraries.minecraft.net/"),
        (
            "https://s3.amazonaws.com/Minecraft.Download/libraries/",
            "https://libraries.minecraft.net/",
        ),
    ];
    MOVED
        .iter()
        .find_map(|(old, new)| Some(format!("{new}{}", url.strip_prefix(old)?)))
        .unwrap_or_else(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_digests_count_as_checksums() {
        let digest = "7c7f9831e9f27b303d5d08decb5f4258a9f03296";
        assert_eq!(parse_sha1(digest).as_deref(), Some(digest));
        assert_eq!(parse_sha1(&format!("{digest}  file.jar\n")).as_deref(), Some(digest));
        assert_eq!(parse_sha1("<html>404</html>"), None);
        assert_eq!(parse_sha1(""), None);
    }

    #[test]
    fn moved_repositories_use_their_new_address() {
        assert_eq!(
            current_url("http://files.minecraftforge.net/maven/a/b.jar"),
            "https://maven.minecraftforge.net/a/b.jar"
        );
        assert_eq!(
            current_url("https://maven.fabricmc.net/a.jar"),
            "https://maven.fabricmc.net/a.jar"
        );
    }
}
