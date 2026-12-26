// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/toolbox.py`. Full step-framework wiring lands in
// phase 5; the corner-filtering helpers live here as they have no
// step-framework dependency.

use crate::common::filter::Filter;
use crate::common::types::Path;
use crate::common::value::Value;
use indexmap::IndexMap;

/// `Toolbox.filter_views` (toolbox.py:79-108): enumerate all views matching
/// the default (or explicit) timing corner from a corner→views mapping.
pub fn filter_views(
    config: &IndexMap<String, Value>,
    views_by_corner: &IndexMap<String, Value>,
    timing_corner: Option<&str>,
) -> Result<Vec<Path>, String> {
    let corner = match timing_corner {
        Some(c) => c.to_string(),
        None => config
            .get("DEFAULT_CORNER")
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .ok_or("DEFAULT_CORNER not set in configuration")?,
    };
    let mut result = Vec::new();
    let filter = Filter::new(views_by_corner.keys().map(|k| k.as_str()));
    for key in filter.get_matching_wildcards(&corner) {
        let value = &views_by_corner[&key];
        match value {
            Value::Path(p) => result.push(p.clone()),
            Value::Str(s) => result.push(Path::from(s.clone())),
            Value::List(items) | Value::Tuple(items) => {
                for item in items {
                    match item {
                        Value::Path(p) => result.push(p.clone()),
                        Value::Str(s) => result.push(Path::from(s.clone())),
                        other => return Err(format!("invalid view value: {other:?}")),
                    }
                }
            }
            other => return Err(format!("invalid view value: {other:?}")),
        }
    }
    Ok(result)
}
