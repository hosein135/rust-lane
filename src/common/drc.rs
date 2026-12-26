// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/drc.py`: a primitive database representing DRC
// violations, with parsers for OpenROAD, Magic report and Magic feedback
// formats, and a KLayout-compatible XML writer (replacing lxml).

use crate::common::value::Value;
use rust_decimal::Decimal;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};

#[derive(Debug, Clone, Serialize)]
pub struct BoundingBox {
    pub llx: Decimal,
    pub lly: Decimal,
    pub urx: Decimal,
    pub ury: Decimal,
    pub info: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Violation {
    /// (layer, rule) pairs
    pub rules: Vec<(String, String)>,
    pub description: String,
    pub bounding_boxes: Vec<BoundingBox>,
}

impl Violation {
    pub fn layer(&self) -> &str {
        &self.rules[0].0
    }

    pub fn rule(&self) -> &str {
        &self.rules[0].1
    }

    pub fn category_name(&self) -> String {
        format!("{}.{}", self.layer(), self.rule())
    }
}

impl BoundingBox {
    fn to_value(&self) -> Value {
        let mut map = indexmap::IndexMap::new();
        map.insert("llx".into(), Value::Decimal(self.llx));
        map.insert("lly".into(), Value::Decimal(self.lly));
        map.insert("urx".into(), Value::Decimal(self.urx));
        map.insert("ury".into(), Value::Decimal(self.ury));
        map.insert(
            "info".into(),
            self.info
                .as_ref()
                .map(|s| Value::Str(s.clone()))
                .unwrap_or(Value::Null),
        );
        Value::Dict(map)
    }
}

impl Violation {
    fn to_value(&self) -> Value {
        let mut map = indexmap::IndexMap::new();
        map.insert(
            "rules".into(),
            Value::List(
                self.rules
                    .iter()
                    .map(|(l, r)| {
                        Value::List(vec![Value::Str(l.clone()), Value::Str(r.clone())])
                    })
                    .collect(),
            ),
        );
        map.insert("description".into(), Value::Str(self.description.clone()));
        map.insert(
            "bounding_boxes".into(),
            Value::List(self.bounding_boxes.iter().map(|b| b.to_value()).collect()),
        );
        Value::Dict(map)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DRC {
    pub module: String,
    pub violations: BTreeMap<String, Violation>,
}

impl DRC {
    pub fn to_value(&self) -> Value {
        let mut map = indexmap::IndexMap::new();
        map.insert("module".into(), Value::Str(self.module.clone()));
        map.insert(
            "violations".into(),
            Value::Dict(
                self.violations
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_value()))
                    .collect(),
            ),
        );
        Value::Dict(map)
    }

    /// `dumps` (drc.py:280-284): JSON via the Value encoder.
    pub fn dumps(&self) -> String {
        crate::common::serialize::json_dumps(&self.to_value(), None)
    }

