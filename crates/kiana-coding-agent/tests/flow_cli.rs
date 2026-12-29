//! `kiana flow` 顶层命令：转发到打印模式的 `/flow`，退出码和输出都跟 `/flow` 一致。

use crate::ops_support;

use std::fs;

use ops_support::{Workspace, code};

fn write_workflow(workspace: &Workspace, name: &str, yaml: &str) {
    let directory = workspace.cwd.join(".kiana").join("workflows");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join(format!("{name}.yaml")), yaml).unwrap();
}

const GATED: &str = "\
schema_version: 1
id: gated
entry: gate
nodes:
  - id: gate
    type: human_gate
    prompt: 请确认发布
    end: passed
";

const TOUCH: &str = "\
schema_version: 1
id: touch
entry: touch
nodes:
  - id: touch
    type: command
    argv: [sh, -c, \"echo ran > touched.txt\"]
    end: passed
";

const NOTES: &str = "\
schema_version: 1
id: notes
entry: gate
inputs:
  type: object
  required: [note]
  properties:
    note: {type: string}
nodes:
  - id: gate
    type: human_gate
    prompt: 请确认
    end: passed
";

#[test]
fn flow_help_lists_the_subcommands_and_the_human_gate_step() {
    let w = Workspace::new();
    let output = w.run(&["flow", "--help"]);
    code(&output, 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("kiana flow <command>"), "{stdout}");
    assert!(stdout.contains("kiana flow approve"), "{stdout}");
    assert!(stdout.contains("不会自动批准"), "{stdout}");
}

#[test]
fn flow_without_a_subcommand_is_a_usage_error() {
    let w = Workspace::new();
    let output = w.run(&["flow"]);
    code(&output, 2);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("a flow subcommand is required"), "{stderr}");
}

#[test]
fn flow_unknown_subcommand_is_a_usage_error() {
    let w = Workspace::new();
    let output = w.run(&["flow", "nope"]);
    code(&output, 2);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown flow subcommand"), "{stderr}");
}

#[test]
fn flow_run_stops_at_the_human_gate_and_prints_the_approve_command() {
    let w = Workspace::new();
    write_workflow(&w, "gated", GATED);
    let output = w.run(&["flow", "run", "--yes", "gated"]);
    code(&output, 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("停在人工确认"), "{stdout}");
    let run_id = stdout
        .lines()
        .find_map(|line| line.split("确认后运行：/flow approve ").nth(1))
        .unwrap_or_else(|| panic!("没有确认命令：{stdout}"))
        .trim()
        .to_string();
    let status = w.run(&["flow", "status", &run_id]);
    code(&status, 0);
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("等人工确认"), "{stdout}");
}

#[test]
fn flow_run_without_yes_only_prints_the_preview() {
    let w = Workspace::new();
    write_workflow(&w, "gated", GATED);
    let output = w.run(&["flow", "run", "gated"]);
    code(&output, 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("还没开始"), "{stdout}");
    assert!(stdout.contains("/flow run --yes gated"), "{stdout}");
    assert!(!stdout.contains("停在人工确认"), "{stdout}");
}

#[test]
fn flow_run_quotes_an_argument_with_spaces() {
    let w = Workspace::new();
    write_workflow(&w, "notes", NOTES);
    let output = w.run(&["flow", "run", "--yes", "notes", "note=fix bug"]);
    code(&output, 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("停在人工确认"), "{stdout}");
}

#[test]
fn flow_rejects_the_ephemeral_flag() {
    let w = Workspace::new();
    let output = w.run(&["--ephemeral", "flow", "list"]);
    code(&output, 2);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--ephemeral is not supported by kiana flow"),
        "{stderr}"
    );
}

#[test]
fn flow_help_is_only_recognized_before_the_subcommand() {
    let w = Workspace::new();
    let output = w.run(&["flow", "list", "--help"]);
    code(&output, 0);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("Usage: kiana flow"), "{stdout}");
}

#[test]
fn flow_run_refuses_an_untrusted_project_without_running_commands() {
    let w = Workspace::new();
    write_workflow(&w, "touch", TOUCH);
    fs::write(w.cwd.join(".kiana").join("settings.json"), "{}").unwrap();
    let output = w.run(&["flow", "run", "--yes", "touch"]);
    code(&output, 1);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("项目未信任"), "{stderr}");
    assert!(!w.cwd.join("touched.txt").exists());
}
