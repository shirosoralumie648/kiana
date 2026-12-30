//! `kiana import` 的端到端验收：发现、预览、应用、幂等、撤销与密钥脱敏。

use std::fs;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use kiana_json::parse;
use serde_json::{Value, json};
use tokio::process::Command;

fn create_workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("workspace");
    fs::create_dir_all(root.path().join("agent")).expect("agent dir");
    fs::create_dir_all(root.path().join("project")).expect("project dir");
    root
}

fn write_text(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(&path, text).expect("write file");
}

fn write_json(root: &Path, rel: &str, value: &Value) {
    write_text(root, rel, &kiana_json::stringify_pretty(value, 2));
}

fn read_text(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap_or_else(|error| panic!("read {rel}: {error}"))
}

fn exists(root: &Path, rel: &str) -> bool {
    root.join(rel).exists()
}

async fn run_cli(root: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command
        .args(args)
        .current_dir(root.join("project"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("APPDATA", root.join("appdata"))
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .env(
            "KIANA_PACKAGE_DIR",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
        )
        .env("KIANA_OFFLINE", "1")
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("FORCE_COLOR", "0")
        .env("TERM", "dumb")
        .env("NO_PROXY", "127.0.0.1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(30), async {
        let child = command.spawn().expect("spawn kiana");
        child.wait_with_output().await.expect("run kiana")
    })
    .await
    .unwrap_or_else(|_| panic!("kiana {args:?} did not exit within 30s"))
}

fn stderr_text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout_json(output: &Output) -> Value {
    let text = String::from_utf8_lossy(&output.stdout);
    parse(&text).unwrap_or_else(|error| panic!("stdout is not JSON: {error}: {text}"))
}

fn items(manifest: &Value) -> &Vec<Value> {
    manifest["items"].as_array().expect("items array")
}

fn item<'a>(manifest: &'a Value, id: &str) -> &'a Value {
    items(manifest)
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("missing item {id}: {manifest}"))
}

fn find_item<'a>(manifest: &'a Value, prefix: &str) -> &'a Value {
    let found: Vec<&Value> = items(manifest)
        .iter()
        .filter(|item| item["id"].as_str().is_some_and(|id| id.starts_with(prefix)))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "expected one item with prefix {prefix}: {found:?}"
    );
    found[0]
}

fn result_row<'a>(output: &'a Value, id: &str) -> &'a Value {
    output["results"]
        .as_array()
        .expect("results array")
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("missing result row {id}: {output}"))
}

fn trust_project(root: &Path) {
    let canonical = fs::canonicalize(root.join("project")).expect("canonicalize project");
    let mut map = serde_json::Map::new();
    map.insert(canonical.to_string_lossy().into_owned(), Value::Bool(true));
    fs::write(
        root.join("agent/trust.json"),
        kiana_json::stringify_pretty(&Value::Object(map), 2),
    )
    .expect("write trust.json");
}

fn desktop_config_rel() -> &'static str {
    if cfg!(target_os = "macos") {
        "Library/Application Support/Claude/claude_desktop_config.json"
    } else if cfg!(target_os = "windows") {
        "appdata/Claude/claude_desktop_config.json"
    } else {
        ".config/Claude/claude_desktop_config.json"
    }
}

fn write_claude_prompt(root: &Path, rel: &str, description: &str) {
    write_text(
        root,
        rel,
        &format!("---\ndescription: {description}\n---\n\nDo the thing.\n"),
    );
}

