use serde::Serialize;

use super::{CliError, run_with, write_stdout_line};
use crate::{ci_redteam, docker, momento_bench, native};

const HELP: &str = "Usage: kiana-evals <command> [options]

Commands:
  native          Run a Rust task suite (alias: run)
  docker          Evaluate a Rust kiana binary in Docker
  legacy-docs-ab  Run historical TypeScript documentation A/B evaluations
  ci-redteam      Run the offline Contextual Integrity suite
  momento-bench   Run the offline stale-memory benchmark";

pub(super) async fn dispatch(args: Vec<String>) -> Result<i32, CliError> {
    let mut args = args.into_iter();
    let command = args.next();
    let arguments = args.as_slice();
    match command.as_deref() {
        Some("native" | "run") => native::run_cli(arguments)
            .await
            .map_err(|error| CliError::message(error.to_string())),
        Some("docker") => Ok(docker::run_rust_cli(arguments, &std::env::current_dir()?)?),
        Some("legacy-docs-ab") => {
            let environment = |name: &str| {
                std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
            };
            run_with(args.collect(), &docker::package_root(), &environment).await
        }
        Some("ci-redteam" | "momento-bench") if !arguments.is_empty() => Err(CliError::message(
            format!("Unexpected benchmark argument: {}", arguments[0]),
        )),
        Some("ci-redteam") => {
            let report = ci_redteam::run_builtin();
            print_report(&report, report.passed)
        }
        Some("momento-bench") => {
            let report = momento_bench::run_builtin()
                .await
                .map_err(|error| CliError::message(error.to_string()))?;
            print_report(&report, report.passed)
        }
        None | Some("--help" | "-h" | "help") => {
            write_stdout_line(format_args!("{HELP}"));
            Ok(0)
        }
        Some(command) => Err(CliError::message(format!(
            "Unknown eval command: {command}. See kiana-evals --help."
        ))),
    }
}

fn print_report(report: &impl Serialize, passed: bool) -> Result<i32, CliError> {
    write_stdout_line(format_args!("{}", crate::stringify_pretty(report)?));
    Ok(i32::from(!passed))
}
