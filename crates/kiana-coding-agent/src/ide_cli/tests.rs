use super::*;
use std::fs;

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

fn install_args(config: &Path, command: &str, extra: &[&str]) -> Vec<String> {
    let mut result = args(&["install", "jetbrains", "--config"]);
    result.push(config.to_string_lossy().into_owned());
    result.push("--command".to_string());
    result.push(command.to_string());
    result.extend(extra.iter().map(|item| item.to_string()));
    result
}

fn uninstall_args(config: &Path, extra: &[&str]) -> Vec<String> {
    let mut result = args(&["uninstall", "jetbrains", "--config"]);
    result.push(config.to_string_lossy().into_owned());
    result.extend(extra.iter().map(|item| item.to_string()));
    result
}

fn run_captured(args: &[String], stdin_is_terminal: bool) -> (i32, String, String) {
    let output = Output::capture();
    let mut confirm = || None;
    let code = run_with(args, &output, stdin_is_terminal, &mut confirm);
    (code, output.captured_stdout(), output.captured_stderr())
}

#[test]
fn install_creates_missing_directory_and_exact_entry() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("home/.jetbrains/acp.json");
    let (code, stdout, stderr) =
        run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(stdout.contains("状态：新增"));
    let text = fs::read_to_string(&config).unwrap();
    assert_eq!(
        text,
        "{\n  \"agent_servers\": {\n    \"Kiana\": {\n      \"command\": \"/opt/kiana\",\n      \"args\": [\n        \"--acp\"\n      ],\n      \"env\": {}\n    }\n  }\n}\n"
    );
}

#[test]
fn install_preserves_other_settings_and_entries() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(
            &config,
            "{\n  \"default_mcp_settings\": {\"use_native_mcp\": true},\n  \"agent_servers\": {\n    \"Other\": {\"command\": \"/bin/other\", \"args\": [], \"env\": {}}\n  },\n  \"unknown_top_level\": [1, 2]\n}\n",
        )
        .unwrap();
    let (code, _, stderr) = run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false);
    assert_eq!(code, 0, "{stderr}");
    let value = kiana_json::parse(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(value["default_mcp_settings"]["use_native_mcp"], true);
    assert_eq!(value["agent_servers"]["Other"]["command"], "/bin/other");
    assert_eq!(value["unknown_top_level"], json!([1, 2]));
    assert_eq!(value["agent_servers"]["Kiana"]["command"], "/opt/kiana");
    assert_eq!(value["agent_servers"]["Kiana"]["args"], json!(["--acp"]));
}

#[test]
fn install_refuses_invalid_json_and_leaves_file_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(&config, "{not json").unwrap();
    let before = fs::read(&config).unwrap();
    let (code, _, stderr) = run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("JSON"), "{stderr}");
    assert!(stderr.contains(&config.display().to_string()), "{stderr}");
    assert_eq!(fs::read(&config).unwrap(), before);
}

#[test]
fn install_refuses_non_object_agent_servers() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(&config, "{\"agent_servers\": []}").unwrap();
    let before = fs::read(&config).unwrap();
    let (code, _, stderr) = run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("agent_servers"), "{stderr}");
    assert!(stderr.contains(&config.display().to_string()), "{stderr}");
    assert_eq!(fs::read(&config).unwrap(), before);
}

#[test]
fn install_refuses_non_object_top_level_and_reports_path() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(&config, "[]").unwrap();
    let (code, _, stderr) = run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("顶层"), "{stderr}");
    assert!(stderr.contains(&config.display().to_string()), "{stderr}");
    assert_eq!(fs::read_to_string(&config).unwrap(), "[]");
}

#[test]
fn install_refuses_existing_empty_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(&config, "").unwrap();
    let (code, _, stderr) = run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("JSON"), "{stderr}");
    assert!(stderr.contains(&config.display().to_string()), "{stderr}");
    assert_eq!(fs::read_to_string(&config).unwrap(), "");
}

