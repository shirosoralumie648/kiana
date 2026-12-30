//! Final report for one `kiana work auto` run: written to `report.json` and
//! printed as text (or as JSON with `--json`).

use super::*;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};

pub(super) fn print(
    options: &args::Options,
    state: &state::AutoState,
    output: &Output,
    run_id: &str,
) -> Result<(), String> {
    let mut value = serde_json::to_value(state).map_err(|error| format!("report: {error}"))?;
    value["runId"] = run_id.into();
    let text = kiana_json::js_object::stringify_pretty(&value, 2);
    write_atomic(
        &Path::new(&state.state_dir).join("report.json"),
        text.as_bytes(),
        AtomicWriteMode::Private,
    )
    .map_err(|error| format!("report.json: {error}"))?;
    if options.json {
        output.write_line_stdout(&text);
        return Ok(());
    }
    output.write_line_stdout(&format!("运行编号：{run_id}"));
    for line in render(state) {
        output.write_line_stdout(&line);
    }
    Ok(())
}

pub(super) fn print_plan(state: &state::AutoState, output: &Output, run_id: &str) {
    output.write_line_stdout(&format!("运行编号：{run_id}"));
    output.write_line_stdout(&format!(
        "已拆成 {} 张派工单（还没有派工）：",
        state.tickets.len()
    ));
    for ticket in &state.tickets {
        output.write_line_stdout(&format!("  单 {} · {}", ticket.id, ticket.objective));
        if !ticket.acceptance.is_empty() {
            output.write_line_stdout(&format!("    验收：{}", ticket.acceptance.join("；")));
        }
        if !ticket.after.is_empty() {
            output.write_line_stdout(&format!("    依赖：{}", ticket.after.join("、")));
        }
    }
    output.write_line_stdout(
        "没有 --unattended：还没派工。确认后在同一条命令上加 --unattended 继续；也可以逐张 `kiana work take <编号>`。",
    );
}

fn render(state: &state::AutoState) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!(
        "阶段：{} · 退出码：{:?}",
        state.phase, state.exit_code
    ));
    lines.push(format!("目标：{}", state.goal));
    lines.push(format!(
        "花费：${:.4}（上限 ${:.4}） · 耗时：{:.1}s（上限 {:.1}s）",
        state.cost_usd,
        state.max_cost,
        state.elapsed_ms as f64 / 1000.0,
        state.max_time_ms as f64 / 1000.0
    ));
    if state.limit_reached {
        lines.push("已到上限，停止派工。".into());
    }
    for ticket in &state.tickets {
        lines.push(format!(
            "单 {} · {} · 尝试 {} 次 · 退回 {} 次",
            ticket.id, ticket.state, ticket.attempts, ticket.reworks
        ));
        lines.push(format!("  目标：{}", ticket.objective));
        for reason in &ticket.return_reasons {
            lines.push(format!("  退回原因：{reason}"));
        }
        if !ticket.failure_reason.is_empty() {
            lines.push(format!("  失败原因：{}", ticket.failure_reason));
        }
        for command in &ticket.rejected_commands {
            lines.push(format!("  被拒命令：{command}"));
        }
        for item in &ticket.not_done {
            lines.push(format!("  没做：{item}"));
        }
        if !ticket.log.is_empty() {
            lines.push(format!("  日志：{}", ticket.log));
        }
    }
    lines.push("假设：".into());
    for assumption in &state.assumptions {
        lines.push(format!("  - {assumption}"));
    }
    lines
}
