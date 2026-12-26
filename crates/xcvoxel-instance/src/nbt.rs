//! Reading and writing Minecraft's binary NBT files.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use fastnbt::Value;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use xcvoxel_core::write_file_atomic;

use crate::error::{InstanceError, InstanceResult};

/// Upper bound for unpacked files, so that a crafted file cannot fill the memory.
const MAX_NBT_BYTES: u64 = 128 * 1024 * 1024;

/// Read a file that may or may not be gzip compressed.
pub fn read_file(path: &Path) -> InstanceResult<Value> {
    let raw = fs::read(path).map_err(InstanceError::io(path))?;
    let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut unpacked = Vec::new();
        GzDecoder::new(raw.as_slice())
            .take(MAX_NBT_BYTES)
            .read_to_end(&mut unpacked)
            .map_err(InstanceError::io(path))?;
        unpacked
    } else {
        raw
    };
    fastnbt::from_bytes(&bytes).map_err(|err| nbt_error(path, err))
}

pub fn write_file(path: &Path, value: &Value, compress: bool) -> InstanceResult<()> {
    let mut bytes = fastnbt::to_bytes(value).map_err(|err| nbt_error(path, err))?;
    if compress {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        bytes = encoder
            .write_all(&bytes)
            .and_then(|()| encoder.finish())
            .map_err(InstanceError::io(path))?;
    }
    Ok(write_file_atomic(path, &bytes)?)
}

fn nbt_error(path: &Path, err: fastnbt::error::Error) -> InstanceError {
    InstanceError::Nbt { path: path.to_path_buf(), message: err.to_string() }
}

/// Follow compound keys, for example `["Data", "Version", "Name"]`.
pub fn get<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().try_fold(value, |value, key| match value {
        Value::Compound(map) => map.get(*key),
        _ => None,
    })
}

pub fn get_i64(value: &Value, keys: &[&str]) -> Option<i64> {
    get(value, keys)?.as_i64()
}

pub fn get_str<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    get(value, keys)?.as_str()
}

pub fn get_bool(value: &Value, keys: &[&str]) -> Option<bool> {
    get_i64(value, keys).map(|value| value != 0)
}
