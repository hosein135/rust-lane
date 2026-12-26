// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/misc.py` plus small helpers from
// `librelane/common/__init__.py` (`copy_recursive`/`mkdirp`).

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path as StdPath, PathBuf};

/// `mkdirp` (misc.py:217-227).
pub fn mkdirp(path: impl AsRef<StdPath>) -> std::io::Result<()> {
    std::fs::create_dir_all(path)
}

/// `slugify` (misc.py:153-170), adapted from Django.
pub fn slugify(value: &str, lower: bool) -> String {
    let value = if lower {
        value.to_lowercase()
    } else {
        value.to_string()
    };
    // NFKD normalize + ASCII-ignore: for ASCII inputs this is a no-op; for
    // non-ASCII we drop combining marks by filtering to ASCII.
    let ascii: String = value
        .chars()
        .filter(|c| c.is_ascii())
        .collect::<String>();
    // re.sub(r"[^\w\s\-\.]", "", ...) — \w includes underscore and digits.
    let cleaned: String = ascii
        .chars()
        .filter(|c: &char| c.is_alphanumeric() || *c == '_' || *c == '-' || *c == '.' || c.is_whitespace())
        .collect();
    let cleaned = cleaned.trim().to_lowercase();
    // re.sub(r"[\s\.]+", "-", ...)
    let mut out = String::new();
    let mut prev_sep = false;
    for c in cleaned.chars() {
        if c.is_whitespace() || c == '.' {
            if !prev_sep {
                out.push('-');
            }
            prev_sep = true;
        } else {
            out.push(c);
            prev_sep = false;
        }
    }
    out
}

/// `format_size` (misc.py:255-273).
pub fn format_size(byte_count: usize) -> String {
    const UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let mut tracker = 0usize;
    let mut so_far = byte_count;
    while so_far / 1024 > 0 && tracker < UNITS.len() - 1 {
        tracker += 1;
        so_far /= 1024;
    }
    format!("{so_far}{}", UNITS[tracker])
}

/// `format_elapsed_time` (misc.py:276-292): `HH:MM:SS.mmm`.
pub fn format_elapsed_time(elapsed_seconds: f64) -> String {
    let hours = (elapsed_seconds / 3600.0).floor() as i64;
    let leftover = elapsed_seconds % 3600.0;
    let minutes = (leftover / 60.0).floor() as i64;
    let leftover = leftover % 60.0;
    let seconds = leftover.floor() as i64;
    let milliseconds = ((leftover % 1.0) * 1000.0) as i64;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{milliseconds:03}")
}

/// `process_list_file` (misc.py:428-450).
pub fn process_list_file(path: impl AsRef<StdPath>) -> Vec<String> {
    let contents = std::fs::read_to_string(path).unwrap_or_default();
    contents
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.to_string())
        .collect()
}

/// `_get_process_limit` (misc.py:453-454).
pub fn get_process_limit() -> usize {
    match std::env::var("_OPENLANE_MAX_CORES") {
        Ok(v) => v.parse().unwrap_or_else(|_| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)),
        Err(_) => std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
    }
}

/// `count_occurences` (misc.py:486-498): counts lines containing `pattern`
/// (or all lines when empty).
pub fn count_occurrences(reader: impl Read, pattern: &str) -> usize {
    BufReader::new(reader)
        .lines()
        .map_while(Result::ok)
        .filter(|line| pattern.is_empty() || line.contains(pattern))
        .count()
}

/// `gzopen` (misc.py:457-483): open a (possibly gzipped) file transparently
/// for reading.
pub enum GzReader {
    Plain(File),
    Gz(flate2::read::MultiGzDecoder<File>),
}

impl Read for GzReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            GzReader::Plain(f) => f.read(buf),
            GzReader::Gz(d) => d.read(buf),
        }
    }
}

pub fn gzopen_read(path: impl AsRef<StdPath>) -> std::io::Result<GzReader> {
    let file = File::open(path.as_ref())?;
    let mut decoder = flate2::read::MultiGzDecoder::new(file);
    // Probe with a 1-byte read, exactly like upstream's gzopen.
    let mut probe = [0u8; 1];
    match decoder.read_exact(&mut probe) {
        Ok(_) => Ok(GzReader::Gz(decoder)),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            // Not gzip: reopen plain.
            let file = File::open(path.as_ref())?;
            Ok(GzReader::Plain(file))
        }
        Err(e) => Err(e),
    }
}

/// `recreate_tree` (misc.py:362-390).
pub fn recreate_tree(source: impl AsRef<StdPath>, target: impl AsRef<StdPath>) -> std::io::Result<()> {
    let source = source.as_ref();
    let target = target.as_ref();
    for entry in walkdir::WalkDir::new(source).follow_links(true) {
        let entry = entry?;
        if entry.file_type().is_file() {
            let rel = entry.path().strip_prefix(source).unwrap();
            let resolved_target = target.join(rel);
            if let Some(parent) = resolved_target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(entry.path(), &resolved_target)?;
        }
    }
    Ok(())
}

/// `get_latest_file` (misc.py:393-408).
pub fn get_latest_file(in_path: impl AsRef<StdPath>, filename: &str) -> Option<PathBuf> {
    let mut latest: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in walkdir::WalkDir::new(in_path.as_ref()) {
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_file() && entry.file_name().to_string_lossy() == filename {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            if latest.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
                latest = Some((mtime, entry.path().to_path_buf()));
            }
        }
    }
    latest.map(|(_, p)| p)
}

/// `idem` (misc.py:53-57).
pub fn idem<T>(obj: T) -> T {
    obj
}

/// Locate `tclsh` on PATH (used for PDK config evaluation; see `tcl.rs`).
pub fn find_tclsh() -> Option<PathBuf> {
    let mut path = which_lookup("tclsh");
    if path.is_none() {
        // tclsh may be versioned, e.g. tclsh8.6
        for v in ["tclsh9.0", "tclsh8.6", "tclsh8.5"] {
            path = which_lookup(v);
            if path.is_some() {
                break;
            }
        }
    }
    path
}

fn which_lookup(program: &str) -> Option<PathBuf> {
    let path_env = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_env) {
        let candidate = dir.join(program);
        // On Windows, also try .exe
        let candidate_exe = dir.join(format!("{program}.exe"));
        if candidate.is_file() {
            return Some(candidate);
        }
        if candidate_exe.is_file() {
            return Some(candidate_exe);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug() {
        assert_eq!(slugify("Yosys.EQY", true), "yosys-eqy");
        assert_eq!(slugify("Magic.DRC", false), "Magic-DRC");
        assert_eq!(slugify("RTL/Netlist Equivalence Check", true), "rtnetlist-equivalence-check");
        assert_eq!(slugify("hello  world", false), "hello-world");
    }

    #[test]
    fn sizes() {
        assert_eq!(format_size(0), "0B");
        assert_eq!(format_size(1023), "1023B");
        assert_eq!(format_size(1024), "1KiB");
    }

    #[test]
    fn elapsed() {
        assert_eq!(format_elapsed_time(0.0), "00:00:00.000");
        assert_eq!(format_elapsed_time(3661.5), "01:01:01.500");
    }
}
