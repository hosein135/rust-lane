// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/logging/logger.py` (upstream logging built on rich +
// Python logging with custom levels). The Rust version is a hand-rolled
// leveled logger with the same levels, condensed-mode behavior, per-run file
// handlers and the end-of-run warning aggregation of `Flow._StepWarningHandler`.

use console::style;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Mirrors `LogLevels` (logger.py:27-35).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(i64)]
pub enum LogLevels {
    All = 0,
    Debug = 10,
    Subprocess = 12,
    Verbose = 15,
    Info = 20,
    Warning = 30,
    Error = 40,
    Critical = 50,
}

impl LogLevels {
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_uppercase().as_str() {
            "ALL" => Some(Self::All),
            "DEBUG" => Some(Self::Debug),
            "SUBPROCESS" => Some(Self::Subprocess),
            "VERBOSE" => Some(Self::Verbose),
            "INFO" => Some(Self::Info),
            "WARNING" => Some(Self::Warning),
            "ERROR" => Some(Self::Error),
            "CRITICAL" => Some(Self::Critical),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Debug => "DEBUG",
            Self::Subprocess => "SUBPROCESS",
            Self::Verbose => "VERBOSE",
            Self::Info => "INFO",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
            Self::Critical => "CRITICAL",
        }
    }

    /// Parse a level given as either a name or a number, as `set_log_level`
    /// does upstream (flows/cli.py:118-136).
    pub fn parse(value: &str) -> Result<Self, String> {
        if let Ok(n) = value.parse::<i64>() {
            return Self::from_num(n).ok_or_else(|| format!("invalid level number {n}"));
        }
        Self::from_str(value).ok_or_else(|| format!("invalid logging level '{value}'"))
    }

    pub fn from_num(n: i64) -> Option<Self> {
        match n {
            0 => Some(Self::All),
            10 => Some(Self::Debug),
            12 => Some(Self::Subprocess),
            15 => Some(Self::Verbose),
            20 => Some(Self::Info),
            30 => Some(Self::Warning),
            40 => Some(Self::Error),
            50 => Some(Self::Critical),
            _ => None,
        }
    }
}

/// Extra attributes attached to a log record (Python's `logging` `extra=`):
/// `step` (set by `Step::warn`/`Step::err`) and `key` (used for alert codes).
#[derive(Debug, Clone, Default)]
pub struct LogContext {
    pub step: Option<String>,
    pub key: Option<String>,
}

impl LogContext {
    pub fn step(step: impl Into<String>) -> Self {
        Self {
            step: Some(step.into()),
            key: None,
        }
    }
}

/// Mirrors the `options` class (logger.py:43-56): process-wide flags for
/// condensed mode and progress-bar visibility.
pub struct Options {
    condensed_mode: AtomicBool,
    show_progress_bar: AtomicBool,
}

impl Options {
    const fn new() -> Self {
        Self {
            condensed_mode: AtomicBool::new(false),
            show_progress_bar: AtomicBool::new(true),
        }
    }
}

static OPTIONS: Options = Options::new();

pub fn options() -> &'static Options {
    &OPTIONS
}

impl Options {
    pub fn get_condensed_mode(&self) -> bool {
        self.condensed_mode.load(Ordering::Relaxed)
    }
    pub fn set_condensed_mode(&self, v: bool) {
        self.condensed_mode.store(v, Ordering::Relaxed);
    }
    pub fn get_show_progress_bar(&self) -> bool {
        self.show_progress_bar.load(Ordering::Relaxed)
    }
    pub fn set_show_progress_bar(&self, v: bool) {
        self.show_progress_bar.store(v, Ordering::Relaxed);
    }
}

/// A file handler attached to a run (flow.log / warning.log / error.log).
struct FileHandler {
    file: Mutex<File>,
    /// Only records at exactly these levels are written (upstream uses
    /// `LevelFilter([level])` — an exact-name match, see logger.py:119-130).
    levels: Vec<LogLevels>,
    /// `None` = all levels (the flow.log handler gets level VERBOSE, which
    /// upstream implements as `handler.setLevel("VERBOSE")`).
    min_level: Option<LogLevels>,
}

struct WarningRecord {
    message: String,
    step: Option<String>,
    repeats: usize,
    similar: usize,
}

impl std::fmt::Display for WarningRecord {
    // Mirrors `_StepWarningHandler.Record.__str__` (flow.py:292-300).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(step) = &self.step {
            write!(f, "[{step}] ")?;
        }
        write!(f, "{}", self.message)?;
        let extra = self.repeats + self.similar;
        if extra > 0 {
            write!(f, " (and {extra} similar warnings)")?;
        }
        Ok(())
    }
}