#[test]
fn install_refuses_existing_whitespace_config_file() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(&config, " \n\t\n").unwrap();
    let (code, _, stderr) = run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("JSON"), "{stderr}");
    assert!(stderr.contains(&config.display().to_string()), "{stderr}");
    assert_eq!(fs::read_to_string(&config).unwrap(), " \n\t\n");
}

#[test]
fn uninstall_refuses_non_object_agent_servers_and_reports_path() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(&config, "{\"agent_servers\": []}").unwrap();
    let (code, _, stderr) = run_captured(&uninstall_args(&config, &["--yes"]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("agent_servers"), "{stderr}");
    assert!(stderr.contains(&config.display().to_string()), "{stderr}");
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "{\"agent_servers\": []}"
    );
}

#[test]
fn empty_equal_form_config_and_command_values_are_rejected() {
    let (code, _, stderr) = run_captured(&args(&["install", "jetbrains", "--config="]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("--config 缺少参数"), "{stderr}");

    let (code, _, stderr) = run_captured(&args(&["install", "jetbrains", "--command="]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("--command 缺少参数"), "{stderr}");

    let (code, _, stderr) = run_captured(&args(&["uninstall", "jetbrains", "--config="]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("--config 缺少参数"), "{stderr}");
}

#[test]
fn install_is_idempotent_when_entry_already_matches() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    let first = install_args(&config, "/opt/kiana", &["--yes"]);
    assert_eq!(run_captured(&first, false).0, 0);
    let after_first = fs::read(&config).unwrap();
    let (code, stdout, _) = run_captured(&first, false);
    assert_eq!(code, 0);
    assert!(stdout.contains("状态：已配置"));
    assert_eq!(fs::read(&config).unwrap(), after_first);
}

#[test]
fn install_updates_a_different_existing_entry() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(
            &config,
            "{\"agent_servers\":{\"Kiana\":{\"command\":\"/old/kiana\",\"args\":[\"--acp\"],\"env\":{}}}}\n",
        )
        .unwrap();
    let (code, stdout, _) = run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false);
    assert_eq!(code, 0);
    assert!(stdout.contains("状态：更新"));
    let value = kiana_json::parse(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(value["agent_servers"]["Kiana"]["command"], "/opt/kiana");
}

#[test]
fn install_dry_run_does_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    let (code, stdout, _) =
        run_captured(&install_args(&config, "/opt/kiana", &["--dry-run"]), false);
    assert_eq!(code, 0);
    assert!(stdout.contains("--dry-run"));
    assert!(!config.exists());
}

#[test]
fn install_without_yes_in_non_tty_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    let (code, _, stderr) = run_captured(&install_args(&config, "/opt/kiana", &[]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("--yes"), "{stderr}");
    assert!(!config.exists());
}

#[test]
fn install_confirmation_flow_uses_injected_answer() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    let args = install_args(&config, "/opt/kiana", &[]);

    let output = Output::capture();
    let mut yes = || Some(true);
    assert_eq!(run_with(&args, &output, true, &mut yes), 0);
    assert!(config.exists());

    let other = dir.path().join("other.json");
    let args = install_args(&other, "/opt/kiana", &[]);
    let output = Output::capture();
    let mut no = || Some(false);
    assert_eq!(run_with(&args, &output, true, &mut no), 1);
    assert!(!other.exists());
}

#[test]
fn uninstall_removes_only_kiana_and_preserves_other_content() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(
            &config,
            "{\n  \"default_mcp_settings\": {\"use_native_mcp\": true},\n  \"agent_servers\": {\n    \"Kiana\": {\"command\": \"/opt/kiana\", \"args\": [\"--acp\"], \"env\": {}},\n    \"Other\": {\"command\": \"/bin/other\", \"args\": [], \"env\": {}}\n  }\n}\n",
        )
        .unwrap();
    let (code, stdout, stderr) = run_captured(&uninstall_args(&config, &["--yes"]), false);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("状态：移除"));
    let value = kiana_json::parse(&fs::read_to_string(&config).unwrap()).unwrap();
    assert!(value["agent_servers"].get("Kiana").is_none());
    assert_eq!(value["agent_servers"]["Other"]["command"], "/bin/other");
    assert_eq!(value["default_mcp_settings"]["use_native_mcp"], true);
}

