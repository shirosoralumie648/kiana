//! `kiana work auto`: one goal in, a whole reviewed batch of Work out.
//!
//! The flow is fixed: plan handoffs (with dependencies), pick an executor in
//! the project directory, dispatch in dependency order, review independently,
//! send a failed handoff back with its reason, stop at the goal or a limit,
//! and print one final report. State lives in the project's state directory so
//! the same command resumes after an interruption.

mod args;
mod dispatch;
pub(super) use dispatch::receipt;
mod permissions;
mod planning;
mod profile;
mod report;
mod state;
pub(crate) mod worker;

use crate::cli::setup::Output;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) const ALIAS: &str = "work-auto";
pub(super) const STATE_VERSION: u32 = 2;
pub(crate) const WORK_HOME_BUSY: i32 = 4;

// Internal retryable result from work reconcile when the project writer is busy.
pub(crate) const RECONCILE_BUSY: i32 = 75;

const HELP: &str = "Usage: kiana work auto --goal <goal> --project <dir> --max-cost <usd> --max-time <duration> [options]

  Plan a goal into handoffs, dispatch them in dependency order, review each
  one independently, and report at the end. Without --unattended it stops
  after planning and prints the confirmation steps.

Options:
  --goal <goal>            What to achieve (required)
  --project <dir>          Project directory to work in (default: current directory)
  --max-cost <usd>         Stop before spending more than this (required)
  --max-time <duration>    Stop after this long: 30s, 20m, 2h (required)
  --unattended             Run without asking; otherwise stop after planning
  --confirm-legacy-workers-stopped
                           Resume an interrupted v1 run after verifying its old processes ended
  --max-rework <n>         Send a failed handoff back at most n times (default 2)
  --max-parallel <n>       Upper bound on handoffs in flight (default 4)
  --allow-cmd <rule>       Declare a command the worker may run (repeatable)
  --write-scope <dir>      Declare a directory the worker may write (repeatable)
  --network <host>         Declare a host the worker may reach (repeatable)
  --permissions <file>     Read the same declarations from a JSON file
  --state-dir <dir>        State directory (default: <project>/.kiana/work-auto; relative to --project)
                           Holds a copy of auth.json (0600), ignored via .gitignore; do not commit it
  --offline                Pass --offline to child sessions
  --no-config              Pass --no-config to child sessions
  --json                   Print the final report as JSON

Exit codes: 0 all handoffs accepted, 1 partly done, 2 usage error, 3 a limit was reached.";

pub(crate) async fn run(
    args: &[String],
    settings_policy: SettingsLoadPolicy,
    output: &Output,
) -> i32 {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        output.write_line_stdout(HELP);
        return 0;
    }
    let mut options = match args::parse(args) {
        Ok(options) => options,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}\n{HELP}"));
            return 2;
        }
    };
    if settings_policy.skip_user_project_local {
        options.no_config = true;
    }
    if let Err(error) = permissions::Boundary::from_options(&options) {
        output.write_line_stderr(&format!("Error: {error}\n{HELP}"));
        return 2;
    }
    match execute(&options, output).await {
        Ok(code) => code,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            1
        }
    }
}

async fn execute(options: &args::Options, output: &Output) -> Result<i32, String> {
    receipt::check_directory(&options.state_dir)?;
    state::ensure_dir(&options.state_dir)?;
    let state_dir = options
        .state_dir
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let _controller = worker::controller(&state_dir)?;
    let mut options = options.clone();
    options.state_dir = state_dir.clone();
    let options = &options;

    let existing = state::load(&state_dir)?;
    let can_wait = existing
        .as_ref()
        .is_some_and(|state| state.version == STATE_VERSION);
    let mut auto_state = match existing {
        Some(existing) => {
            state::check_same(&existing, options)?;
            existing
        }
        None => state::new(options),
    };
    // The controller alone writes state.json. A waiting child validates the
    // unchanged launch token under its own lock.
    // Guarded workers require v2 state. Before migration (or initial
    // creation), probe the lock without waiting or overwriting legacy data.
    let wait_limit = if can_wait {
        options
            .max_time
            .saturating_sub(Duration::from_millis(auto_state.elapsed_ms))
    } else {
        Duration::ZERO
    };
    let (previous_worker, waited_ms) = worker::wait_for_worker(&state_dir, wait_limit).await?;
    auto_state.elapsed_ms += waited_ms;
    if waited_ms > 0 {
        state::save(&state_dir, &mut auto_state)?;
    }
    let previous_worker = previous_worker
        .ok_or("A previous work auto worker still owns this run. Retry after it exits.")?;
    auto_state.max_cost = options.max_cost;
    auto_state.max_time_ms = options.max_time.as_millis() as u64;
    let root = profile::Profile::root(&state_dir);
    dispatch::prepare_resume(options, &root, &state_dir, &mut auto_state)?;
    let profile = profile::Profile::create(&state_dir)?;
    kiana_session::personal_home::portfolio::link(&root, &options.project, ALIAS)?;
    let boundary = permissions::Boundary::from_options(options)?;
    drop(previous_worker);

    if !auto_state.planning_done {
        if auto_state.limit_reached || state::over_limit(&auto_state) {
            auto_state.limit_reached = true;
            return finish(options, &mut auto_state, &state_dir, output, 3, "limit");
        }
        auto_state.phase = "planning".into();
        state::save(&state_dir, &mut auto_state)?;
        let run_id = receipt::snapshot(&state_dir, &auto_state, false)?;
        output.write_line_stderr(&format!("运行编号：{run_id}"));
        let remaining = Duration::from_millis(auto_state.max_time_ms - auto_state.elapsed_ms);
        let (tickets, elapsed_ms) = planning::plan(options, &profile, remaining, output).await?;
        auto_state.tickets = tickets;
        auto_state.elapsed_ms += elapsed_ms;
        auto_state.planning_done = true;
        auto_state.phase = "planned".into();
        state::save(&state_dir, &mut auto_state)?;
        if auto_state.tickets.is_empty() {
            output.write_line_stderr("The planner queued no handoffs.");
            return finish(options, &mut auto_state, &state_dir, output, 1, "planned");
        }
    }

    if !options.unattended {
        auto_state.phase = "awaiting-confirmation".into();
        state::save(&state_dir, &mut auto_state)?;
        let run_id = receipt::snapshot(&state_dir, &auto_state, false)?;
        report::print_plan(&auto_state, output, &run_id);
        return Ok(1);
    }

    dispatch::run(
        options,
        &profile,
        &root,
        &boundary,
        &state_dir,
        &mut auto_state,
        output,
    )
    .await
}

fn finish(
    options: &args::Options,
    state: &mut state::AutoState,
    state_dir: &Path,
    output: &Output,
    code: i32,
    phase: &str,
) -> Result<i32, String> {
    state.phase = phase.to_owned();
    state.exit_code = Some(code);
    state::save(state_dir, state)?;
    let run_id = receipt::snapshot(state_dir, state, true)?;
    report::print(options, state, output, &run_id)?;
    Ok(code)
}
