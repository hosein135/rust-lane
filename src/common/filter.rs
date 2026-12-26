// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/misc.py`'s `Filter` (misc.py:295-360): wildcard
// allow/deny filtering with `fnmatch` semantics (case-insensitive on
// Windows, case-sensitive on POSIX — mirrored from Python's fnmatch).

use globset::{GlobBuilder, GlobMatcher};

#[derive(Clone)]
struct Wildcard {
    pattern: String,
    matcher: GlobMatcher,
}

fn compile(pattern: &str) -> Wildcard {
    // Python fnmatch translates to a case-insensitive glob on Windows and a
    // case-sensitive one elsewhere.
    let case_insensitive = cfg!(windows);
    let matcher = GlobBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .literal_separator(false)
        .build()
        .expect("invalid wildcard")
        .compile_matcher();
    Wildcard {
        pattern: pattern.to_string(),
        matcher,
    }
}

/// Encapsulates wildcard-based filtering; `!`-prefixed wildcards deny.
#[derive(Clone, Default)]
pub struct Filter {
    allow: Vec<Wildcard>,
    deny: Vec<Wildcard>,
}

impl Filter {
    pub fn new<I, S>(filters: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut allow = Vec::new();
        let mut deny = Vec::new();
        for filter in filters {
            let filter = filter.as_ref();
            if let Some(rest) = filter.strip_prefix('!') {
                deny.push(compile(rest));
            } else {
                allow.push(compile(filter));
            }
        }
        Self { allow, deny }
    }

    /// `get_matching_wildcards` (misc.py:315-327): all allow wildcards
    /// matching `input`, plus all deny wildcards *not* matching `input`.
    pub fn get_matching_wildcards(&self, input: &str) -> Vec<String> {
        let mut out = Vec::new();
        for w in &self.allow {
            if w.matcher.is_match(input) {
                out.push(w.pattern.clone());
            }
        }
        for w in &self.deny {
            if !w.matcher.is_match(input) {
                out.push(w.pattern.clone());
            }
        }
        out
    }

    /// `match` (misc.py:329-345).
    pub fn matches(&self, input: &str) -> bool {
        let mut allowed = false;
        for w in &self.allow {
            if w.matcher.is_match(input) {
                allowed = true;
                break;
            }
        }
        for w in &self.deny {
            if w.matcher.is_match(input) {
                allowed = false;
                break;
            }
        }
        allowed
    }

    /// `filter` (misc.py:347-360).
    pub fn filter<'a, I: IntoIterator<Item = &'a str>>(&self, inputs: I) -> Vec<&'a str> {
        inputs.into_iter().filter(|i| self.matches(i)).collect()
    }
}

impl<'a, I, S> From<I> for Filter
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    fn from(filters: I) -> Self {
        Self::new(filters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_deny() {
        let f = Filter::new(["Checker.*", "!Checker.Lint*"]);
        assert!(f.matches("Checker.TrDRC"));
        assert!(!f.matches("Checker.LintErrors"));
        assert!(!f.matches("OpenROAD.CTS"));
    }

    #[test]
    fn matching_wildcards_list() {
        let f = Filter::new(["nom_*", "min_*"]);
        let matched = f.get_matching_wildcards("nom_tt_025C_1v80");
        assert_eq!(matched, vec!["nom_*"]);
    }

    #[test]
    fn deny_wildcards_reported_when_not_matching() {
        let f = Filter::new(["nom_*", "!min_*"]);
        let matched = f.get_matching_wildcards("nom_tt_025C_1v80");
        assert_eq!(matched, vec!["nom_*", "min_*"]);
    }
}
