// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/metrics/` (metric.py, library.py, util.py,
// compare.py): METRICS2.1-style metrics — the static metric table, modifier
// parsing, aggregation, comparison and the Markdown diff renderer.

use crate::common::filter::Filter;
use crate::common::value::{Dec, Value};
use indexmap::IndexMap;
use std::sync::LazyLock;

/// A `(start, reducer)` pair (metric.py:27-31).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aggregator {
    Sum,
    Min,
    Max,
}

impl Aggregator {
    pub fn start(&self) -> Dec {
        match self {
            Aggregator::Sum => Dec::ZERO,
            Aggregator::Min => Dec::Inf,
            Aggregator::Max => Dec::NegInf,
        }
    }

    /// `aggregation_fn([current, value])`.
    pub fn apply(&self, current: Dec, value: Dec) -> Dec {
        match self {
            Aggregator::Sum => current.add(&value),
            Aggregator::Min => current.min(value),
            Aggregator::Max => current.max(value),
        }
    }
}

/// `Metric` (metric.py:88-117).
#[derive(Debug, Clone)]
pub struct Metric {
    pub name: &'static str,
    pub aggregator: Option<Aggregator>,
    pub higher_is_better: Option<bool>,
    pub dont_aggregate: &'static [&'static str],
    pub critical: bool,
}

/// `MetricComparisonResult` (metric.py:34-61).
#[derive(Debug, Clone)]
pub struct MetricComparisonResult {
    pub metric_name: String,
    pub gold: Value,
    pub new: Value,
    /// `None` iff `new - gold` is not a valid number.
    pub delta: Option<Dec>,
    /// `None` iff `delta` is `None` or gold is zero.
    pub delta_pct: Option<Dec>,
    /// `None` if `delta` is `None` or the metric has no `higher_is_better`.
    pub better: Option<bool>,
    pub critical: bool,
    pub significant_figures: usize,
}

impl MetricComparisonResult {
    /// `is_changed` (metric.py:62-63).
    pub fn is_changed(&self) -> bool {
        (self.delta.map(|d| d != Dec::ZERO).unwrap_or(false)) || !self.gold.py_eq(&self.new)
    }

    /// `format_values` (metric.py:65-85) → `(before, after, delta)`.
    pub fn format_values(&self) -> (String, String, String) {
        let sig = self.significant_figures;
        let scalar = |v: &Value| -> String {
            match v {
                // floats/Decimals print with fixed significant figures
                Value::Decimal(d) => format_fixed(d, sig),
                other => other.py_str(),
            }
        };
        let before_str = scalar(&self.gold);
        let after_str = scalar(&self.new);

        let mut delta_str = "N/A".to_string();
        if let Some(delta) = self.delta {
            // str(round(delta, 6)), overridden for Decimals by a fixed-
            // significant-figures rendering (metric.py:76-78).
            delta_str = format_fixed(&delta.round_dp(6), sig);
            if let Some(pct) = self.delta_pct {
                let mut pct_str = format_fixed(&pct, sig);
                if pct > Dec::ZERO {
                    pct_str = format!("+{pct_str}");
                }
                delta_str = format!("{delta_str} ({pct_str}%)");
            }
        }
        (before_str, after_str, delta_str)
    }
}

/// `f"{value:.{sig}f}"` for a Decimal.
fn format_fixed(d: &Dec, sig: usize) -> String {
    if d.is_finite() {
        format!("{d:.sig$}")
    } else {
        d.to_string()
    }
}

impl Metric {
    /// `modified_name` (metric.py:123-128).
    pub fn modified_name(&self, modifiers: &IndexMap<String, String>) -> String {
        let mut parts = vec![self.name.to_string()];
        for (k, v) in modifiers {
            parts.push(format!("{k}:{v}"));
        }
        parts.join("__")
    }

