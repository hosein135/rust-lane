// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/types.py`. The Python `Path` is a `UserString`
// subclass that behaves like `os.PathLike`; here it is a newtype over
// `PathBuf` that also round-trips through serde as a string, keeping the
// config/state serialization formats identical.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::path::{Path as StdPath, PathBuf};

/// Sentinel used only for deprecated-variable translations: it validates but
/// fails to open (`types.py:54`).
pub const DUMMY_PATH: &str = "__librelane_dummy_path";

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Path(PathBuf);

impl Default for Path {
    fn default() -> Self {
        Path(PathBuf::new())
    }
}

impl Path {
    pub fn new(s: impl AsRef<StdPath>) -> Self {
        Path(s.as_ref().to_path_buf())
    }

    pub fn as_str(&self) -> &str {
        self.0.to_str().unwrap_or_default()
    }

    pub fn as_path(&self) -> &StdPath {
        &self.0
    }

    pub fn into_pathbuf(self) -> PathBuf {
        self.0
    }

    pub fn exists(&self) -> bool {
        self.0.exists()
    }

    /// `Path.validate` (types.py:68-73).
    pub fn validate(&self, message_on_err: &str) -> Result<(), String> {
        if !self.exists() && self.as_str() != DUMMY_PATH {
            return Err(format!("{message_on_err}: '{}' does not exist", self.as_str()));
        }
        Ok(())
    }

    /// `rel_if_child` (types.py:85-97).
    pub fn rel_if_child(&self, start: Option<&StdPath>, relative_prefix: &str) -> Path {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let start = start.unwrap_or(&cwd);
        let my_abspath = std::fs::canonicalize(&self.0).unwrap_or_else(|_| self.0.clone());
        let start_abspath = std::fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
        if my_abspath.starts_with(&start_abspath) {
            let rel = self
                .0
                .strip_prefix(&start_abspath)
                .unwrap_or(&self.0)
                .to_path_buf();
            Path(relative_prefix.to_string().into()).join(&Path(rel))
        } else {
            self.clone()
        }
    }

    pub fn join(&self, other: &Path) -> Path {
        Path(self.0.join(&other.0))
    }

    pub fn startswith(&self, prefix: &str) -> bool {
        self.as_str().starts_with(prefix)
    }

    pub fn read_text(&self) -> std::io::Result<String> {
        std::fs::read_to_string(&self.0)
    }

    pub fn write_text(&self, data: &str) -> std::io::Result<()> {
        std::fs::write(&self.0, data)
    }
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<String> for Path {
    fn from(s: String) -> Self {
        Path(PathBuf::from(s))
    }
}

impl From<&str> for Path {
    fn from(s: &str) -> Self {
        Path(PathBuf::from(s))
    }
}

impl From<PathBuf> for Path {
    fn from(p: PathBuf) -> Self {
        Path(p)
    }
}

impl Serialize for Path {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Path {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Path::from)
    }
}

/// True when the object is a string-like value (Python `is_string`, which
/// also accepts `UserString`). In the Rust port, `Value::Str` is the only
/// string kind, but helper kept for parity with upstream checks.
pub fn is_string_like(s: &str) -> bool {
    let _ = s;
    true
}

/// `is_number` (types.py:36-37) — in Rust the `Value` enum discriminates.
/// `is_real_number` additionally requires finiteness, which applies to the
/// Decimal variant.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dummy_path_validates() {
        let p = Path::from(DUMMY_PATH);
        assert!(p.validate("x").is_ok());
        let p = Path::from("definitely/not/a/file/__nope__");
        assert!(p.validate("x").is_err());
    }
}
