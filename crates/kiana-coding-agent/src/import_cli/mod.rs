//! `kiana import`：从其他工具发现、预览、应用和撤销配置。

mod apply;
mod args;
mod discover;
mod marker;
mod output;
mod resolve;
mod secrets;
mod state;
mod target;
mod target_io;
mod toml_lite;
mod types;
mod undo;
mod util;
mod verify;

use crate::cli::setup::Output;

use self::discover::DiscoverContext;
use self::types::Manifest;

/// 处理 `kiana import ...` 子命令，`args` 不含开头的 `import`。
pub(crate) fn run(
    args: &[String],
    cwd: &str,
    agent_dir: &str,
    no_config: bool,
    output: &Output,
) -> i32 {
    let parsed = match args::parse_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            output::write_error(output, &message);
            return 2;
        }
    };
    if parsed.help {
        output.write_line_stdout(args::help_text());
        return 0;
    }
    if no_config && (parsed.apply || parsed.undo || parsed.undo_all) {
        output::write_error(output, "使用 --no-config 时不能应用或撤销导入");
        return 1;
    }
    let raw_project = parsed.project.as_deref().unwrap_or(cwd);
    let project = match util::resolve_project(cwd, raw_project) {
        Ok(project) => util::path_string(&project),
        Err(message) => {
            output::write_error(output, &message);
            return 2;
        }
    };
    let mut state = match state::load_state(agent_dir) {
        Ok(state) => state,
        Err(message) => {
            output::write_error(output, &message);
            return 1;
        }
    };
    let mut pending = match state::load_pending_hooks(agent_dir) {
        Ok(pending) => pending,
        Err(message) => {
            output::write_error(output, &message);
            return 1;
        }
    };
    if parsed.undo || parsed.undo_all {
        return run_undo(
            &mut state,
            &mut pending,
            agent_dir,
            parsed.undo_all,
            parsed.json,
            output,
        );
    }
    run_preview_or_apply(
        &parsed,
        &project,
        agent_dir,
        &mut state,
        &mut pending,
        output,
    )
}

fn run_undo(
    state: &mut types::StateFile,
    pending: &mut types::PendingHooksFile,
    agent_dir: &str,
    all: bool,
    json: bool,
    output: &Output,
) -> i32 {
    match undo::undo_batches(state, pending, agent_dir, all) {
        Ok((result, had_problem)) => {
            if json {
                output::write_json(output, &result);
            } else {
                output::print_undo_human(output, &result);
            }
            if had_problem { 1 } else { 0 }
        }
        Err(message) => {
            output::write_error(output, &message);
            1
        }
    }
}

fn run_preview_or_apply(
    parsed: &args::CliArgs,
    project: &str,
    agent_dir: &str,
    state: &mut types::StateFile,
    pending: &mut types::PendingHooksFile,
    output: &Output,
) -> i32 {
    let ctx = DiscoverContext::new(project, agent_dir, parsed.scope);
    let discovered = discover::discover(&ctx, &parsed.from);
    let mut entries = discovered.entries;
    resolve::dedupe_entries(&mut entries);
    resolve::apply_state(&mut entries, state, pending, agent_dir);
    resolve::apply_trust(&mut entries, &ctx);
    resolve::apply_targets(&mut entries, &ctx, pending);
    resolve::apply_cross_item_conflicts(&mut entries);
    resolve::select_defaults(&mut entries);
    if let Err(message) = resolve::apply_selection(&mut entries, &parsed.select, &parsed.skip) {
        output::write_error(output, &message);
        return 2;
    }
    let manifest = Manifest::from_entries(project, agent_dir, discovered.tools, &entries);
    if !parsed.apply {
        if parsed.json {
            output::write_json(output, &manifest);
        } else {
            output::print_manifest_human(output, &manifest);
        }
        return 0;
    }
    match apply::apply_entries(&entries, &manifest, &ctx, agent_dir, state, pending) {
        Ok(result) => {
            if parsed.json {
                output::write_json(output, &result.output);
            } else {
                output::print_apply_human(output, &result.output);
            }
            if result.had_failure { 1 } else { 0 }
        }
        Err(message) => {
            output::write_error(output, &message);
            1
        }
    }
}