    /// `compare` (metric.py:130-191).
    pub fn compare(
        &self,
        gold: &Value,
        new: &Value,
        significant_figures: usize,
        modifiers: &IndexMap<String, String>,
    ) -> Result<MetricComparisonResult, String> {
        let mut delta = None;
        let mut delta_pct = None;
        let mut better = None;
        let gold_num = gold.as_decimal();
        let new_num = new.as_decimal();

        // is_real_number: a number that is finite
        let both_real = match (gold_num, new_num) {
            (Some(g), Some(n)) => g.is_finite() && n.is_finite(),
            _ => false,
        };

        if both_real {
            let (g, n) = (gold_num.unwrap(), new_num.unwrap());
            let d = n.sub(&g);
            delta = Some(d);

            if g.is_zero() {
                if n.is_zero() {
                    delta_pct = Some(Dec::ZERO);
                }
            } else {
                let mut p = d.div(&g).mul(&Dec::from_i64(100));
                if p == Dec::ZERO {
                    p = Dec::ZERO; // fix negative zero (metric.py:164-165)
                }
                delta_pct = Some(p);
            }

            if let Some(hib) = self.higher_is_better {
                better = Some(match d.partial_cmp_dec(&Dec::ZERO) {
                    Some(std::cmp::Ordering::Greater) | Some(std::cmp::Ordering::Equal) => hib,
                    Some(std::cmp::Ordering::Less) => !hib,
                    None => false,
                });
            }
        } else if self.higher_is_better.is_some() {
            if gold_num.is_none() {
                return Err(format!(
                    "'{}' is not a number for metric {} with non-None 'higher_is_better' field",
                    gold.py_str(),
                    self.name
                ));
            }
            if new_num.is_none() {
                return Err(format!(
                    "'{}' is not a number  for metric {} with non-None 'higher_is_better' field",
                    new.py_str(),
                    self.name
                ));
            }
        }

        let is_critical = self.critical && !gold.py_eq(new);
        Ok(MetricComparisonResult {
            metric_name: self.modified_name(modifiers),
            gold: gold.clone(),
            new: new.clone(),
            delta,
            delta_pct,
            better,
            critical: is_critical,
            significant_figures,
        })
    }
}