/// Aggregates warnings during a flow run; drained and printed at the end
/// (flow.py:690-694).
#[derive(Default)]
pub struct WarningAggregator {
    records: Vec<WarningRecord>,
}

impl WarningAggregator {
    pub fn record(&mut self, message: &str, ctx: &LogContext) {
        // Upstream keys on `record.key if hasattr(...) else record.msg`.
        if let Some(existing) = self.records.iter_mut().find(|r| r.message == message) {
            if existing.message == message {
                existing.repeats += 1;
            }
            return;
        }
        self.records.push(WarningRecord {
            message: message.to_string(),
            step: ctx.step.clone(),
            repeats: 0,
            similar: 0,
        });
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn drain(&mut self) -> Vec<String> {
        let drained = self
            .records
            .iter()
            .map(|r| r.to_string())
            .collect::<Vec<_>>();
        self.records.clear();
        drained
    }
}

struct LoggerInner {
    level: AtomicI64,
    file_handlers: Mutex<Vec<FileHandler>>,
    warning_handler: Mutex<WarningAggregator>,
    /// Number of warnings emitted during aggregation (to know whether to
    /// print the summary block).
    warning_count: Mutex<usize>,
}

static LOGGER: OnceLock<LoggerInner> = OnceLock::new();

fn logger() -> &'static LoggerInner {
    LOGGER.get_or_init(|| LoggerInner {
        // Default level: SUBPROCESS (logger.py:165).
        level: AtomicI64::new(LogLevels::Subprocess as i64),
        file_handlers: Mutex::new(Vec::new()),
        warning_handler: Mutex::new(WarningAggregator::default()),
        warning_count: Mutex::new(0),
    })
}

fn term() -> console::Term {
    console::Term::stderr()
}

fn emit_console(level: LogLevels, message: &str) {
    let condensed = OPTIONS.get_condensed_mode();
    let mut line = String::new();
    if condensed {
        // RichHandler.get_level_text condensed variant (logger.py:87-100).
        let ch = match level {
            LogLevels::Warning => {
                let _ = write!(line, "{} ", style("[W]").yellow().bold());
                false
            }
            LogLevels::Error | LogLevels::Critical => {
                let _ = write!(line, "{} ", style("[E]").red().bold());
                false
            }
            LogLevels::Info | LogLevels::Verbose | LogLevels::Subprocess | LogLevels::Debug => true,
            _ => true,
        };
        if ch {
            let _ = write!(line, "{} ", style(level_short(level)).dim());
        }
        let _ = write!(line, "{message}");
    } else {
        match level {
            LogLevels::Warning => {
                let _ = write!(line, "{}", style(message).yellow());
            }
            LogLevels::Error | LogLevels::Critical => {
                let _ = write!(line, "{}", style(message).red().bold());
            }
            LogLevels::Subprocess => {
                // subprocess handler prints plain, no time/level
                line.push_str(message);
            }
            _ => {
                let _ = write!(line, "[{}] {}", style(level.name()).dim(), message);
            }
        }
    }
    let _ = term().write_line(&line);
}

fn level_short(level: LogLevels) -> &'static str {
    match level {
        LogLevels::All => "A",
        LogLevels::Debug => "D",
        LogLevels::Subprocess => "S",
        LogLevels::Verbose => "V",
        LogLevels::Info => "I",
        LogLevels::Warning => "W",
        LogLevels::Error => "E",
        LogLevels::Critical => "C",
    }
}

pub fn set_log_level(lv: LogLevels) {
    logger().level.store(lv as i64, Ordering::Relaxed);
}

pub fn set_log_level_raw(lv: i64) {
    logger().level.store(lv, Ordering::Relaxed);
}

pub fn reset_log_level() {
    set_log_level(LogLevels::Subprocess);
}

pub fn get_log_level() -> LogLevels {
    LogLevels::from_num(logger().level.load(Ordering::Relaxed)).unwrap_or(LogLevels::Subprocess)
}

/// Registers an additional file handler. Returns a handle for deregistration.
pub fn add_file_handler(path: &std::path::Path, mode_filter: HandlerFilter) -> usize {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("failed to open log file");
    let mut handlers = logger().file_handlers.lock().unwrap();
    handlers.push(FileHandler {
        file: Mutex::new(file),
        levels: mode_filter.exact_levels,
        min_level: mode_filter.min_level,
    });
    handlers.len() - 1
}

#[derive(Default)]
pub struct HandlerFilter {
    /// Exact-level filter (upstream `LevelFilter([...])`).
    pub exact_levels: Vec<LogLevels>,
    /// Minimum-level filter (upstream `setLevel(...)`).
    pub min_level: Option<LogLevels>,
}