#[test]
fn uninstall_keeps_empty_agent_servers_document() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    assert_eq!(
        run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false).0,
        0
    );
    let (code, _, _) = run_captured(&uninstall_args(&config, &["--yes"]), false);
    assert_eq!(code, 0);
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "{\n  \"agent_servers\": {}\n}\n"
    );
}

#[test]
fn uninstall_is_idempotent_when_entry_or_file_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    let (code, _, _) = run_captured(&uninstall_args(&config, &["--yes"]), false);
    assert_eq!(code, 0);
    assert!(!config.exists());

    fs::write(&config, "{\"agent_servers\":{}}\n").unwrap();
    let (code, stdout, _) = run_captured(&uninstall_args(&config, &["--yes"]), false);
    assert_eq!(code, 0);
    assert!(stdout.contains("无变化"));
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "{\"agent_servers\":{}}\n"
    );
}

#[test]
fn uninstall_refuses_invalid_json() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    fs::write(&config, "{broken").unwrap();
    let (code, _, stderr) = run_captured(&uninstall_args(&config, &["--yes"]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("JSON"), "{stderr}");
    assert_eq!(fs::read_to_string(&config).unwrap(), "{broken");
}

#[test]
fn uninstall_dry_run_does_not_write() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    assert_eq!(
        run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false).0,
        0
    );
    let before = fs::read(&config).unwrap();
    let (code, stdout, _) = run_captured(&uninstall_args(&config, &["--dry-run"]), false);
    assert_eq!(code, 0);
    assert!(stdout.contains("--dry-run"));
    assert_eq!(fs::read(&config).unwrap(), before);
}

#[test]
fn uninstall_without_yes_in_non_tty_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    assert_eq!(
        run_captured(&install_args(&config, "/opt/kiana", &["--yes"]), false).0,
        0
    );
    let before = fs::read(&config).unwrap();
    let (code, _, stderr) = run_captured(&uninstall_args(&config, &[]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("--yes"), "{stderr}");
    assert_eq!(fs::read(&config).unwrap(), before);
}

#[test]
fn unknown_ide_and_missing_ide_print_usage() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    let (code, _, stderr) = run_captured(
        &args(&[
            "install",
            "vscode",
            "--config",
            &config.to_string_lossy(),
            "--yes",
        ]),
        false,
    );
    assert_eq!(code, 1);
    assert!(stderr.contains("Usage: kiana ide"), "{stderr}");

    let (code, _, stderr) = run_captured(&args(&["install"]), false);
    assert_eq!(code, 1);
    assert!(stderr.contains("Usage: kiana ide"), "{stderr}");
}

#[test]
fn help_prints_usage() {
    let (code, stdout, stderr) = run_captured(&args(&["--help"]), false);
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    assert!(stdout.contains("Usage: kiana ide install jetbrains"));
    assert!(stdout.contains("\n       kiana ide uninstall jetbrains"));
    assert!(!stdout.contains("Usage: kiana ide uninstall jetbrains"));
}

#[test]
fn install_uses_current_executable_when_command_is_omitted() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    let mut argv = args(&["install", "jetbrains", "--config"]);
    argv.push(config.to_string_lossy().into_owned());
    argv.push("--yes".to_string());
    assert_eq!(run_captured(&argv, false).0, 0);
    let value = kiana_json::parse(&fs::read_to_string(&config).unwrap()).unwrap();
    let command = value["agent_servers"]["Kiana"]["command"].as_str().unwrap();
    assert!(Path::new(command).is_absolute(), "{command}");
}

#[test]
fn relative_command_is_made_absolute() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("acp.json");
    let (code, _, _) = run_captured(&install_args(&config, "kiana", &["--yes"]), false);
    assert_eq!(code, 0);
    let value = kiana_json::parse(&fs::read_to_string(&config).unwrap()).unwrap();
    let command = value["agent_servers"]["Kiana"]["command"].as_str().unwrap();
    assert!(Path::new(command).is_absolute(), "{command}");
}
