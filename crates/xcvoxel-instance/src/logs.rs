//! Log files and crash reports of a game folder.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use flate2::read::GzDecoder;
use xcvoxel_core::CoreError;

use crate::error::InstanceResult;

/// Enough for any log a person reads. Mod loops can write gigabytes.
const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    pub path: PathBuf,
    pub name: String,
    pub modified: i64,
    pub crash_report: bool,
}

/// All logs, newest first.
pub fn list_logs(game_dir: &Path) -> Vec<LogFile> {
    // Java writes its reports next to these folders.
    let mut logs: Vec<LogFile> =
        [("logs", "", false), ("crash-reports", "", true), ("", "hs_err_pid", true)]
            .into_iter()
            .flat_map(|(folder, start, crash_report)| {
                let entries = fs::read_dir(game_dir.join(folder)).into_iter().flatten().flatten();
                entries.filter_map(move |entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let is_log = name.starts_with(start)
                        && [".log", ".log.gz", ".txt"].iter().any(|end| name.ends_with(end));
                    let info = entry.metadata().ok().filter(|info| info.is_file() && is_log)?;
                    let modified = info.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
                    let modified = modified.as_secs() as i64;
                    Some(LogFile { path: entry.path(), name, modified, crash_report })
                })
            })
            .collect();
    logs.sort_by(|a, b| (b.modified, &b.name).cmp(&(a.modified, &a.name)));
    logs
}

pub fn read_log(path: &Path) -> InstanceResult<String> {
    let io_error = |source| CoreError::Io { path: path.to_path_buf(), source };
    let file = File::open(path).map_err(io_error)?;
    let mut bytes = Vec::new();
    if path.extension().is_some_and(|ext| ext == "gz") {
        GzDecoder::new(file).take(MAX_LOG_BYTES).read_to_end(&mut bytes).map_err(io_error)?;
    } else {
        file.take(MAX_LOG_BYTES).read_to_end(&mut bytes).map_err(io_error)?;
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn plain_and_packed_logs_can_be_read() {
        let tmp = TempDir::new().expect("temp dir");
        for folder in ["logs", "crash-reports"] {
            fs::create_dir(tmp.path().join(folder)).expect("folder");
        }
        fs::write(tmp.path().join("logs/latest.log"), "hello").expect("log");
        fs::write(tmp.path().join("logs/telemetry.json"), "{}").expect("other");
        fs::write(tmp.path().join("crash-reports/crash-1-client.txt"), "boom").expect("report");
        let packed = File::create(tmp.path().join("logs/2026-01-01-1.log.gz")).expect("file");
        let mut packed = GzEncoder::new(packed, Compression::default());
        packed.write_all(b"old").expect("write");
        packed.finish().expect("finish");

        let logs = list_logs(tmp.path());
        assert_eq!(logs.len(), 3);
        for log in logs {
            let text = read_log(&log.path).expect("read");
            let expected = match log.name.as_str() {
                "latest.log" => "hello",
                "crash-1-client.txt" => "boom",
                _ => "old",
            };
            assert_eq!((text.as_str(), log.crash_report), (expected, expected == "boom"));
        }
    }
}