fn write_claude_skill(root: &Path, rel: &str, name: &str) {
    write_text(
        root,
        rel,
        &format!("---\nname: {name}\ndescription: {name} skill\n---\n\nDo the skill.\n"),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn import_help_lists_options() {
    let root = create_workspace();
    let output = run_cli(root.path(), &["import", "--help"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(stdout.contains("kiana import [options]"), "{stdout}");
    assert!(stdout.contains("--from"));
    assert!(stdout.contains("--apply"));
    assert!(stdout.contains("--undo-all"));
    assert!(stdout.contains("--json"));
}

#[tokio::test(flavor = "current_thread")]
async fn empty_workspace_manifest_is_empty() {
    let root = create_workspace();
    let output = run_cli(root.path(), &["import", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let manifest = stdout_json(&output);
    assert_eq!(items(&manifest).len(), 0);
    assert_eq!(manifest["summary"]["usable"], 0);
    assert_eq!(manifest["summary"]["needsChanges"], 0);
    assert_eq!(manifest["summary"]["cannotImport"], 0);
    assert_eq!(manifest["summary"]["selected"], 0);
    let tools = manifest["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 5);
    for tool in tools {
        assert_eq!(tool["detected"].as_bool(), Some(false), "{tool}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn preview_classifies_usable_items_without_writing() {
    let root = create_workspace();
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");
    write_claude_prompt(root.path(), ".claude/commands/review.md", "Review the diff");
    write_claude_skill(root.path(), ".claude/skills/my-skill/SKILL.md", "my-skill");
    write_json(
        root.path(),
        ".claude/settings.json",
        &json!({"model": "claude-x", "permissions": {"allow": ["Bash(git status:*)"]}}),
    );

    let output = run_cli(root.path(), &["import", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let manifest = stdout_json(&output);

    let instruction = item(&manifest, "claude:instruction:global:CLAUDE.md");
    assert_eq!(instruction["status"], "usable");
    assert_eq!(instruction["kind"], "instruction");
    assert_eq!(instruction["scope"], "global");
    assert_eq!(instruction["selected"].as_bool(), Some(true));

    let prompt = item(&manifest, "claude:prompt:global:review");
    assert_eq!(prompt["status"], "usable");
    assert_eq!(prompt["selected"].as_bool(), Some(true));

    let skill = item(&manifest, "claude:skill:global:my-skill");
    assert_eq!(skill["status"], "usable");
    assert_eq!(skill["selected"].as_bool(), Some(true));

    let model = item(&manifest, "claude:commonSetting:global:model");
    assert_eq!(model["status"], "usable");

    let rule = find_item(&manifest, "claude:permissionRule:global:allow:");
    assert_eq!(rule["status"], "usable");
    assert_eq!(rule["selected"].as_bool(), Some(true));

    assert_eq!(manifest["summary"]["usable"], 5);
    assert_eq!(manifest["summary"]["needsChanges"], 0);
    assert_eq!(manifest["summary"]["cannotImport"], 0);
    assert_eq!(manifest["summary"]["selected"], 5);

    assert!(!exists(root.path(), "agent/AGENTS.md"));
    assert!(!exists(root.path(), "agent/import/state.json"));
    assert!(!exists(root.path(), "agent/prompts/review.md"));
}

#[tokio::test(flavor = "current_thread")]
async fn untrusted_project_items_need_trust() {
    let root = create_workspace();
    write_json(
        root.path(),
        "project/.claude/settings.json",
        &json!({"model": "claude-project"}),
    );
    write_claude_prompt(
        root.path(),
        "project/.claude/commands/hello.md",
        "Say hello",
    );

    let output = run_cli(root.path(), &["import", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let manifest = stdout_json(&output);
    for id in [
        "claude:commonSetting:project:model",
        "claude:prompt:project:hello",
    ] {
        let entry = item(&manifest, id);
        assert_eq!(entry["status"], "needsChanges", "{entry}");
        assert_eq!(entry["importable"].as_bool(), Some(false), "{entry}");
        assert!(
            entry["reason"]
                .as_str()
                .unwrap_or("")
                .contains("项目未受信任"),
            "{entry}"
        );
    }

    trust_project(root.path());
    let output = run_cli(root.path(), &["import", "--json"]).await;
    let manifest = stdout_json(&output);
    for id in [
        "claude:commonSetting:project:model",
        "claude:prompt:project:hello",
    ] {
        let entry = item(&manifest, id);
        assert_eq!(entry["status"], "usable", "{entry}");
        assert_eq!(entry["selected"].as_bool(), Some(true), "{entry}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn already_supported_project_items_are_not_selectable() {
    let root = create_workspace();
    write_text(root.path(), "project/CLAUDE.md", "# Project rules\n");
    write_text(
        root.path(),
        "project/.claude/agents/reviewer.md",
        "# Reviewer\n",
    );
    write_text(root.path(), "project/.claude/rules/style.md", "# Style\n");
    write_text(root.path(), "project/AGENTS.md", "# Agents\n");

    let output = run_cli(root.path(), &["import", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let manifest = stdout_json(&output);
    for id in [
        "claude:instruction:project:CLAUDE.md",
        "claude:agent:project:reviewer",
        "claude:rule:project:style",
        "codex:instruction:project:AGENTS.md",
    ] {
        let entry = item(&manifest, id);
        assert_eq!(entry["alreadySupported"].as_bool(), Some(true), "{entry}");
        assert_eq!(entry["importable"].as_bool(), Some(false), "{entry}");
        assert_eq!(entry["selected"].as_bool(), Some(false), "{entry}");
    }

    let output = run_cli(
        root.path(),
        &[
            "import",
            "--json",
            "--select",
            "claude:instruction:project:CLAUDE.md",
        ],
    )
    .await;
    assert_eq!(output.status.code(), Some(2), "{}", stderr_text(&output));
    assert!(stderr_text(&output).contains("不能选择不可导入的项"));
}

#[tokio::test(flavor = "current_thread")]
async fn apply_writes_instruction_prompt_and_skill() {
    let root = create_workspace();
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");
    write_claude_prompt(root.path(), ".claude/commands/review.md", "Review the diff");
    write_claude_skill(root.path(), ".claude/skills/my-skill/SKILL.md", "my-skill");
    let source_before = read_text(root.path(), ".claude/CLAUDE.md");

    let output = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let result = stdout_json(&output);
    let import_id = result["importId"].as_str().expect("importId string");
    assert!(!import_id.is_empty());
    for id in [
        "claude:instruction:global:CLAUDE.md",
        "claude:prompt:global:review",
        "claude:skill:global:my-skill",
    ] {
        assert_eq!(result_row(&result, id)["outcome"], "applied", "{result}");
    }

    let instruction_file = read_text(root.path(), "agent/AGENTS.md");
    assert!(
        instruction_file.contains("<!-- kiana-import:"),
        "{instruction_file}"
    );
    assert!(instruction_file.contains("Use tabs."), "{instruction_file}");
    assert!(exists(root.path(), "agent/prompts/review.md"));
    assert!(exists(root.path(), "agent/skills/my-skill/SKILL.md"));
    assert_eq!(read_text(root.path(), ".claude/CLAUDE.md"), source_before);

    let state = parse(&read_text(root.path(), "agent/import/state.json")).expect("state JSON");
    let batches = state["batches"].as_array().expect("batches");
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0]["importId"], import_id);
    assert_eq!(batches[0]["items"].as_array().expect("items").len(), 3);
}

#[tokio::test(flavor = "current_thread")]
async fn reimport_is_idempotent() {
    let root = create_workspace();
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");
    write_claude_prompt(root.path(), ".claude/commands/review.md", "Review the diff");

    let first = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    assert_eq!(first.status.code(), Some(0), "{}", stderr_text(&first));
    let first = stdout_json(&first);
    assert!(!first["importId"].as_str().unwrap_or("").is_empty());

    let preview = run_cli(root.path(), &["import", "--json"]).await;
    let manifest = stdout_json(&preview);
    for id in [
        "claude:instruction:global:CLAUDE.md",
        "claude:prompt:global:review",
    ] {
        let entry = item(&manifest, id);
        assert_eq!(entry["alreadyImported"].as_bool(), Some(true), "{entry}");
        assert_eq!(entry["selected"].as_bool(), Some(false), "{entry}");
    }
    assert_eq!(manifest["summary"]["selected"], 0);

    let again = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    assert_eq!(again.status.code(), Some(0), "{}", stderr_text(&again));
    let again = stdout_json(&again);
    assert_eq!(again["importId"], "");
    for row in again["results"].as_array().expect("results") {
        assert_eq!(row["outcome"], "alreadyImported", "{row}");
    }

    let instruction_file = read_text(root.path(), "agent/AGENTS.md");
    assert_eq!(instruction_file.matches("Use tabs.").count(), 1);
    let state = parse(&read_text(root.path(), "agent/import/state.json")).expect("state JSON");
    assert_eq!(state["batches"].as_array().expect("batches").len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn skip_leaves_item_unapplied() {
    let root = create_workspace();
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");
    write_claude_prompt(root.path(), ".claude/commands/review.md", "Review the diff");

    let preview = run_cli(
        root.path(),
        &["import", "--json", "--skip", "claude:prompt:global:review"],
    )
    .await;
    assert_eq!(preview.status.code(), Some(0), "{}", stderr_text(&preview));
    let manifest = stdout_json(&preview);
    assert_eq!(
        item(&manifest, "claude:prompt:global:review")["selected"].as_bool(),
        Some(false)
    );
    assert_eq!(
        item(&manifest, "claude:instruction:global:CLAUDE.md")["selected"].as_bool(),
        Some(true)
    );
    assert_eq!(manifest["summary"]["selected"], 1);

    let output = run_cli(
        root.path(),
        &[
            "import",
            "--apply",
            "--json",
            "--skip",
            "claude:prompt:global:review",
        ],
    )
    .await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let result = stdout_json(&output);
    let row = result_row(&result, "claude:prompt:global:review");
    assert_eq!(row["outcome"], "skipped");
    assert_eq!(row["reason"], "未勾选");
    assert!(!exists(root.path(), "agent/prompts/review.md"));
    assert!(exists(root.path(), "agent/AGENTS.md"));
}

#[tokio::test(flavor = "current_thread")]
async fn mcp_secrets_are_stripped_and_login_hinted() {
    let root = create_workspace();
    write_json(
        root.path(),
        ".claude.json",
        &json!({
            "mcpServers": {
                "docs": {
                    "command": "npx",
                    "args": ["-y", "docs-mcp"],
                    "env": {"API_KEY": "sk-live-1234567890"}
                },
                "remote": {
                    "url": "https://example.com/mcp",
                    "headers": {"Authorization": "Bearer abcdef123456"}
                }
            }
        }),
    );

    let preview = run_cli(root.path(), &["import", "--json"]).await;
    assert_eq!(preview.status.code(), Some(0), "{}", stderr_text(&preview));
    let preview_text = String::from_utf8_lossy(&preview.stdout).into_owned();
    assert!(!preview_text.contains("sk-live-1234567890"));
    assert!(!preview_text.contains("abcdef123456"));
    let manifest = stdout_json(&preview);

    let docs = item(&manifest, "claude:mcp:global:docs");
    assert_eq!(docs["status"], "needsChanges");
    assert_eq!(docs["importable"].as_bool(), Some(true));
    assert_eq!(docs["needsLogin"].as_bool(), Some(true));
    assert!(
        docs["reason"]
            .as_str()
            .unwrap_or("")
            .contains("已去除疑似密钥字段")
    );
    assert!(
        docs["secretKeys"]
            .as_array()
            .expect("secretKeys")
            .iter()
            .any(|key| key == "API_KEY"),
        "{docs}"
    );

    let remote = item(&manifest, "claude:mcp:global:remote");
    assert_eq!(remote["status"], "needsChanges");
    assert_eq!(remote["needsLogin"].as_bool(), Some(true));
    assert!(
        !remote["secretKeys"]
            .as_array()
            .expect("secretKeys")
            .is_empty()
    );

    let output = run_cli(
        root.path(),
        &[
            "import",
            "--apply",
            "--json",
            "--select",
            "claude:mcp:global:docs",
            "--select",
            "claude:mcp:global:remote",
        ],
    )
    .await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let result = stdout_json(&output);
    let reauth = result["reauth"].as_array().expect("reauth array");
    assert_eq!(reauth.len(), 2, "{result}");
    assert!(
        reauth
            .iter()
            .any(|row| row["server"] == "docs" && row["hint"] == "kiana mcp login docs")
    );
    assert!(
        reauth
            .iter()
            .any(|row| row["server"] == "remote" && row["hint"] == "kiana mcp login remote")
    );

    let mcp_text = read_text(root.path(), "agent/mcp.json");
    assert!(!mcp_text.contains("sk-live-1234567890"));
    assert!(!mcp_text.contains("abcdef123456"));
    let mcp = parse(&mcp_text).expect("mcp.json JSON");
    assert_eq!(mcp["mcpServers"]["docs"]["command"], "npx");
    assert_eq!(
        mcp["mcpServers"]["remote"]["url"],
        "https://example.com/mcp"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn hooks_are_staged_for_review_only() {
    let root = create_workspace();
    write_json(
        root.path(),
        ".claude/settings.json",
        &json!({
            "hooks": {
                "PreToolUse": [{
                    "matcher": "Bash",
                    "hooks": [{"type": "command", "command": "echo hi"}]
                }]
            }
        }),
    );

    let preview = run_cli(root.path(), &["import", "--json"]).await;
    assert_eq!(preview.status.code(), Some(0), "{}", stderr_text(&preview));
    let manifest = stdout_json(&preview);
    let hook = find_item(&manifest, "claude:hook:global:PreToolUse:");
    assert_eq!(hook["status"], "needsChanges");
    assert_eq!(hook["requiresReview"].as_bool(), Some(true));
    assert_eq!(hook["importable"].as_bool(), Some(true));
    assert_eq!(hook["selected"].as_bool(), Some(false));
    let hook_id = hook["id"].as_str().expect("hook id").to_string();

    let output = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let result = stdout_json(&output);
    assert_eq!(result["importId"], "");
    assert_eq!(result_row(&result, &hook_id)["outcome"], "skipped");
    assert_eq!(result_row(&result, &hook_id)["reason"], "未勾选");
    assert!(!exists(root.path(), "agent/import/pending-hooks.json"));
    assert!(!exists(root.path(), "agent/settings.json"));

    let output = run_cli(
        root.path(),
        &["import", "--apply", "--json", "--select", &hook_id],
    )
    .await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let result = stdout_json(&output);
    assert_eq!(result_row(&result, &hook_id)["outcome"], "staged");

    let pending = parse(&read_text(root.path(), "agent/import/pending-hooks.json"))
        .expect("pending-hooks JSON");
    let hooks = pending["hooks"].as_array().expect("hooks array");
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0]["enabled"].as_bool(), Some(false));
    assert_eq!(hooks[0]["event"], "PreToolUse");
    assert_eq!(hooks[0]["matcher"], "Bash");
    assert_eq!(hooks[0]["handler"]["command"], "echo hi");
    assert_eq!(hooks[0]["itemId"], hook_id.as_str());
    assert!(!exists(root.path(), "agent/settings.json"));

    let again = run_cli(root.path(), &["import", "--json"]).await;
    let manifest = stdout_json(&again);
    let hook = item(&manifest, &hook_id);
    assert_eq!(hook["alreadyImported"].as_bool(), Some(true));
    assert_eq!(hook["reason"], "已暂存待审核，无需重复暂存");
}

#[tokio::test(flavor = "current_thread")]
async fn settings_permissions_and_model_roundtrip() {
    let root = create_workspace();
    write_json(
        root.path(),
        ".claude/settings.json",
        &json!({
            "model": "claude-x",
            "env": {"FOO": "bar"},
            "permissions": {
                "allow": ["Bash(git status:*)"],
                "defaultMode": "default",
                "additionalDirectories": ["/tmp/kiana-import-extra"]
            }
        }),
    );

    let output = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let result = stdout_json(&output);
    assert!(!result["importId"].as_str().unwrap_or("").is_empty());

    let settings = parse(&read_text(root.path(), "agent/settings.json")).expect("settings JSON");
    assert_eq!(settings["defaultModel"], "claude-x");
    assert_eq!(settings["env"]["FOO"], "bar");
    assert_eq!(settings["permissions"]["mode"], "default");
    let allow = settings["permissions"]["allow"].as_array().expect("allow");
    assert!(
        allow.iter().any(|rule| rule == "Bash(git status:*)"),
        "{allow:?}"
    );
    let dirs = settings["permissions"]["additionalDirectories"]
        .as_array()
        .expect("additionalDirectories");
    assert!(dirs.iter().any(|dir| dir == "/tmp/kiana-import-extra"));

    let preview = run_cli(root.path(), &["import", "--json"]).await;
    let manifest = stdout_json(&preview);
    for entry in items(&manifest) {
        assert_eq!(entry["alreadyImported"].as_bool(), Some(true), "{entry}");
    }

    let undo = run_cli(root.path(), &["import", "--undo", "--json"]).await;
    assert_eq!(undo.status.code(), Some(0), "{}", stderr_text(&undo));
    let undo = stdout_json(&undo);
    assert_eq!(undo["undone"].as_array().expect("undone").len(), 1);
    assert!(!exists(root.path(), "agent/settings.json"));
}

#[tokio::test(flavor = "current_thread")]
async fn undo_removes_applied_items() {
    let root = create_workspace();
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");
    write_claude_prompt(root.path(), ".claude/commands/review.md", "Review the diff");
    write_claude_skill(root.path(), ".claude/skills/my-skill/SKILL.md", "my-skill");

    let applied = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    let applied = stdout_json(&applied);
    let import_id = applied["importId"].as_str().expect("importId").to_string();

    let undo = run_cli(root.path(), &["import", "--undo", "--json"]).await;
    assert_eq!(undo.status.code(), Some(0), "{}", stderr_text(&undo));
    let undo = stdout_json(&undo);
    assert_eq!(undo["undone"].as_array().expect("undone").len(), 1);
    assert_eq!(undo["undone"][0], import_id.as_str());
    for row in undo["results"].as_array().expect("results") {
        assert_eq!(row["outcome"], "undone", "{row}");
    }

    assert!(!exists(root.path(), "agent/AGENTS.md"));
    assert!(!exists(root.path(), "agent/prompts/review.md"));
    assert!(!exists(root.path(), "agent/skills/my-skill/SKILL.md"));
    let state = parse(&read_text(root.path(), "agent/import/state.json")).expect("state JSON");
    assert_eq!(state["batches"].as_array().expect("batches").len(), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn undo_and_undo_all_process_batches_in_reverse() {
    let root = create_workspace();
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");
    let first = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    let first = stdout_json(&first);
    let first_id = first["importId"]
        .as_str()
        .expect("first importId")
        .to_string();

    write_claude_prompt(root.path(), ".claude/commands/review.md", "Review the diff");
    let second = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    let second = stdout_json(&second);
    let second_id = second["importId"]
        .as_str()
        .expect("second importId")
        .to_string();
    assert_ne!(first_id, second_id);

    let undo = run_cli(root.path(), &["import", "--undo", "--json"]).await;
    assert_eq!(undo.status.code(), Some(0), "{}", stderr_text(&undo));
    let undo = stdout_json(&undo);
    assert_eq!(undo["undone"].as_array().expect("undone").len(), 1);
    assert_eq!(undo["undone"][0], second_id.as_str());
    let state = parse(&read_text(root.path(), "agent/import/state.json")).expect("state JSON");
    assert_eq!(state["batches"].as_array().expect("batches").len(), 1);

    let undo_all = run_cli(root.path(), &["import", "--undo-all", "--json"]).await;
    assert_eq!(
        undo_all.status.code(),
        Some(0),
        "{}",
        stderr_text(&undo_all)
    );
    let undo_all = stdout_json(&undo_all);
    assert_eq!(undo_all["undone"][0], first_id.as_str());
    let state = parse(&read_text(root.path(), "agent/import/state.json")).expect("state JSON");
    assert_eq!(state["batches"].as_array().expect("batches").len(), 0);
    assert!(!exists(root.path(), "agent/AGENTS.md"));
}

#[tokio::test(flavor = "current_thread")]
async fn undo_skips_externally_modified_target() {
    let root = create_workspace();
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");
    let applied = run_cli(root.path(), &["import", "--apply", "--json"]).await;
    assert_eq!(applied.status.code(), Some(0), "{}", stderr_text(&applied));

    let modified = read_text(root.path(), "agent/AGENTS.md").replace("Use tabs.", "Use spaces.");
    write_text(root.path(), "agent/AGENTS.md", &modified);

    let undo = run_cli(root.path(), &["import", "--undo", "--json"]).await;
    assert_eq!(undo.status.code(), Some(1), "{}", stderr_text(&undo));
    let undo = stdout_json(&undo);
    assert_eq!(undo["undone"].as_array().expect("undone").len(), 0);
    let row = result_row(&undo, "claude:instruction:global:CLAUDE.md");
    assert_eq!(row["outcome"], "skipped");
    assert_eq!(row["reason"], "目标已被外部修改，跳过撤销");
    assert!(read_text(root.path(), "agent/AGENTS.md").contains("Use spaces."));
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_arguments_exit_two() {
    let root = create_workspace();
    let missing = root.path().join("missing-dir");
    let missing = missing.to_string_lossy().into_owned();
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["import", "--bogus"], "未知选项：--bogus"),
        (vec!["import", "--from", "nope"], "非法的 --from 值：nope"),
        (vec!["import", "--scope", "nope"], "非法的 --scope 值：nope"),
        (vec!["import", "--project", &missing], "项目目录不存在："),
        (
            vec!["import", "--select", "nope:id"],
            "未知的 item id：nope:id",
        ),
        (vec!["import", "--dry-run", "--apply"], "不能同时使用"),
        (vec!["import", "--undo", "--undo-all"], "不能同时使用"),
        (vec!["import", "extra"], "未知参数：extra"),
        (vec!["import", "--undo", "--select", "x"], "不能与 --apply"),
    ];
    for (args, expected) in cases {
        let output = run_cli(root.path(), &args).await;
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr_text(&output)
        );
        assert!(
            stderr_text(&output).contains(expected),
            "{args:?}: {}",
            stderr_text(&output)
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn no_config_and_ephemeral_block_apply() {
    let root = create_workspace();
    let output = run_cli(root.path(), &["--no-config", "import", "--apply"]).await;
    assert_eq!(output.status.code(), Some(1), "{}", stderr_text(&output));
    assert!(stderr_text(&output).contains("使用 --no-config 时不能应用或撤销导入"));

    let output = run_cli(root.path(), &["--ephemeral", "import"]).await;
    assert_eq!(output.status.code(), Some(1), "{}", stderr_text(&output));
    assert!(stderr_text(&output).contains("unavailable with --ephemeral"));
    assert!(output.stdout.is_empty());

    let output = run_cli(root.path(), &["import", "--undo", "--json"]).await;
    assert_eq!(output.status.code(), Some(1), "{}", stderr_text(&output));
    assert!(stderr_text(&output).contains("没有可撤销的导入"));
}

#[tokio::test(flavor = "current_thread")]
async fn codex_toml_parse_error_is_reported() {
    let root = create_workspace();
    write_text(root.path(), ".codex/config.toml", "[[mcp_servers]]\n");

    let output = run_cli(root.path(), &["import", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let manifest = stdout_json(&output);
    let broken = item(&manifest, "codex:commonSetting:global:config.toml");
    assert_eq!(broken["status"], "cannotImport");
    assert!(
        broken["reason"]
            .as_str()
            .unwrap_or("")
            .contains("config.toml 解析失败："),
        "{broken}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn from_filter_limits_to_gemini() {
    let root = create_workspace();
    write_json(
        root.path(),
        ".gemini/settings.json",
        &json!({"model": "gemini-x"}),
    );
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");

    let output = run_cli(root.path(), &["import", "--json", "--from", "gemini"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let manifest = stdout_json(&output);
    assert!(!items(&manifest).is_empty());
    for entry in items(&manifest) {
        assert_eq!(entry["tool"], "gemini", "{entry}");
    }
    let model = item(&manifest, "gemini:commonSetting:global:model");
    assert_eq!(model["status"], "usable");
    let tools = manifest["tools"].as_array().expect("tools array");
    let gemini = tools
        .iter()
        .find(|tool| tool["tool"] == "gemini")
        .expect("gemini tool");
    assert_eq!(gemini["detected"].as_bool(), Some(true));
    let claude = tools
        .iter()
        .find(|tool| tool["tool"] == "claude")
        .expect("claude tool");
    assert_eq!(claude["detected"].as_bool(), Some(false));
}

#[tokio::test(flavor = "current_thread")]
async fn all_five_tools_are_detected() {
    let root = create_workspace();
    write_text(root.path(), ".claude/CLAUDE.md", "Use tabs.\n");
    write_json(
        root.path(),
        desktop_config_rel(),
        &json!({"mcpServers": {"desktop-docs": {"command": "npx", "args": ["-y", "desktop-docs"]}}}),
    );
    write_text(root.path(), ".codex/AGENTS.md", "# Codex\n");
    write_text(
        root.path(),
        "project/.cursor/rules/style.mdc",
        "---\ndescription: style\n---\n\nBe nice.\n",
    );
    write_text(root.path(), ".gemini/GEMINI.md", "# Gemini\n");

    let output = run_cli(root.path(), &["import", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr_text(&output));
    let manifest = stdout_json(&output);
    let tools = manifest["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 5);
    for tool in tools {
        assert_eq!(tool["detected"].as_bool(), Some(true), "{tool}");
    }
    let desktop = item(&manifest, "claude-desktop:mcp:global:desktop-docs");
    assert_eq!(desktop["status"], "usable", "{desktop}");
}
