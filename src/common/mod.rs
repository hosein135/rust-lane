// Copyright 2025 LibreLane Contributors
// SPDX-License-Identifier: Apache-2.0
//
// Port of `librelane/common/` — shared utilities.

pub mod drc;
pub mod filter;
pub mod fuzz;
pub mod metrics;
pub mod misc;
pub mod ring_buffer;
pub mod serialize;
pub mod tcl;
pub mod toolbox;
pub mod types;
pub mod value;

pub use drc::{BoundingBox, DRC, Violation};
pub use filter::Filter;
pub use misc::{
    count_occurrences, format_elapsed_time, format_size, gzopen_read, get_latest_file,
    get_process_limit, mkdirp, process_list_file, recreate_tree, slugify,
};
pub use ring_buffer::RingBuffer;
pub use tcl::{escape, eval_env, eval_env_file, join, parse_list, value_to_tcl};
pub use types::Path;
pub use value::{Dataclass, DecimalJsonMode, Value};

/// `TclUtils` is a namespace-only object upstream; re-exported as an empty
/// struct for API parity.
pub struct TclUtils;

impl TclUtils {
    pub fn escape(s: &str) -> String {
        tcl::escape(s)
    }
    pub fn join<S: AsRef<str>>(items: impl IntoIterator<Item = S>) -> String {
        tcl::join(items)
    }
    pub fn value_to_tcl(value: &Value) -> String {
        tcl::value_to_tcl(value)
    }
    pub fn eval_env(
        env_in: &indexmap::IndexMap<String, Value>,
        tcl_in: &str,
    ) -> Result<indexmap::IndexMap<String, String>, String> {
        tcl::eval_env(env_in, tcl_in)
    }
    pub fn eval_env_file(
        env_in: &indexmap::IndexMap<String, Value>,
        tcl_in: &std::path::Path,
    ) -> Result<indexmap::IndexMap<String, String>, String> {
        tcl::eval_env_file(env_in, tcl_in)
    }
}