    /// `from_openroad` (drc.py:72-139).
    pub fn from_openroad(
        report: impl BufRead,
        module: &str,
    ) -> Result<(DRC, usize), String> {
        let re_violation = regex::Regex::new(r"violation type: (.*)$").unwrap();
        let re_src = regex::Regex::new(r"srcs: (\S+)( (\S+))?").unwrap();
        let re_bbox = regex::Regex::new(
            r"bbox = \((\S+), (\S+)\) - \((\S+), (\S+)\) on Layer (\S+)",
        )
        .unwrap();

        #[derive(PartialEq)]
        enum State {
            VioType,
            Src,
            Bbox,
        }

        let mut bbox_count = 0usize;
        let mut violations: BTreeMap<String, Violation> = BTreeMap::new();
        let mut state = State::VioType;
        let mut vio_type = String::new();
        let mut src1 = String::new();
        let mut src2 = String::new();

        for line in report.lines() {
            let line = line.map_err(|e| e.to_string())?;
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match state {
                State::VioType => {
                    let caps = re_violation.captures(line).ok_or_else(|| {
                        format!("Error while parsing drc report file: Could not match violation line '{line}'")
                    })?;
                    vio_type = caps.get(1).map(|m| m.as_str().to_string()).unwrap_or_default();
                    state = State::Src;
                }
                State::Src => {
                    let caps = re_src.captures(line).ok_or_else(|| {
                        format!("Error while parsing drc report file: Could not match source line '{line}'")
                    })?;
                    src1 = caps.get(1).map(|m| m.as_str().to_string()).unwrap_or_default();
                    src2 = caps.get(3).map(|m| m.as_str().to_string()).unwrap_or_default();
                    state = State::Bbox;
                }
                State::Bbox => {
                    let caps = re_bbox.captures(line).ok_or_else(|| {
                        format!("Error while parsing drc report file: Could not match bbox line '{line}'")
                    })?;
                    let num = |i: usize| -> Result<Decimal, String> {
                        Decimal::from_str_exact(caps.get(i).unwrap().as_str())
                            .map_err(|e| format!("invalid coordinate: {e}"))
                    };
                    let bbox = BoundingBox {
                        llx: num(1)?,
                        lly: num(2)?,
                        urx: num(3)?,
                        ury: num(4)?,
                        info: Some(format!("{src1} to {src2}")),
                    };
                    let layer = caps.get(5).unwrap().as_str().to_string();
                    bbox_count += 1;
                    let entry = violations
                        .entry(vio_type.clone())
                        .or_insert_with(|| Violation {
                            rules: vec![(layer, vio_type.clone())],
                            description: vio_type.clone(),
                            bounding_boxes: Vec::new(),
                        });
                    entry.bounding_boxes.push(bbox);
                    state = State::VioType;
                }
            }
        }

        Ok((DRC {
            module: module.to_string(),
            violations,
        }, bbox_count))
    }

    /// `from_magic` (drc.py:141-223).
    pub fn from_magic(report: impl BufRead) -> Result<(DRC, usize), String> {
        const MAGIC_SPLIT_LINE: &str = "----------------------------------------";
        let rule_line_parser = regex::Regex::new(r"^(.+?)(?:\s*\((.+)\))?$").unwrap();
        let rule_rx = regex::Regex::new(r"([\w\-]+)\.([\w\-]+)").unwrap();

        #[derive(PartialEq, PartialOrd)]
        enum State {
            Drc = 0,
            Data = 1,
            Header = 10,
        }

        let mut violations: BTreeMap<String, Violation> = BTreeMap::new();
        let mut violation: Option<Violation> = None;
        let mut state = State::Header;
        let mut module = "UNKNOWN".to_string();
        let mut counter = 0usize;
        let mut bbox_count = 0usize;

        for (i, line) in report.lines().enumerate() {
            let line = line.map_err(|e| e.to_string())?;
            let line = line.trim().to_string();
            if line.contains("[INFO]") || line.is_empty() {
                continue;
            }

            if line.contains(MAGIC_SPLIT_LINE) {
                if state > State::Drc {
                    violation = None;
                    state = State::Drc;
                } else {
                    state = State::Data;
                }
            } else if state == State::Header {
                module = line;
            } else if state == State::Drc {
                let caps = rule_line_parser
                    .captures(&line)
                    .ok_or("universal regex did not match string")?;
                let description = caps.get(1).unwrap().as_str().to_string();
                let mut rules: Vec<(String, String)> = Vec::new();
                if let Some(rules_raw) = caps.get(2) {
                    for m in rule_rx.captures_iter(rules_raw.as_str()) {
                        rules.push((
                            m.get(1).unwrap().as_str().to_string(),
                            m.get(2).unwrap().as_str().to_string(),
                        ));
                    }
                }
                if rules.is_empty() {
                    rules = vec![(
                        "UNKNOWN".to_string(),
                        format!("UNKNOWN{counter}"),
                    )];
                }
                violation = Some(Violation {
                    rules,
                    description,
                    bounding_boxes: Vec::new(),
                });
                counter += 1;
            } else if state == State::Data {
                let violation = violation
                    .as_mut()
                    .ok_or("Parser reached an inconsistent state")?;
                let mut coord_list = Vec::new();
                for coord in line.split_whitespace() {
                    // coord[:-2] strips the unit suffix (µm etc.)
                    let stripped = &coord[..coord.len().saturating_sub(2)];
                    let value = Decimal::from_str_exact(stripped).map_err(|_| {
                        format!("invalid bounding box at line {i}: number is invalid")
                    })?;
                    coord_list.push(value);
                }
                if coord_list.len() != 4 {
                    return Err(format!(
                        "invalid bounding box at line {i}: bounding box has {}/4 elements",
                        coord_list.len()
                    ));
                }
                violation.bounding_boxes.push(BoundingBox {
                    llx: coord_list[0],
                    lly: coord_list[1],
                    urx: coord_list[2],
                    ury: coord_list[3],
                    info: None,
                });
                // Upstream re-inserts the whole violation each time
                // (violations[category_name] = violation, drc.py:220).
                violations.insert(violation.category_name(), violation.clone());
                bbox_count += 1;
            }
        }

        Ok((DRC {
            module,
            violations,
        }, bbox_count))
    }

