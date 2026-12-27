//! Personal Work's reusable teams, flows and delivery history.
//!
//! A role can write a document inside the desk. A step touching a checkout
//! can only enqueue a normal portfolio ticket, never claim it. The project
//! owns the Work, Run and verdict. No UI or model can manufacture a receipt.

use super::{directory, load, portfolio, private_bytes, private_json, timestamp};
use crate::agent_session::AgentSession;
use crate::subagent::result::sha256_hex;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_core::file_lock::FileLock;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

mod definition;
mod delivery;
pub(crate) use definition::valid_tools;
pub use definition::{Flow, Resource, Role, Step, Team, Trigger};
pub use delivery::ProjectSetup;
mod agreement;
mod evidence;
mod required_inputs;
mod source_writing;
pub use evidence::Evidence;
mod follow_up;
pub use follow_up::Source;
mod integrity;
mod model;
pub use model::Suggestion;
mod checkpoint;
mod commands;
mod portable;
pub use portable::Portable;
mod local;
mod progress;
mod project;
mod responsibilities;
pub use responsibilities::{Duty, pmp_guide};
mod runtime;
mod snapshot;
mod staffing;
mod staffing_prompt;
pub use staffing::{FlatTeam, Package, PlanningScope};
pub use staffing_prompt::PMP_REQUESTS;
pub(crate) use staffing_prompt::sub_pm_instructions;
mod scheduling_advice;
mod state;
pub use scheduling_advice::{
    EvidenceBranch, ParallelAdvice, SoftDependency, SoftDependencyAction, SoftDependencyAdvice,
    advise_parallel, advise_soft_dependency,
};
mod templates;
mod triggers;
pub use commands::{Action, Change};
pub(crate) use local::command;
pub use local::local_command;
pub use runtime::Office;
pub(crate) use state::attachment;
pub use state::{Board, Delivery, Event, Phase, Run, Stage, Status, Turn, TurnState};
pub use templates::templates;

type Result<T> = std::result::Result<T, String>;
const VERSION: u32 = 1;
const PLANNING_VERSION: u32 = 2;
const MAX_FILE: usize = 24 * 1024 * 1024;
const MAX_TEXT: usize = 32768;
const MAX_ATTEMPTS: u32 = 5;
const MAX_JOBS: usize = 4;
const NO_TEAM: &str = "请先在个人 Work 首页创建团队。";

fn new_id(kind: &str) -> String {
    format!("{kind}-{}", uuid::Uuid::new_v4().simple())
}
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn ensure(ok: bool, msg: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(msg.into()) }
}
fn text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}
fn label(value: &str, limit: usize) -> bool {
    text(value, limit) && !value.contains(['\n', '\t']) && value == value.trim()
}
fn size(value: &impl Serialize) -> Result<usize> {
    Ok(private_json(value).map_err(error)?.len())
}
fn short(s: &str, bytes: usize) -> String {
    if s.len() <= bytes {
        s.to_owned()
    } else {
        let mut cut = bytes.saturating_sub(4);
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}…", &s[..cut])
    }
}
fn fingerprint(value: &impl Serialize) -> Result<String> {
    Ok(sha256_hex(&private_json(value).map_err(error)?))
}
fn now() -> u64 {
    timestamp()
}

#[cfg(test)]
mod staffing_tests;
#[cfg(test)]
mod tests;
