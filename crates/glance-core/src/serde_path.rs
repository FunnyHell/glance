//! Lossless (de)serialization of paths in TOML.
//!
//! UTF-8 paths are written as plain strings. Other paths (possible on Linux) are written
//! as `"bytes:<hex>"` so that nothing is lost.

use crate::platform::{path_from_bytes, path_to_bytes};
use serde::{Deserialize, Deserializer, Serializer};
use std::path::{Path, PathBuf};

const PREFIX: &str = "bytes:";

pub fn to_string(path: &Path) -> String {
    match path.to_str() {
        Some(s) if !s.starts_with(PREFIX) => s.to_string(),
        _ => {
            let hex: String = path_to_bytes(path).iter().map(|b| format!("{b:02x}")).collect();
            format!("{PREFIX}{hex}")
        }
    }
}

pub fn from_string(s: &str) -> PathBuf {
    if let Some(hex) = s.strip_prefix(PREFIX) {
        let bytes: Option<Vec<u8>> = (0..hex.len())
            .step_by(2)
            .map(|i| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()))
            .collect();
        if let Some(bytes) = bytes {
            return path_from_bytes(&bytes);
        }
    }
    PathBuf::from(s)
}

pub fn serialize<S: Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&to_string(path))
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
    let s = String::deserialize(d)?;
    Ok(from_string(&s))
}

/// Same for `Vec<PathBuf>`.
pub mod vec {
    use super::*;
    use serde::ser::SerializeSeq;

    pub fn serialize<S: Serializer>(paths: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(paths.len()))?;
        for p in paths {
            seq.serialize_element(&to_string(p))?;
        }
        seq.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        Ok(v.iter().map(|s| from_string(s)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_plain() {
        let p = Path::new("/home/u/Фото");
        assert_eq!(to_string(p), "/home/u/Фото");
        assert_eq!(from_string(&to_string(p)), p);
    }

    #[test]
    fn prefix_collision_is_escaped() {
        let p = Path::new("bytes:abc");
        let s = to_string(p);
        assert_ne!(s, "bytes:abc");
        assert_eq!(from_string(&s), p);
    }
}