    /// `from_magic_feedback` (drc.py:225-278): parses a Magic feedback file
    /// (POSIX-shell-like tokens; `-` is a word character).
    pub fn from_magic_feedback(
        feedback: impl Read,
        cif_scale: Decimal,
        module: &str,
    ) -> Result<(DRC, usize), String> {
        let mut contents = String::new();
        BufReader::new(feedback).read_to_string(&mut contents).map_err(|e| e.to_string())?;
        let mut components = shlex_split_with_dash(&contents);
        let mut bbox_count = 0usize;
        let mut violations: BTreeMap<String, Violation> = BTreeMap::new();
        let mut last_bounding_box: Option<BoundingBox> = None;
        let illegal_overlap_rx =
            regex::Regex::new(r"between (\w+) and (\w+)").unwrap();

        while !components.is_empty() {
            let instruction = components.remove(0);
            if instruction == "box" {
                if components.len() < 4 {
                    return Err("Invalid syntax: 'box' command has less than 4 arguments".into());
                }
                let rest: Vec<String> = components.drain(0..4).collect();
                let num = |s: &str| -> Result<Decimal, String> {
                    Decimal::from_str_exact(s).map_err(|e| format!("invalid coordinate '{s}': {e}"))
                };
                last_bounding_box = Some(BoundingBox {
                    llx: num(&rest[0])? * cif_scale,
                    lly: num(&rest[1])? * cif_scale,
                    urx: num(&rest[2])? * cif_scale,
                    ury: num(&rest[3])? * cif_scale,
                    info: None,
                });
                bbox_count += 1;
            } else if instruction == "feedback" {
                let subcmd = components
                    .pop_if_first()
                    .ok_or("feedback not given subcommand")?;
                if subcmd != "add" {
                    return Err(format!("Unsuppoorted feedback subcommand {subcmd}"));
                }
                let rule = components
                    .pop_if_first()
                    .ok_or("Invalid syntax: 'feedback add' command has less than 2 arguments")?;
                let _ignored = components.pop_if_first().ok_or(
                    "Invalid syntax: 'feedback add' command has less than 2 arguments",
                )?;
                let mut vio_layer = "UNKNOWN".to_string();
                let mut vio_rulenum = format!("UNKNOWN{}", violations.len());
                if rule.contains("Illegal overlap") {
                    vio_rulenum = "ILLEGAL_OVERLAP".to_string();
                    if let Some(m) = illegal_overlap_rx.captures(&rule) {
                        vio_layer = format!(
                            "{}-{}",
                            m.get(1).map(|g| g.as_str()).unwrap_or(""),
                            m.get(2).map(|g| g.as_str()).unwrap_or("")
                        );
                    }
                }
                let entry = violations
                    .entry(rule.clone())
                    .or_insert_with(|| Violation {
                        rules: vec![(vio_layer, vio_rulenum)],
                        description: rule.clone(),
                        bounding_boxes: Vec::new(),
                    });
                let last = last_bounding_box
                    .clone()
                    .ok_or("Attempted to add feedback without a box selected")?;
                entry.bounding_boxes.push(last);
            }
        }

        let violations = violations
            .into_values()
            .map(|v| (v.category_name(), v))
            .collect();
        Ok((DRC {
            module: module.to_string(),
            violations,
        }, bbox_count))
    }

