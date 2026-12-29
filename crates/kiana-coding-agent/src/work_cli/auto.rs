//! `kiana work auto`: one goal in, a whole reviewed batch of Work out.
//!
//! The flow is fixed: plan handoffs (with dependencies), pick an executor in
//! the project directory, dispatch in dependency order, review independently,
//! send a failed handoff back with its reason, stop at the goal or a limit,
//! and print one final report. State lives in the project's state directory so
//! the same command resumes after an interruption.

mod args;
mod dispatch;
mod permissions;
mod planning;
mod profile;
mod report;
mod state;

use crate::cli::setup::Output;
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use std::path::{Path, PathBuf};

pub(super) const ALIAS: &str = "work-auto";
pub(super) const STATE_VERSION: u32 = 1;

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
    state::ensure_dir(&options.state_dir)?;
    let state_dir = options
        .state_dir
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let mut options = options.clone();
    options.state_dir = state_dir.clone();
    let options = &options;

    let mut auto_state = match state::load(&state_dir)? {
        Some(existing) => {
            state::check_same(&existing, options)?;
            existing
        }
        None => state::new(options),
    };
    auto_state.max_cost = options.max_cost;
    auto_state.max_time_ms = options.max_time.as_millis() as u64;
    let profile = profile::Profile::create(&state_dir)?;
    let root = profile.root.clone();
    kiana_session::personal_home::portfolio::link(&root, &options.project, ALIAS)?;
    let boundary = permissions::Boundary::from_options(options)?;

    if !auto_state.planning_done {
        if auto_state.limit_reached || state::over_limit(&auto_state) {
            auto_state.limit_reached = true;
            return finish(options, &mut auto_state, &state_dir, output, 3, "limit");
        }
        auto_state.phase = "planning".into();
        state::save(&state_dir, &mut auto_state)?;
        let (tickets, elapsed_ms) = planning::plan(options, &profile, output).await?;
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
        report::print_plan(&auto_state, output);
        auto_state.phase = "awaiting-confirmation".into();
        state::save(&state_dir, &mut auto_state)?;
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
    report::print(options, state, output)?;
    Ok(code)
}
