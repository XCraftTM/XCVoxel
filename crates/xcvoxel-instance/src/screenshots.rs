//! Screenshot gallery: order and groups, thumbnails, renaming and copying.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use xcvoxel_core::{
    Screenshot, ScreenshotGroups, ScreenshotOrder, ScreenshotsConfig, local_time, safe_join,
};
use xcvoxel_net::{HashAlgorithm, hash_bytes};

use crate::content::write_thumbnail;
use crate::error::{InstanceError, InstanceResult};

const THUMBNAIL_SIZE: u32 = 480;

/// Pictures with `text` in their name that were taken after `since`, in groups. The newest group
/// comes first, unless the oldest pictures should.
pub fn arrange(
    shots: &[Screenshot],
    wanted: ScreenshotsConfig,
    text: &str,
    since: i64,
) -> Vec<Vec<Screenshot>> {
    let group = match wanted.groups {
        ScreenshotGroups::Day => "%Y-%m-%d",
        ScreenshotGroups::Month => "%Y-%m",
        ScreenshotGroups::Year => "%Y",
        ScreenshotGroups::None => "",
    };
    let text = text.to_lowercase();
    let mut found: Vec<(String, String, &Screenshot)> = shots
        .iter()
        .filter(|shot| shot.taken_at >= since)
        .map(|shot| (local_time(shot.taken_at, group), shot.name().to_lowercase(), shot))
        .filter(|(_, name, _)| name.contains(&text))
        .collect();
    let turn = |order: Ordering| if wanted.reversed { order.reverse() } else { order };
    found.sort_by(|(group_a, name_a, a), (group_b, name_b, b)| {
        let groups = group_b.cmp(group_a);
        match wanted.order {
            ScreenshotOrder::Taken => turn(groups.then(b.taken_at.cmp(&a.taken_at))),
            ScreenshotOrder::Name => groups.then(turn(name_a.cmp(name_b))),
            ScreenshotOrder::Size => groups.then(turn(b.size.cmp(&a.size))),
        }
    });
    let groups = found.chunk_by(|a, b| a.0 == b.0);
    groups.map(|group| group.iter().map(|(_, _, shot)| (*shot).clone()).collect()).collect()
}

/// Path of a small version of `image` inside `cache_dir`. Created on first use and whenever the
/// file changed.
pub fn thumbnail(image: &Path, cache_dir: &Path) -> InstanceResult<PathBuf> {
    let stat = fs::metadata(image).map_err(InstanceError::io(image))?;
    let modified = stat
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |age| age.as_millis());
    let key = format!("{}|{}|{modified}", image.display(), stat.len());
    let target = cache_dir.join(format!("{}.png", hash_bytes(key.as_bytes(), HashAlgorithm::Sha1)));
    if !target.is_file() {
        let bytes = fs::read(image).map_err(InstanceError::io(image))?;
        write_thumbnail(&bytes, &target, THUMBNAIL_SIZE)?;
    }
    Ok(target)
}

/// Rename a screenshot. The file extension stays as it is.
pub fn rename(image: &Path, new_stem: &str) -> InstanceResult<PathBuf> {
    let folder = image.parent().unwrap_or(image);
    let extension = image.extension().map(|ext| ext.to_string_lossy().into_owned());
    let name = match extension {
        Some(extension) => format!("{}.{extension}", new_stem.trim()),
        None => new_stem.trim().to_string(),
    };
    let target = safe_join(folder, &name)?;
    if target == image {
        return Ok(target);
    }
    if target.exists() {
        return Err(InstanceError::AlreadyExists(name));
    }
    fs::rename(image, &target).map_err(InstanceError::io(image))?;
    Ok(target)
}

/// Copy screenshots into a folder. Existing files there are never overwritten.
pub fn export(images: &[PathBuf], folder: &Path) -> InstanceResult<usize> {
    fs::create_dir_all(folder).map_err(InstanceError::io(folder))?;
    for image in images {
        let stem = image.file_stem().unwrap_or_default().to_string_lossy();
        let extension = image.extension().unwrap_or_default().to_string_lossy();
        let mut target = folder.join(format!("{stem}.{extension}"));
        let mut number = 1;
        while target.exists() {
            target = folder.join(format!("{stem} ({number}).{extension}"));
            number += 1;
        }
        fs::copy(image, &target).map_err(InstanceError::io(image))?;
    }
    Ok(images.len())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn pictures_are_filtered_sorted_and_put_in_groups() {
        let day = 86_400;
        let shot = |name: &str, day_taken: i64, size| Screenshot {
            path: name.into(),
            // Noon, so the time zone does not matter.
            taken_at: day_taken * day + day / 2,
            size,
        };
        // The days belong to January, January and February 1970.
        let shots = [shot("b.png", 1, 30), shot("A.png", 10, 10), shot("c.png", 40, 20)];
        let names = |wanted: ScreenshotsConfig, text: &str, since: i64| -> Vec<Vec<String>> {
            let groups = arrange(&shots, wanted, text, since);
            groups.iter().map(|group| group.iter().map(Screenshot::name).collect()).collect()
        };
        let by_month = ScreenshotsConfig::default();
        assert_eq!(names(by_month, "", 0), [vec!["c.png"], vec!["A.png", "b.png"]]);
        let reversed = ScreenshotsConfig { reversed: true, ..by_month };
        assert_eq!(names(reversed, "", 0), [vec!["b.png", "A.png"], vec!["c.png"]]);
        let by_size = ScreenshotsConfig { order: ScreenshotOrder::Size, ..by_month };
        assert_eq!(names(by_size, "", 0), [vec!["c.png"], vec!["b.png", "A.png"]]);
        let by_name = ScreenshotsConfig {
            groups: ScreenshotGroups::None,
            order: ScreenshotOrder::Name,
            reversed: false,
        };
        assert_eq!(names(by_name, "", 0), [vec!["A.png", "b.png", "c.png"]]);
        assert_eq!(names(by_name, "", 5 * day), [vec!["A.png", "c.png"]]);
        assert_eq!(names(by_name, "a", 0), [vec!["A.png"]]);
        assert!(names(by_name, "nothing", 0).is_empty());
    }

    #[test]
    fn thumbnails_are_small_and_cached() {
        let tmp = TempDir::new().expect("temp dir");
        let source = tmp.path().join("shot.png");
        image::RgbImage::new(1920, 1080).save(&source).expect("save");
        let small = thumbnail(&source, &tmp.path().join("cache")).expect("thumbnail");
        let size = image::image_dimensions(&small).expect("size");
        assert_eq!(size, (480, 270));
        assert_eq!(thumbnail(&source, &tmp.path().join("cache")).expect("again"), small);
    }

    #[test]
    fn rename_and_export_never_overwrite() {
        let tmp = TempDir::new().expect("temp dir");
        let (a, b) = (tmp.path().join("a.png"), tmp.path().join("b.png"));
        fs::write(&a, b"a").expect("a");
        fs::write(&b, b"b").expect("b");
        assert!(matches!(rename(&a, "b"), Err(InstanceError::AlreadyExists(_))));
        assert!(rename(&a, "../x").is_err());
        let renamed = rename(&a, "c").expect("rename");
        let out = tmp.path().join("out");
        export(&[renamed.clone(), b.clone()], &out).expect("export");
        export(&[renamed, b], &out).expect("export again");
        assert_eq!(fs::read_dir(out).expect("out").count(), 4);
    }
}
