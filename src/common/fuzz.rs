// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Pure-Rust replacement for the two RapidFuzz operations LibreLane uses
// (flows/sequential.py:294-300):
//
// * `process.extractOne(query, choices, scorer=fuzz.partial_ratio,
//   score_cutoff=80, processor=utils.default_process)` — used to produce
//   "Did you mean" suggestions for step IDs.
//
// Since the result is only ever used as a suggestion (or, behind an
// explicitly risky env flag, as a fallback match), a Levenshtein-based
// partial-ratio is sufficient fidelity; a C++-binding dependency was
// deliberately avoided.

/// `rapidfuzz.utils.default_process`: trim + collapse whitespace + lowercase.
pub fn default_process(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Levenshtein edit distance between two strings (chars, not bytes).
fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = usize::min(
                usize::min(cur[j] + 1, prev[j + 1] + 1),
                prev[j] + usize::from(ca != cb),
            );
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// RapidFuzz `fuzz.ratio`: normalized Levenshtein similarity in 0..=100.
pub fn ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 100.0;
    }
    let dist = levenshtein(&a, &b);
    let max_len = a.len().max(b.len());
    (1.0 - dist as f64 / max_len as f64) * 100.0
}

/// RapidFuzz `fuzz.partial_ratio`: the best `ratio` of the shorter string
/// against any window of the longer string.
pub fn partial_ratio(a: &str, b: &str) -> f64 {
    let (short, long) = {
        let ac: Vec<char> = a.chars().collect();
        let bc: Vec<char> = b.chars().collect();
        if ac.len() <= bc.len() {
            (ac, bc)
        } else {
            (bc, ac)
        }
    };
    if short.is_empty() {
        return 100.0;
    }
    if long.is_empty() {
        return 0.0;
    }
    let mut best = 0.0f64;
    // Sliding window of the short string's length over the long string.
    for start in 0..=(long.len() - short.len()) {
        let window: String = long[start..start + short.len()].iter().collect();
        let r = ratio(&short.iter().collect::<String>(), &window);
        if r > best {
            best = r;
        }
        if best >= 100.0 {
            break;
        }
    }
    // Also compare against the full long string, matching rapidfuzz's
    // behavior for contained queries.
    let full: String = long.iter().collect();
    let r = ratio(&short.iter().collect::<String>(), &full);
    if r > best {
        best = r;
    }
    best
}

/// `process.extractOne` with `fuzz.partial_ratio` semantics over string
/// choices: returns the best `(choice, score)` above `score_cutoff`.
pub fn extract_one<'a, I: IntoIterator<Item = &'a str>>(
    query: &str,
    choices: I,
    score_cutoff: f64,
) -> Option<(&'a str, f64)> {
    let processed_query = default_process(query);
    let mut best: Option<(&'a str, f64)> = None;
    for choice in choices {
        let processed = default_process(choice);
        let score = partial_ratio(&processed_query, &processed);
        if score >= score_cutoff && best.map(|(_, s)| score > s).unwrap_or(true) {
            best = Some((choice, score));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_ratio_semantics() {
        // identical → 100
        assert_eq!(partial_ratio("abc", "abc"), 100.0);
        // contained → 100
        assert_eq!(partial_ratio("res", "timing__resizer"), 100.0);
        // typos score high
        assert!(partial_ratio("openroad.cts", "openroad.cts1") > 90.0);
        // unrelated score low
        assert!(partial_ratio("magic.drc", "netgen.lvs") < 60.0);
    }

    #[test]
    fn extract_one_cutoff() {
        let choices = ["OpenROAD.CTS", "OpenROAD.RCX", "Netgen.LVS"];
        let (match_, score) = extract_one("OpenROAD.CTS1", choices.iter().copied(), 80.0).unwrap();
        assert_eq!(match_, "OpenROAD.CTS");
        assert!(score >= 80.0);
        assert!(extract_one("zzzzzz", choices.iter().copied(), 80.0).is_none());
    }
}