    /// `to_klayout_xml` (drc.py:286-334): writes a KLayout Marker Database XML.
    pub fn to_klayout_xml(&self, out: &mut impl Write) -> std::io::Result<()> {
        let mut w = quick_xml::Writer::new_with_indent(out, b' ', 2);
        use quick_xml::events::{BytesDecl, BytesText, Event};

        w.write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))?;
        w.write_event(Event::Comment(BytesText::from_escaped(
            " KLayout Marker Database ",
        )))?;
        w.write_event(Event::Comment(BytesText::from_escaped(
            " Created using LibreLane DRC Rosetta ",
        )))?;

        use quick_xml::events::BytesStart;
        w.write_event(Event::Start(BytesStart::new("report-database")))?;

        // 1. Cells
        w.write_event(Event::Start(BytesStart::new("cells")))?;
        w.write_event(Event::Start(BytesStart::new("cell")))?;
        w.write_event(Event::Start(BytesStart::new("name")))?;
        w.write_event(Event::Text(BytesText::new(&self.module)))?;
        w.write_event(Event::End(BytesEnd::new("name")))?;
        w.write_event(Event::End(BytesEnd::new("cell")))?;
        w.write_event(Event::End(BytesEnd::new("cells")))?;

        // 2. Categories
        w.write_event(Event::Start(BytesStart::new("categories")))?;
        for violation in self.violations.values() {
            w.write_event(Event::Start(BytesStart::new("category")))?;
            w.write_event(Event::Start(BytesStart::new("name")))?;
            w.write_event(Event::Text(BytesText::new(&violation.category_name())))?;
            w.write_event(Event::End(BytesEnd::new("name")))?;
            w.write_event(Event::Start(BytesStart::new("description")))?;
            w.write_event(Event::Text(BytesText::new(&violation.description)))?;
            w.write_event(Event::End(BytesEnd::new("description")))?;
            w.write_event(Event::End(BytesEnd::new("category")))?;
        }
        w.write_event(Event::End(BytesEnd::new("categories")))?;

        // 3. Items
        w.write_event(Event::Start(BytesStart::new("items")))?;
        for violation in self.violations.values() {
            for bounding_box in &violation.bounding_boxes {
                w.write_event(Event::Start(BytesStart::new("item")))?;

                w.write_event(Event::Start(BytesStart::new("cell")))?;
                w.write_event(Event::Text(BytesText::new(&self.module)))?;
                w.write_event(Event::End(BytesEnd::new("cell")))?;

                w.write_event(Event::Start(BytesStart::new("category")))?;
                w.write_event(Event::Text(BytesText::new(&format!(
                    "'{}'",
                    violation.category_name()
                ))))?;
                w.write_event(Event::End(BytesEnd::new("category")))?;

                w.write_event(Event::Start(BytesStart::new("visited")))?;
                w.write_event(Event::Text(BytesText::new("false")))?;
                w.write_event(Event::End(BytesEnd::new("visited")))?;

                w.write_event(Event::Start(BytesStart::new("multiplicity")))?;
                w.write_event(Event::Text(BytesText::new(&violation.bounding_boxes.len().to_string())))?;
                w.write_event(Event::End(BytesEnd::new("multiplicity")))?;

                w.write_event(Event::Start(BytesStart::new("values")))?;
                w.write_event(Event::Start(BytesStart::new("value")))?;
                w.write_event(Event::Text(BytesText::new(&format!(
                    "polygon: ({},{};{},{};{},{};{},{})",
                    bounding_box.llx, bounding_box.lly,
                    bounding_box.urx, bounding_box.lly,
                    bounding_box.urx, bounding_box.ury,
                    bounding_box.llx, bounding_box.ury
                ))))?;
                w.write_event(Event::End(BytesEnd::new("value")))?;
                w.write_event(Event::Start(BytesStart::new("value")))?;
                w.write_event(Event::Text(BytesText::new(&format!(
                    "text: '{}'",
                    bounding_box.info.as_deref().unwrap_or("")
                ))))?; // approximate: upstream uses the raw info
                w.write_event(Event::End(BytesEnd::new("value")))?;
                w.write_event(Event::End(BytesEnd::new("values")))?;

                w.write_event(Event::End(BytesEnd::new("item")))?;
            }
        }
        w.write_event(Event::End(BytesEnd::new("items")))?;

