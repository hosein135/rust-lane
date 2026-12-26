// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/tcl.py` (TclUtils) plus a pure-Rust Tcl *list*
// parser replacing `minitcl.Interpreter().parse_list`, which upstream uses in
// two places: variable validation for Tcl-style list/dict strings
// (config/variable.py:680, 722) and the `::env` array round-trip
// (common/tcl.py:123).
//
// Full PDK config.tcl evaluation shells out to `tclsh` (see `eval_env`) —
// user-approved design decision; a bundled driver script provides real Tcl
// semantics.

use indexmap::IndexMap;
use std::path::PathBuf;
use regex::Regex;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// `TclUtils.escape` (common/tcl.py:42-55): if the string can be parsed by
/// Tcl as a single token, return verbatim; otherwise double-quote with
/// backslash-escaped `$"[]` and newlines.
pub fn escape(s: &str) -> String {
    if s.is_empty() {
        return "\"\"".to_string();
    }
    // _find_unsafe = re.compile(r"[^\w@%+=:,./-]", re.ASCII)
    let unsafe_char = Regex::new(r"[^\w@%+=:,./-]").unwrap();
    if !unsafe_char.is_match(s) {
        return s.to_string();
    }
    let escapes = Regex::new(r#"([\\$"\[])"#).unwrap();
    let escaped = escapes.replace_all(s, "\\$1");
    escaped.replace('\n', "\\n").pipe_quoted()
}

trait PipeQuoted {
    fn pipe_quoted(self) -> String;
}

impl PipeQuoted for String {
    fn pipe_quoted(self) -> String {
        format!("\"{}\"", self)
    }
}

/// `TclUtils.join` (common/tcl.py:57-65).
pub fn join<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> String {
    items
        .into_iter()
        .map(|s| escape(s.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `TclUtils.value_to_tcl` (common/tcl.py:67-106). The Python version
/// handles dicts (as flat key/value Tcl lists), dataclasses, lists, enums,
/// bools (1/0), Decimals (forcing a `.0` so they don't parse back as ints),
/// ints and strings. The Rust version operates on the shared `Value` enum.
pub fn value_to_tcl(value: &super::value::Value) -> String {
    use super::value::Value;
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => {
            if *b {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        Value::Int(i) => i.to_string(),
        Value::Decimal(d) => {
            // ensure there's a .0 so it is not parsed as an int
            // (common/tcl.py:98-101)
            if d.is_integer() {
                format!("{:.1}", d.to_f64().unwrap_or(0.0))
            } else {
                d.to_string()
            }
        }
        Value::Str(s) => s.clone(),
        Value::Path(p) => p.as_str().to_string(),
        Value::List(items) => join(items.iter().map(value_to_tcl_for_join)),
        Value::Tuple(items) => join(items.iter().map(value_to_tcl_for_join)),
        Value::Dict(map) => {
            let flat = map
                .iter()
                .flat_map(|(k, v)| {
                    vec![
                        value_to_tcl(&Value::Str(k.clone())),
                        value_to_tcl(v),
                    ]
                })
                .collect::<Vec<_>>();
            join(flat)
        }
        Value::Dataclass(dc) => {
            // Dataclasses are treated as dicts (common/tcl.py:81-82).
            let flat = dc
                .fields()
                .into_iter()
                .flat_map(|(k, v)| {
                    vec![value_to_tcl(&Value::Str(k)), value_to_tcl(v)]
                })
                .collect::<Vec<_>>();
            join(flat)
        }
    }
}

fn value_to_tcl_for_join(v: &super::value::Value) -> String {
    value_to_tcl(v)
}

/// Parse a Tcl list into its elements. Faithful-enough implementation of the
/// subset exercised by `[array get ::env]` output and user-supplied
/// Tcl-style list strings: whitespace-separated elements, `{...}` braces for
/// elements containing whitespace, `"..."` quotes, with nesting inside
/// braces, and trailing backslash continuation.
pub fn parse_list(s: &str) -> Vec<String> {
    let mut elements = Vec::new();
    let mut chars = s.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut current = String::new();
        let mut brace_depth = 0usize;
        let mut in_quotes = false;
        while let Some(&c) = chars.peek() {
            match c {
                '{' if !in_quotes => {
                    brace_depth += 1;
                    // Leading braces that open an element are not included
                    // (Tcl semantics: braces group without interpolation).
                    if brace_depth > 1 {
                        current.push(c);
                    }
                    chars.next();
                }
                '}' if !in_quotes => {
                    if brace_depth == 0 {
                        // stray closing brace: treat as literal
                        current.push(c);
                        chars.next();
                    } else {
                        brace_depth -= 1;
                        chars.next();
                        if brace_depth == 0 {
                            break;
                        }
                        current.push(c);
                    }
                }
                '"' => {
                    in_quotes = !in_quotes;
                    if brace_depth > 0 {
                        current.push(c);
                    }
                    chars.next();
                    if !in_quotes && brace_depth == 0 {
                        break;
                    }
                }
                '\\' => {
                    chars.next();
                    if let Some(&next) = chars.peek() {
                        // Within braces, backslashes are literal except line
                        // continuation. Approximation kept simple.
                        if next == '\n' {
                            chars.next();
                            // line continuation: skip following whitespace
                            while matches!(chars.peek(), Some(c2) if c2.is_whitespace()) {
                                chars.next();
                            }
                        } else if brace_depth == 0 || in_quotes {
                            current.push(next);
                            chars.next();
                        } else {
                            current.push('\\');
                            current.push(next);
                            chars.next();
                        }
                    }
                }
                c if c.is_whitespace() && brace_depth == 0 && !in_quotes => {
                    chars.next();
                    break;
                }
                c => {
                    current.push(c);
                    chars.next();
                }
            }
        }
        elements.push(current);
    }
    elements
}

/// `TclUtils._eval_env_common` (common/tcl.py:108-129): sets `::env` members
/// from `env_in`, evaluates `tcl_in` (either inline code or a file), then
/// reads back the array as a flat list. Implemented by generating a driver
/// script and invoking `tclsh`.
pub fn eval_env(env_in: &IndexMap<String, super::value::Value>, tcl_code: &str) -> Result<IndexMap<String, String>, String> {
    eval_env_inner(env_in, EvalInput::Code(tcl_code))
}

pub fn eval_env_file(
    env_in: &IndexMap<String, super::value::Value>,
    tcl_file: &std::path::Path,
) -> Result<IndexMap<String, String>, String> {
    eval_env_inner(env_in, EvalInput::File(tcl_file.to_path_buf()))
}

enum EvalInput {
    Code(String),
    File(PathBuf),
}

fn eval_env_inner(
    env_in: &IndexMap<String, super::value::Value>,
    input: EvalInput,
) -> Result<IndexMap<String, String>, String> {
    let mut script = String::new();
    script.push_str("array unset ::env\n");
    for (key, value) in env_in {
        let _ = writeln!(
            script,
            "set ::env({}) {}",
            escape(key),
            escape(&value_to_tcl(value))
        );
    }
    match input {
        EvalInput::Code(code) => {
            script.push_str(code);
            script.push('\n');
        }
        EvalInput::File(path) => {
            let _ = writeln!(script, "source {}", escape(&path.to_string_lossy()));
        }
    }
    script.push_str("set _env_dict [array get ::env]\n");
    script.push_str("puts $_env_dict\n");

    run_tclsh(&script)
}

fn run_tclsh(script: &str) -> Result<IndexMap<String, String>, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let tclsh = crate::common::misc::find_tclsh().ok_or_else(|| {
        "tclsh is required to evaluate PDK configuration files but was not found in PATH. \
         On Linux/macOS install the Tcl package (e.g. `apt install tcl`); this is required \
         for PDK config evaluation."
            .to_string()
    })?;

    let mut child = Command::new(tclsh)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn tclsh: {e}"))?;

    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(script.as_bytes())
        .map_err(|e| format!("failed to write tclsh script: {e}"))?;

    let output = child.wait_with_output().map_err(|e| format!("tclsh failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        return Err(format!(
            "tclsh exited with {}: {}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        ));
    }

    // The last non-empty line is the array dump (everything before it may be
    // `puts` output from the evaluated config).
    let last_line = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .ok_or_else(|| format!("tclsh produced no output. stderr: {stderr}"))?;

    let parsed = parse_list(last_line);
    if parsed.len() % 2 != 0 {
        return Err(format!(
            "invalid ::env dump from tclsh: uneven number of components ({})",
            parsed.len()
        ));
    }
    let mut out = IndexMap::new();
    for pair in parsed.chunks(2) {
        out.insert(pair[0].clone(), pair[1].clone());
    }
    Ok(out)
}

/// Convenience used by tests and callers with simple string env values.
pub fn eval_env_strings(
    env_in: &BTreeMap<String, String>,
    tcl_code: &str,
) -> Result<IndexMap<String, String>, String> {
    let mut map = IndexMap::new();
    for (k, v) in env_in {
        map.insert(k.clone(), super::value::Value::Str(v.clone()));
    }
    eval_env(&map, tcl_code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(escape(""), "\"\"");
        assert_eq!(escape("hello"), "hello");
        assert_eq!(escape("hello world"), "\"hello world\"");
        assert_eq!(escape("a$b"), "\"a\\$b\"");
        assert_eq!(escape("a[b]"), "\"a\\[b\\]\"");
        assert_eq!(escape("a\"b"), "\"a\\\"b\"");
        assert_eq!(escape("a\nb"), "\"a\\nb\"");
    }

    #[test]
    fn join_list() {
        assert_eq!(join(["a", "b c"]), "a \"b c\"");
        assert_eq!(join(Vec::<String>::new()), "");
    }

    #[test]
    fn list_parsing() {
        assert_eq!(parse_list("a b c"), vec!["a", "b", "c"]);
        assert_eq!(parse_list("a {b c} d"), vec!["a", "b c", "d"]);
        assert_eq!(parse_list("a \"b c\" d"), vec!["a", "b c", "d"]);
        assert_eq!(parse_list("{a {b c}} d"), vec!["a {b c}", "d"]);
        assert_eq!(parse_list("a trailing "), vec!["a", "trailing"]);
        assert_eq!(parse_list(""), Vec::<String>::new());
    }

    #[test]
    fn value_to_tcl_decimal() {
        use rust_decimal::Decimal;
        let v = super::super::value::Value::Decimal(Decimal::from(10));
        assert_eq!(value_to_tcl(&v), "10.0");
    }
}