/// Removes all file handlers (used in `Flow::start`'s cleanup; upstream
/// deregisters the specific handlers it registered).
pub fn clear_file_handlers() {
    logger().file_handlers.lock().unwrap().clear();
}

pub fn aggregate_warning(message: &str, ctx: &LogContext) {
    logger()
        .warning_handler
        .lock()
        .unwrap()
        .record(message, ctx);
}

pub fn take_warning_aggregation() -> Vec<String> {
    logger().warning_handler.lock().unwrap().drain()
}

fn dispatch(level: LogLevels, message: &str, ctx: &LogContext) {
    let current = logger().level.load(Ordering::Relaxed);
    if (level as i64) < current {
        return;
    }

    // Warning aggregation: mirror `_StepWarningHandler`'s filter on WARNING
    // (flow.py:553-556).
    if level == LogLevels::Warning {
        logger().warning_count.lock().unwrap().add_assign(1);
        logger()
            .warning_handler
            .lock()
            .unwrap()
            .record(message, ctx);
    }

    // Console
    if !(OPTIONS.get_condensed_mode() && level == LogLevels::Subprocess) {
        emit_console(level, message);
    }

    // File handlers
    let handlers = logger().file_handlers.lock().unwrap();
    for handler in handlers.iter() {
        let exact_ok = handler.levels.is_empty() || handler.levels.contains(&level);
        let min_ok = match handler.min_level {
            None => true,
            Some(min) => (level as i64) >= min as i64,
        };
        if exact_ok && min_ok {
            let mut file = handler.file.lock().unwrap();
            let _ = writeln!(file, "{message}");
        }
    }
}

pub fn debug(msg: impl AsRef<str>) {
    dispatch(LogLevels::Debug, msg.as_ref(), &LogContext::default());
}

pub fn debug_ctx(msg: impl AsRef<str>, ctx: &LogContext) {
    dispatch(LogLevels::Debug, msg.as_ref(), ctx);
}

pub fn verbose(msg: impl AsRef<str>) {
    dispatch(LogLevels::Verbose, msg.as_ref(), &LogContext::default());
}

pub fn verbose_ctx(msg: impl AsRef<str>, ctx: &LogContext) {
    dispatch(LogLevels::Verbose, msg.as_ref(), ctx);
}

pub fn info(msg: impl AsRef<str>) {
    dispatch(LogLevels::Info, msg.as_ref(), &LogContext::default());
}

pub fn subprocess(msg: impl AsRef<str>) {
    dispatch(LogLevels::Subprocess, msg.as_ref(), &LogContext::default());
}

pub fn success(msg: impl AsRef<str>) {
    dispatch(LogLevels::Info, msg.as_ref(), &LogContext::default());
}

pub fn warn(msg: impl AsRef<str>) {
    dispatch(LogLevels::Warning, msg.as_ref(), &LogContext::default());
}

pub fn warn_ctx(msg: impl AsRef<str>, ctx: &LogContext) {
    dispatch(LogLevels::Warning, msg.as_ref(), ctx);
}

pub fn err(msg: impl AsRef<str>) {
    dispatch(LogLevels::Error, msg.as_ref(), &LogContext::default());
}

pub fn err_ctx(msg: impl AsRef<str>, ctx: &LogContext) {
    dispatch(LogLevels::Error, msg.as_ref(), ctx);
}

/// `rule` (logger.py:266-275): a horizontal rule with a title, only when the
/// log level is at INFO or more verbose.
pub fn rule(title: &str) {
    if (get_log_level() as i64) <= LogLevels::Info as i64 {
        let width = term().size().1 as usize;
        let t = if title.is_empty() {
            style("─".repeat(width)).dim().to_string()
        } else {
            let pad = width.saturating_sub(title.chars().count() + 4);
            let left = pad / 2;
            let right = pad - left;
            format!(
                "{} {} {}",
                style("─".repeat(left)).dim(),
                title,
                style("─".repeat(right)).dim()
            )
        };
        let _ = term().write_line(&t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(LogLevels::parse("VERBOSE"), Ok(LogLevels::Verbose));
        assert_eq!(LogLevels::parse("12"), Ok(LogLevels::Subprocess));
        assert!(LogLevels::parse("nope").is_err());
    }

    #[test]
    fn warning_aggregation() {
        aggregate_warning("boom", &LogContext::step("X.Y"));
        aggregate_warning("boom", &LogContext::default());
        let drained = take_warning_aggregation();
        assert_eq!(drained.len(), 1);
        assert!(drained[0].contains("[X.Y]"));
        assert!(drained[0].contains("and 1 similar warnings"));
    }
}