        w.write_event(Event::End(BytesEnd::new("report-database")))?;
        Ok(())
    }
}

use quick_xml::events::BytesEnd;

trait PopIfFirst {
    fn pop_if_first(&mut self) -> Option<String>;
}

impl PopIfFirst for Vec<String> {
    fn pop_if_first(&mut self) -> Option<String> {
        if self.is_empty() {
            None
        } else {
            Some(self.remove(0))
        }
    }
}

/// POSIX-shlex-style tokenization with `-` added to word characters
/// (drc.py:232-234). Handles single quotes, double quotes and backslash
/// escapes; comments (leading `#`) are skipped.
fn shlex_split_with_dash(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut has_token = false;
    let mut chars = input.chars().peekable();

    macro_rules! finish {
        () => {
            if has_token {
                out.push(std::mem::take(&mut current));
                has_token = false;
            }
        };
    }

    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => finish!(),
            '\'' => {
                has_token = true;
                for c2 in chars.by_ref() {
                    if c2 == '\'' {
                        break;
                    }
                    current.push(c2);
                }
            }
            '"' => {
                has_token = true;
                while let Some(c2) = chars.next() {
                    match c2 {
                        '"' => break,
                        '\\' => {
                            if let Some(&next) = chars.peek() {
                                if next == '"' || next == '\\' || next == '$' || next == '`' {
                                    current.push(next);
                                    chars.next();
                                } else {
                                    current.push('\\');
                                }
                            }
                        }
                        c2 => current.push(c2),
                    }
                }
            }
            '\\' => {
                has_token = true;
                if let Some(next) = chars.next() {
                    if next == '\n' {
                        // line continuation
                    } else {
                        current.push(next);
                    }
                }
            }
            '#' if !has_token => {
                // comment to end of line
                for c2 in chars.by_ref() {
                    if c2 == '\n' {
                        break;
                    }
                }
            }
            c => {
                has_token = true;
                current.push(c);
            }
        }
    }
    finish!();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shlex_basic() {
        assert_eq!(
            shlex_split_with_dash("feedback add 'Illegal overlap (x1-x2)' 0"),
            vec!["feedback", "add", "Illegal overlap (x1-x2)", "0"]
        );
        assert_eq!(shlex_split_with_dash("box 1-2 3 4 5"), vec!["box", "1-2", "3", "4", "5"]);
    }

    #[test]
    fn openroad_parse() {
        let report = "\
violation type: Min Area
    srcs: cell_1 cell_2
        bbox = ( 1.5, 2.0 ) - ( 3.0, 4.5 ) on Layer li1
";
        let (drc, count) = DRC::from_openroad(BufReader::new(report.as_bytes()), "spm").unwrap();
        assert_eq!(count, 1);
        let vio = drc.violations.get("Min Area").unwrap();
        assert_eq!(vio.layer(), "li1");
        assert_eq!(vio.bounding_boxes[0].llx, Decimal::from_str_exact("1.5").unwrap());
        assert_eq!(vio.bounding_boxes[0].info.as_deref().unwrap(), "cell_1 to cell_2");
    }

    #[test]
    fn magic_parse() {
        let report = "\
spm
----------------------------------------
Cell Fringe spacing (li1.5)
        1.00 2.00 3.00 4.00
----------------------------------------
";
        let (drc, count) = DRC::from_magic(BufReader::new(report.as_bytes())).unwrap();
        assert_eq!(count, 1);
        assert_eq!(drc.module, "spm");
        assert!(drc.violations.contains_key("li1.5"));
    }
}
