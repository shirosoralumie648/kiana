//! TUI Work workbench modules (WP15 v2 S1–S6).
//!
//! Organized into three orthogonal subtrees so S1–S2 (`core`), S3–S4 (`review`), and
//! S5–S6 (`operations`) compile and test independently against `kiana_session_core::work_protocol`.

pub mod core;
pub mod operations;
pub mod review;

const WORK_GUIDE: &str = "docs/guide/interactive-mode.md#work-工作台";