/// The static metric table (`metrics/library.py`).
pub static METRIC_LIBRARY: LazyLock<IndexMap<&'static str, Metric>> = LazyLock::new(|| {
    let mut m: IndexMap<&'static str, Metric> = IndexMap::new();
    // (name, aggregator, higher_is_better, dont_aggregate, critical)
    const TABLE: &[(&str, Option<Aggregator>, Option<bool>, &[&str], bool)] = &[
        // Area and Counts
        ("design__core__area", None, Some(false), &[], false),
        ("design__die__area", None, Some(false), &[], false),
        ("design__instance__area", None, Some(false), &[], false),
        ("design__instance__count", None, Some(false), &[], false),
        // Power
        ("ir__drop__avg", None, Some(false), &[], false),
        ("ir__drop__worst", Some(Aggregator::Max), Some(false), &[], false),
        ("ir__voltage__worst", Some(Aggregator::Min), Some(true), &[], false),
        ("design_powergrid__drop__average", None, Some(false), &[], false),
        ("design_powergrid__drop__worst", Some(Aggregator::Max), Some(false), &[], false),
        ("design_powergrid__voltage__worst", Some(Aggregator::Min), Some(true), &[], false),
        ("power__internal__total", Some(Aggregator::Sum), Some(false), &[], false),
        ("power__leakage__total", Some(Aggregator::Sum), Some(false), &[], false),
        ("power__switching__total", Some(Aggregator::Sum), Some(false), &[], false),
        ("power__total", Some(Aggregator::Sum), Some(false), &[], false),
        // Timing
        ("timing__hold_vio__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("timing__hold_r2r_vio__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("timing__setup_vio__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("timing__setup_r2r_vio__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("timing__hold__ws", Some(Aggregator::Min), Some(true), &[], false),
        ("timing__hold_r2r__ws", Some(Aggregator::Min), Some(true), &[], false),
        ("timing__setup__ws", Some(Aggregator::Min), Some(true), &[], false),
        ("timing__clock__fmax", Some(Aggregator::Min), Some(true), &[], false),
        ("timing__setup_r2r__ws", Some(Aggregator::Min), Some(true), &[], false),
        ("timing__hold__wns", Some(Aggregator::Min), Some(true), &[], true),
        ("timing__setup__wns", Some(Aggregator::Min), Some(true), &[], true),
        ("timing__hold__tns", Some(Aggregator::Min), Some(true), &[], true),
        ("timing__unannotated_net__count", Some(Aggregator::Max), Some(false), &[], false),
        (
            "timing__unannotated_net_filtered__count",
            Some(Aggregator::Max),
            Some(false),
            &[],
            false,
        ),
        ("timing__setup__tns", Some(Aggregator::Min), Some(true), &[], true),
        ("clock__skew__worst_hold", Some(Aggregator::Max), Some(false), &[], false),
        ("clock__skew__worst_setup", Some(Aggregator::Min), Some(true), &[], false),
        // Constraint Violation
        ("design__max_slew_violation__count", Some(Aggregator::Max), Some(false), &[], false),
        (
            "design__max_fanout_violation__count",
            Some(Aggregator::Max),
            Some(false),
            &[],
            false,
        ),
        ("design__max_cap_violation__count", Some(Aggregator::Max), Some(false), &[], false),
        // Placement and Routing
        ("route__wirelength", Some(Aggregator::Sum), Some(false), &["iter"], false),
        (
            "route__wirelength__estimated",
            Some(Aggregator::Sum),
            Some(false),
            &["iter"],
            false,
        ),
        ("route__wirelength__max", Some(Aggregator::Max), Some(false), &["iter"], false),
        (
            "route__antenna_violation__count",
            Some(Aggregator::Sum),
            Some(false),
            &["iter"],
            false,
        ),
        (
            "design__instance__displacement__max",
            Some(Aggregator::Max),
            Some(false),
            &[],
            false,
        ),
        (
            "design__instance__displacement__total",
            Some(Aggregator::Sum),
            Some(false),
            &[],
            false,
        ),
        ("design__instance__utilization", None, Some(true), &[], false),
        // Potential Issues
        ("design__lint_warning__count", Some(Aggregator::Sum), Some(false), &[], false),
        ("design__lint_error__count", Some(Aggregator::Sum), Some(false), &[], true),
        (
            "design__lint_timing_construct__count",
            Some(Aggregator::Sum),
            Some(false),
            &[],
            false,
        ),
        ("antenna__violating__nets", Some(Aggregator::Sum), Some(false), &[], false),
        ("antenna__violating__pins", Some(Aggregator::Sum), Some(false), &[], false),
        (
            "design__instance_unmapped__count",
            Some(Aggregator::Sum),
            Some(false),
            &[],
            true,
        ),
        ("design__disconnected_pin__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("design__inferred_latch__count", Some(Aggregator::Sum), Some(false), &[], false),
        ("design__violations", Some(Aggregator::Sum), Some(false), &[], false),
        ("design__xor_difference__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("route__drc_errors", Some(Aggregator::Sum), Some(false), &["iter"], true),
        ("magic__drc_error__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("magic__illegal_overlap__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("synthesis__check_error__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("design__lvs_error__count", Some(Aggregator::Sum), Some(false), &[], true),
        (
            "design__lvs_device_difference__count",
            Some(Aggregator::Sum),
            Some(false),
            &[],
            true,
        ),
        (
            "design__lvs_net_difference__count",
            Some(Aggregator::Sum),
            Some(false),
            &[],
            true,
        ),
        ("design__lvs_property_fail__count", Some(Aggregator::Sum), Some(false), &[], true),
        (
            "design__lvs_unmatched_device__count",
            Some(Aggregator::Sum),
            Some(false),
            &[],
            true,
        ),
        ("design__lvs_unmatched_net__count", Some(Aggregator::Sum), Some(false), &[], true),
        ("design__lvs_unmatched_pin__count", Some(Aggregator::Sum), Some(false), &[], true),
    ];
    for (name, aggregator, higher_is_better, dont_aggregate, critical) in TABLE {
        m.insert(
            name,
            Metric {
                name,
                aggregator: *aggregator,
                higher_is_better: *higher_is_better,
                dont_aggregate,
                critical: *critical,
            },
        );
    }
    m
});

pub fn metric_by_name(name: &str) -> Option<&'static Metric> {
    METRIC_LIBRARY.get(name)
}

/// `parse_metric_modifiers` (util.py:47-61): splits
/// `base__k1:v1__k2:v2` into `(base, {k1: v1, k2: v2})`, modifiers kept in
/// the order they appear in the name.
pub fn parse_metric_modifiers(metric_name: &str) -> (String, IndexMap<String, String>) {
    let mut parts: Vec<String> = metric_name.split("__").map(|s| s.to_string()).collect();
    let mut modifiers: IndexMap<String, String> = IndexMap::new();
    let mut order: Vec<(String, String)> = Vec::new();
    while parts
        .last()
        .map(|p| p.contains(':'))
        .unwrap_or(false)
    {
        let last = parts.pop().unwrap();
        let Some((key, value)) = last.split_once(':') else {
            break;
        };
        order.push((key.to_string(), value.to_string()));
    }
    for (k, v) in order.into_iter().rev() {
        modifiers.insert(k, v);
    }
    (parts.join("__"), modifiers)
}

/// `aggregate_metrics` (util.py:64-113) against the static metric table.
pub fn aggregate_metrics(input: &IndexMap<String, Value>) -> IndexMap<String, Value> {
    aggregate_metrics_with(input, None)
}

/// `aggregate_metrics` with an optional caller-supplied aggregator map
/// (`aggregator_by_metric`); the static table is the fallback, as upstream.
/// Non-numeric values for an aggregatable metric are skipped (upstream would
/// raise mid-flow).
pub fn aggregate_metrics_with(
    input: &IndexMap<String, Value>,
    aggregator_by_metric: Option<&IndexMap<String, Aggregator>>,
) -> IndexMap<String, Value> {
    let mut aggregated: IndexMap<String, Dec> = IndexMap::new();
    for (name, value) in input {
        let (metric_name, modifiers) = parse_metric_modifiers(name);
        if modifiers.is_empty() {
            continue; // final aggregate; don't double-represent in sums
        }

        let (aggregator, dont_aggregate): (Option<Aggregator>, &[&str]) =
            match aggregator_by_metric.and_then(|m| m.get(&metric_name)) {
                Some(custom) => (Some(*custom), &[] as &[&str]),
                None => match metric_by_name(&metric_name) {
                    Some(metric) => (metric.aggregator, metric.dont_aggregate),
                    None => (None, &[]),
                },
            };
        let Some(aggregator) = aggregator else {
            continue;
        };
        if modifiers
            .keys()
            .any(|k| dont_aggregate.contains(&k.as_str()))
        {
            continue;
        }
        let Some(v) = value.as_decimal() else {
            continue;
        };

        let mut name_so_far = metric_name.clone();
        for (modifier, modifier_value) in &modifiers {
            let current = aggregated
                .get(&name_so_far)
                .copied()
                .unwrap_or_else(|| aggregator.start());
            aggregated.insert(name_so_far.clone(), aggregator.apply(current, v));
            name_so_far = format!("{name_so_far}__{modifier}:{modifier_value}");
        }
    }

    let mut final_values = input.clone();
    for (k, v) in aggregated {
        final_values.insert(k, Value::Decimal(v));
    }
    final_values
}

/// `TableVerbosity` (util.py:34-44).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TableVerbosity {
    None = 0,
    Critical = 1,
    Worse = 2,
    Changed = 3,
    All = 4,
}

impl TableVerbosity {
    /// `cli.IntEnumChoice(TableVerbosity)`-style parsing (by name or value).
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_uppercase().as_str() {
            "NONE" | "0" => Some(Self::None),
            "CRITICAL" | "1" => Some(Self::Critical),
            "WORSE" | "2" => Some(Self::Worse),
            "CHANGED" | "3" => Some(Self::Changed),
            "ALL" | "4" => Some(Self::All),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MetricStatistics {
    pub better: usize,
    pub worse: usize,
    pub critical: usize,
    pub unchanged: usize,
}

/// `MetricDiff` (util.py:127-279).
pub struct MetricDiff {
    pub differences: Vec<MetricComparisonResult>,
}

impl MetricDiff {
    /// `from_metrics` (util.py:246-279).
    pub fn from_metrics(
        gold: &IndexMap<String, Value>,
        new: &IndexMap<String, Value>,
        significant_figures: usize,
        filter: Option<&Filter>,
    ) -> MetricDiff {
        let default = Filter::new(["*"]);
        let filter = filter.unwrap_or(&default);

        let mut sorted_names: Vec<&str> = new.keys().map(|s| s.as_str()).collect();
        sorted_names.sort();
        let mut differences = Vec::new();
        for metric in filter.filter(sorted_names) {
            let Some(g_value) = gold.get(metric) else {
                continue;
            };
            let (base_metric, modifiers) = parse_metric_modifiers(metric);
            let Some(metric_object) = metric_by_name(&base_metric) else {
                continue;
            };
            let n_value = &new[metric];
            // `if type(lhs) is not type(rhs): lhs = type(rhs)(lhs)` — coerce
            // gold to new's type. A failed coercion aborts upstream; here the
            // metric is skipped.
            let Some(lhs) = coerce_to_type_of(g_value, n_value) else {
                continue;
            };
            if let Ok(result) =
                metric_object.compare(&lhs, n_value, significant_figures, &modifiers)
            {
                differences.push(result);
            }
        }
        MetricDiff { differences }
    }

    /// `render_md` (util.py:159-227).
    pub fn render_md(&self, sort_by: &[&str], table_verbosity: TableVerbosity) -> String {
        if table_verbosity == TableVerbosity::None {
            return String::new();
        }

        let mut differences = self.differences.clone();
        if !sort_by.is_empty() {
            differences.sort_by_key(|x| sort_key(sort_by, &x.metric_name));
        }

        let mut critical = Vec::new();
        let mut worse = Vec::new();
        let mut changed = Vec::new();
        let mut remaining = Vec::new();

        for row in differences {
            if row.critical {
                critical.push(row);
            } else if row.better == Some(false) {
                worse.push(row);
            } else if row.is_changed() {
                changed.push(row);
            } else {
                remaining.push(row);
            }
        }

        let mut listed = Vec::new();
        if table_verbosity >= TableVerbosity::Critical {
            listed.extend(critical);
        }
        if table_verbosity >= TableVerbosity::Worse {
            listed.extend(worse);
        }
        if table_verbosity >= TableVerbosity::Changed {
            listed.extend(changed);
        }
        if table_verbosity >= TableVerbosity::All {
            listed.extend(remaining);
        }

        let pad = |s: &str, w: usize| -> String {
            // Python pads by code points.
            let n = s.chars().count();
            if n >= w {
                s.to_string()
            } else {
                format!("{s}{}", " ".repeat(w - n))
            }
        };

        let mut table = String::new();
        if !listed.is_empty() {
            table.push_str(&format!(
                "| {} | {} | {} | {} |\n| {} | {} | {} | {} |\n",
                pad("Metric", 70),
                pad("Before", 10),
                pad("After", 10),
                pad("Delta", 20),
                pad("-", 70),
                pad("-", 10),
                pad("-", 10),
                pad("-", 20)
            ));
            for row in &listed {
                let (before, after, delta) = row.format_values();
                let mut emoji = "";
                if let Some(better) = row.better {
                    emoji = if better { " ⭕" } else { " ❗" };
                }
                if row.critical && row.is_changed() {
                    emoji = " ‼️";
                }
                table.push_str(&format!(
                    "| {} | {} | {} | {} |\n",
                    pad(&row.metric_name, 70),
                    pad(&before, 10),
                    pad(&after, 10),
                    pad(&format!("{delta}{emoji}"), 20)
                ));
            }
        }
        table
    }

    /// `stats` (util.py:229-244).
    pub fn stats(&self) -> MetricStatistics {
        let mut stats = MetricStatistics::default();
        for row in &self.differences {
            if !row.is_changed() {
                stats.unchanged += 1;
            } else if let Some(better) = row.better {
                if better {
                    stats.better += 1;
                } else {
                    stats.worse += 1;
                }
            }
            if row.critical {
                stats.critical += 1;
            }
        }
        stats
    }
}

/// `type(rhs)(lhs)` for the JSON-level types in play.
fn coerce_to_type_of(lhs: &Value, rhs: &Value) -> Option<Value> {
    if std::mem::discriminant(lhs) == std::mem::discriminant(rhs) {
        return Some(lhs.clone());
    }
    match rhs {
        Value::Int(_) => match lhs {
            Value::Decimal(d) => d.to_i64().map(Value::Int), // int() truncates
            Value::Str(s) => s.trim().parse::<i64>().ok().map(Value::Int),
            _ => None,
        },
        Value::Decimal(_) => match lhs {
            Value::Int(i) => Some(Value::Decimal(Dec::from_i64(*i))),
            Value::Str(s) => Dec::from_str_exact(s.trim()).map(Value::Decimal),
            _ => None,
        },
        Value::Str(_) => match lhs {
            Value::Str(_) | Value::Path(_) => Some(lhs.clone()),
            Value::Int(_) | Value::Decimal(_) | Value::Bool(_) => Some(Value::Str(lhs.py_str())),
            _ => None,
        },
        Value::Bool(_) => match lhs {
            Value::Int(i) => Some(Value::Bool(*i != 0)),
            Value::Bool(_) => Some(lhs.clone()),
            _ => None,
        },
        _ => Some(lhs.clone()),
    }
}

/// `_key_from_metrics` (util.py:116-124): sort key with `""` meaning the
/// metric base.
fn sort_key(fields: &[&str], metric: &str) -> Vec<String> {
    let (base, modifiers) = parse_metric_modifiers(metric);
    fields
        .iter()
        .map(|f| {
            if f.is_empty() {
                base.clone()
            } else {
                modifiers.get(*f).cloned().unwrap_or_default()
            }
        })
        .collect()
}

/// `default_filter_set` (compare.py:25-38).
pub const DEFAULT_FILTER_SET: [&str; 12] = [
    "design__*__area",
    "design__max_*",
    "design__lvs_error__count",
    "antenna__violating*",
    "clock__*",
    "ir__*",
    "power__*",
    "timing__*_vio__*",
    "timing*wns*",
    "timing*tns*",
    "*error*",
    "!*__iter:*",
];

/// `compare_metric_directories` (compare.py:53-153): compares
/// `{pdk}-{scl}-{design}.metrics.json` files across two directories.
/// Returns `(summary_report, tables)`.
pub fn compare_metric_directories(
    filter_wildcards: &[String],
    table_verbosity: TableVerbosity,
    path_a: &std::path::Path,
    path_b: &std::path::Path,
    significant_figures: usize,
) -> Result<(String, String), String> {
    type Design = (String, String, String);

    let add_designs = |in_dir: &std::path::Path,
                       to_set: &mut std::collections::BTreeSet<Design>|
     -> Result<(), String> {
        for entry in std::fs::read_dir(in_dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let basename = entry.file_name().to_string_lossy().to_string();
            let Some(stem) = basename.strip_suffix(".metrics.json") else {
                continue;
            };
            // rsplit("-", 2): ihp-sg13g2 contains a "-" (compare.py:70-77)
            let parts: Vec<&str> = stem.rsplitn(3, '-').collect();
            if parts.len() != 3 {
                return Err(format!(
                    "Invalid filename {stem}: not in the format {{pdk}}-{{scl}}-{{design_name}}"
                ));
            }
            let (design, scl, pdk) = (parts[0], parts[1], parts[2]);
            to_set.insert((pdk.to_string(), scl.to_string(), design.to_string()));
        }
        Ok(())
    };

    let mut a: std::collections::BTreeSet<Design> = Default::default();
    let mut b: std::collections::BTreeSet<Design> = Default::default();
    add_designs(path_a, &mut a)?;
    add_designs(path_b, &mut b)?;

    let joined = |t: &(String, String, String)| format!("{}/{}/{}", t.0, t.1, t.2);

    let mut difference_report = String::new();
    for tup in b.difference(&a) {
        difference_report.push_str(&format!(
            "* Results for a new test, `{}`, detected.\n",
            joined(tup)
        ));
    }
    for tup in a.difference(&b) {
        difference_report.push_str(&format!(
            "* ‼️ Results for `{}` appear to be missing!\n",
            joined(tup)
        ));
    }

    let mut final_filters: Vec<String> = Vec::new();
    for wildcard in filter_wildcards {
        if wildcard == "DEFAULT" {
            final_filters.extend(DEFAULT_FILTER_SET.iter().map(|s| s.to_string()));
        } else {
            final_filters.push(wildcard.clone());
        }
    }
    let filter = Filter::new(final_filters);

    let mut critical_change_report = String::new();
    let mut tables = String::new();
    let mut total_critical = 0usize;

    for tup in a.intersection(&b) {
        let (pdk, scl, design) = tup;
        let fname = format!("{pdk}-{scl}-{design}.metrics.json");
        let load = |dir: &std::path::Path| -> Result<IndexMap<String, Value>, String> {
            let v = crate::common::serialize::json_loadp(dir.join(&fname))
                .map_err(|e| format!("{fname}: {e}"))?;
            // metrics values are scalars; nested containers are compared as-is
            Ok(v.as_dict().cloned().unwrap_or_default())
        };
        let gold = load(path_a)?;
        let new = load(path_b)?;

        let diff = MetricDiff::from_metrics(&gold, &new, significant_figures, Some(&filter));
        let stats = diff.stats();
        total_critical += stats.critical;
        let key = joined(tup);
        if stats.critical > 0 {
            critical_change_report.push_str(&format!("  * `{key}` \n"));
        }
        if table_verbosity != TableVerbosity::None {
            let rendered = diff.render_md(&["corner", ""], table_verbosity);
            if !rendered.trim().is_empty() {
                tables.push_str(&format!(
                    "<details><summary><code>{key}</code></summary>\n{rendered}\n</details>\n\n"
                ));
            }
        }
    }

    let critical_change_report = if total_critical == 0 {
        format!(
            "* No changes to critical metrics were detected in analyzed designs.\n{critical_change_report}"
        )
    } else {
        format!(
            "* **Changes to critical metrics were detected in the following designs:**\n{critical_change_report}"
        )
    };

    let mut report = String::new();
    report.push_str(&difference_report);
    report.push_str(&critical_change_report);

    Ok((report, tables.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> Value {
        Value::Decimal(Dec::from_str_exact(s).unwrap())
    }

    #[test]
    fn modifiers() {
        let (base, mods) = parse_metric_modifiers("timing__setup__ws__corner:ss_100C_1v60");
        assert_eq!(base, "timing__setup__ws");
        assert_eq!(mods.get("corner").unwrap(), "ss_100C_1v60");

        let (base, mods) = parse_metric_modifiers("route__wirelength__corner:nom__iter:3");
        assert_eq!(base, "route__wirelength");
        assert_eq!(mods.keys().collect::<Vec<_>>(), vec!["corner", "iter"]);
    }

    #[test]
    fn aggregation_sums_and_min() {
        let mut input = IndexMap::new();
        input.insert("timing__setup_vio__count__corner:ss".into(), Value::Int(3));
        input.insert("timing__setup_vio__count__corner:ff".into(), Value::Int(4));
        input.insert("timing__setup__ws__corner:ss".into(), dec("-0.5"));
        input.insert("timing__setup__ws__corner:ff".into(), dec("Infinity"));
        // dont_aggregate=["iter"]
        input.insert("route__wirelength__iter:1".into(), Value::Int(100));
        // final aggregates are not double-counted
        input.insert("timing__setup_vio__count".into(), Value::Int(999));
        let out = aggregate_metrics(&input);
        assert_eq!(out["timing__setup_vio__count"], dec("7"));
        assert_eq!(out["timing__setup__ws"], dec("-0.5"));
        assert!(!out.contains_key("route__wirelength"));
        assert_eq!(out["timing__setup_vio__count__corner:ss"], Value::Int(3));
    }

    #[test]
    fn library_lookup() {
        assert!(!metric_by_name("design__instance__area").unwrap().critical);
        assert!(metric_by_name("route__drc_errors").unwrap().critical);
        assert_eq!(
            metric_by_name("route__wirelength").unwrap().dont_aggregate,
            &["iter"]
        );
    }

    #[test]
    fn compare_basic() {
        let m = metric_by_name("design__instance__area").unwrap();
        let r = m
            .compare(&dec("100"), &dec("90"), 3, &IndexMap::new())
            .unwrap();
        assert_eq!(r.better, Some(true)); // lower area is better
        assert_eq!(r.delta, Some(Dec::from_i64(-10)));
        assert_eq!(r.delta_pct, Some(Dec::from_str_exact("-10").unwrap()));
        assert!(r.is_changed());

        // no-path slack: Infinity on both sides is not a change
        let m = metric_by_name("timing__setup__ws").unwrap();
        let r = m
            .compare(&dec("Infinity"), &dec("Infinity"), 3, &IndexMap::new())
            .unwrap();
        assert_eq!(r.delta, None);
        assert!(!r.is_changed());
    }

    #[test]
    fn critical_count_change() {
        let m = metric_by_name("magic__drc_error__count").unwrap();
        let r = m
            .compare(&Value::Int(0), &Value::Int(3), 4, &IndexMap::new())
            .unwrap();
        assert!(r.critical && r.is_changed());
        let (b, a, d) = r.format_values();
        assert_eq!((b.as_str(), a.as_str()), ("0", "3"));
        assert!(d.starts_with("3"), "{d}");
    }

    #[test]
    fn diff_from_metrics_coerces_types() {
        let mut gold = IndexMap::new();
        let mut new = IndexMap::new();
        gold.insert("design__instance__area".into(), Value::Int(100));
        new.insert("design__instance__area".into(), dec("100.0"));
        new.insert("unknown__metric__corner:x".into(), Value::Int(1));
        let diff = MetricDiff::from_metrics(&gold, &new, 4, None);
        assert_eq!(diff.differences.len(), 1);
        assert_eq!(diff.stats().unchanged, 1);
    }

    #[test]
    fn render_md_table() {
        let m = metric_by_name("magic__drc_error__count").unwrap();
        let row = m
            .compare(&Value::Int(0), &Value::Int(2), 4, &IndexMap::new())
            .unwrap();
        let diff = MetricDiff {
            differences: vec![row],
        };
        let table = diff.render_md(&["corner", ""], TableVerbosity::All);
        assert!(table.starts_with("| Metric"), "{table}");
        assert!(table.contains("magic__drc_error__count"));
        assert!(table.contains("‼️"));
    }
}
