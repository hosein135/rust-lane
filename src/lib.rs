//! LibreLane in Rust — a port of the LibreLane 3.1.0 Python package.
//!
//! An infrastructure for implementing chip design flows.
//!
//! Upstream: <https://github.com/librelane/librelane> (Apache-2.0).
//! This crate ports the *driver* (config, state, steps, flows, CLI). The
//! embedded tool scripts (`scripts/`) are shipped verbatim and are executed
//! inside the EDA tools' own interpreters (Yosys, OpenROAD, KLayout), exactly
//! as upstream does.

pub mod common;
pub mod logging;
