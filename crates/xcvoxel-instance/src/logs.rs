//! Log files and crash reports of a game folder.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use flate2::read::GzDecoder;
use xcvoxel_core::CoreError;

use crate::error::InstanceResult;

/// Enough for any log a person reads. Mod loops can write gigabytes.
const MAX_LOG_BYTES: usize = 32 * 1024 * 1024;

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

/// Text of a log. Of a huge one only the end, which tells why the game stopped.
pub fn read_log(path: &Path) -> InstanceResult<String> {
    let read = || -> io::Result<(Vec<u8>, u64)> {
        let mut file = File::open(path)?;
        if path.extension().is_some_and(|ext| ext == "gz") {
            return read_end(GzDecoder::new(file));
        }
        let skipped = file.metadata()?.len().saturating_sub(MAX_LOG_BYTES as u64);
        file.seek(SeekFrom::Start(skipped))?;
        let (bytes, left_out) = read_end(file)?;
        Ok((bytes, skipped + left_out))
    };
    let (bytes, left_out) =
        read().map_err(|source| CoreError::Io { path: path.to_path_buf(), source })?;
    let text = String::from_utf8_lossy(&bytes);
    if left_out == 0 {
        return Ok(text.into_owned());
    }
    let whole_lines = text.split_once('\n').map_or(&*text, |(_, rest)| rest);
    let megabytes = left_out.div_ceil(1024 * 1024);
    Ok(format!(
        "[XCVoxel] This log is too long, its first {megabytes} MB are left out\n{whole_lines}"
    ))
}

/// The last [`MAX_LOG_BYTES`], and how many came before them. If reading fails in the middle, like
/// with a log that was not packed to its end, everything up to there counts.
fn read_end(mut reader: impl Read) -> io::Result<(Vec<u8>, u64)> {
    let (mut bytes, mut left_out) = (Vec::new(), 0);
    loop {
        let read = (&mut reader).take(MAX_LOG_BYTES as u64).read_to_end(&mut bytes);
        let excess = bytes.len().saturating_sub(MAX_LOG_BYTES);
        bytes.drain(..excess);
        left_out += excess as u64;
        match read {
            Err(err) if bytes.is_empty() => return Err(err),
            Ok(0) | Err(_) => return Ok((bytes, left_out)),
            Ok(_) => {}
        }
    }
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

    #[test]
    fn huge_and_damaged_logs_keep_their_end() {
        let tmp = TempDir::new().expect("temp dir");
        let text = "spam line\n".repeat(7_000_000) + "THE CRASH";
        let plain = tmp.path().join("latest.log");
        fs::write(&plain, &text).expect("log");
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(text.as_bytes()).expect("write");
        let gz = tmp.path().join("old.log.gz");
        fs::write(&gz, packed.finish().expect("finish")).expect("log");
        for path in [&plain, &gz] {
            let read = read_log(path).expect("read");
            assert!(read.len() <= MAX_LOG_BYTES + 100);
            assert!(read.starts_with("[XCVoxel] ") && read.ends_with("\nTHE CRASH"));
            assert_eq!(read.lines().nth(1), Some("spam line"));
        }

        let whole = fs::read(&gz).expect("read");
        fs::write(&gz, &whole[..whole.len() / 1000]).expect("cut");
        assert!(read_log(&gz).expect("read").starts_with("spam line\n"));
    }
}
