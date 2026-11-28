//! WP11-AC08 的 `/memory` 交互分派、固定文案与只读语义。

mod common;

use std::fs;
use std::sync::Once;

use kiana_config::settings::TuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryService, MemoryStore, MemoryType, ScopePaths, WriteBatch,
    WriteSource, read_audit,
};
use serde_json::json;

const ID: &str = "deploy-rule";
const BODY: &str = "Never deploy on Fridays.";
const USAGE: &str =
    "Usage: /memory [status|list|show <id>|edit <id>|rebuild|audit] [--scope user|project]";
const MISSING: &str = "Memory entry not found: nope (project scope). Try \"/memory list\".";
const WRITES: &str =
    "Writes: requireApproval=on, rememberApproval=on, autoApproveSources=extraction";
const ENABLE_HINT: &str =
    "Enable it with \"memory\": { \"enabled\": true } in settings, or set KIANA_MEMORY=1.";

struct Fixture {
    mode: InteractiveMode,
    project: ScopePaths,
    user: ScopePaths,
    workspace: tempfile::TempDir,
    _agent: tempfile::TempDir,
    _engine: common::TestEngine,
}

impl Fixture {
    async fn new(enabled: bool, auto_extract: bool, editor: Option<&str>) -> Self {
        static THEME: Once = Once::new();
        THEME.call_once(|| kiana_theme::init_theme(Some("dark"), false));
        let workspace = tempfile::tempdir().unwrap();
        let project = ScopePaths::project_at(workspace.path());
        let user = ScopePaths::user_at(workspace.path().join("home"));
        let host = common::runtime_host(common::RuntimeHostOptions {
            cwd: Some(workspace.path().to_str().unwrap().into()),
            agent_settings: Some(json!({
                "memory": {
                    "enabled": enabled,
                    "autoExtract": auto_extract,
                    "scopes": {"user": false},
                    "userRoot": user.root,
                },
                "externalEditor": editor,
            })),
            ..Default::default()
        })
        .await;
        let mode = InteractiveMode::new(
            host.runtime,
            InteractiveModeOptions {
                terminal: Some(Box::new(common::TestTerminal::new())),
                tui_mode: Some(TuiMode::Regular),
                ..Default::default()
            },
        );
        Self {
            mode,
            project,
            user,
            workspace,
            _agent: host.temp_dir,
            _engine: host.engine,
        }
    }

    async fn submit(&mut self, command: &str) -> String {
        let before = self.mode.chat_render_text();
        self.mode.test_set_editor_text(command);
        self.mode.test_dispatch_submit(command);
        assert_eq!(self.mode.test_editor_text(), "");
        common::yield_tasks(5).await;
        assert_eq!(self.mode.test_pending_user_input_count(), 0);
        self.output_since(&before)
    }

    fn output_since(&self, before: &str) -> String {
        self.mode
            .chat_render_text()
            .strip_prefix(before)
            .expect("command appends to the chat")
            .trim_start_matches('\n')
            .lines()
            .map(|line| line.strip_prefix(' ').unwrap_or(line).trim_end())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn seed(paths: &ScopePaths, id: &str) {
    let store = MemoryStore::open(paths.clone(), MemoryConfig::default()).unwrap();
    MemoryService::trusted(store)
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                id,
                "Deploy guidance",
                MemoryType::User,
                BODY,
            )),
            WriteSource::Tool,
        )
        .unwrap();
}

#[tokio::test]
async fn memory_command_status_list_show_audit() {
    common::run_local(async {
        for (auto_extract, state) in [(true, "on"), (false, "off")] {
            let mut enabled = Fixture::new(true, auto_extract, None).await;
            assert_eq!(
                enabled.submit("/memory").await,
                format!(
                    "Memory: enabled (autoExtract: {state})\n{WRITES}\nProject scope: {} (revision 0, 0 entries)\nUser scope: {} (not initialized)",
                    enabled.project.root.display(),
                    enabled.user.root.display(),
                )
            );
        }

        let mut fixture = Fixture::new(false, false, None).await;
        seed(&fixture.project, ID);
        seed(&fixture.user, "user-rule");
        assert_eq!(
            fixture.submit("/memory status").await,
            format!(
                "Memory: disabled\n{ENABLE_HINT}\n{WRITES}\nProject scope: {} (revision 1, 1 entries)\nUser scope: {} (revision 1, 1 entries)",
                fixture.project.root.display(),
                fixture.user.root.display(),
            )
        );

        let project_list = format!("Project memory (revision 1):\n  {ID}  user  {ID}  (24 chars)");
        let user_list = "User memory (revision 1):\n  user-rule  user  user-rule  (24 chars)";
        assert_eq!(fixture.submit("/memory list --scope project").await, project_list);
        assert_eq!(fixture.submit("/memory list --scope user").await, user_list);
        assert_eq!(fixture.submit("/memory list").await, format!("{project_list}\n{user_list}"));

        for (command, id, path) in [
            ("/memory show deploy-rule", ID, fixture.project.entry_path(ID)),
            ("/memory show user-rule --scope user", "user-rule", fixture.user.entry_path("user-rule")),
        ] {
            assert_eq!(
                fixture.submit(command).await,
                format!(
                    "id: {id}\nname: {id}\ndescription: Deploy guidance\ntype: user\nrevision: 1\npath: {}\n\n---\n\n{BODY}",
                    path.display(),
                )
            );
        }

        let audit = read_audit(&fixture.project.audit_path).unwrap();
        assert_eq!(
            fixture.submit("/memory audit").await,
            format!(
                "Audit (project, last 1 of 1):\nts_ms={} source=tool op=add outcome=applied entry={ID} revision=1",
                audit[0].ts_ms,
            )
        );

        for i in 2..=21 {
            seed(&fixture.user, &format!("user-rule-{i:02}"));
        }
        let audit = read_audit(&fixture.user.audit_path).unwrap();
        let mut expected = String::from("Audit (user, last 20 of 21):");
        for (i, record) in (2..=21).zip(&audit[1..]) {
            expected.push_str(&format!(
                "\nts_ms={} source=tool op=add outcome=applied entry=user-rule-{i:02} revision={i}",
                record.ts_ms,
            ));
        }
        assert_eq!(fixture.submit("/memory audit --scope user").await, expected);
        assert_eq!(
            fixture.submit("/memory rebuild --scope user").await,
            "User memory index is up to date (revision 21)."
        );
        assert_eq!(
            fixture.submit("/memory rebuild").await,
            "Project memory index is up to date (revision 1)."
        );

        let unsupported = "<!-- kiana-memory-format: 99 -->\n<!-- revision: 1 -->\n";
        fs::write(&fixture.project.index_path, unsupported).unwrap();
        assert_eq!(
            fixture.submit("/memory rebuild").await,
            "Error: memory index uses unsupported format version 99; rerun with --force to rebuild it."
        );
        let backup = fixture.project.root.join("MEMORY.md.bak");
        assert_eq!(
            fixture.submit("/memory rebuild --force").await,
            format!(
                "Rebuilt project memory index: 1 entries, revision 2.\nBacked up previous index to {}.",
                backup.display(),
            )
        );
        assert_eq!(fs::read_to_string(backup).unwrap(), unsupported);
    })
    .await;
}

#[tokio::test]
async fn memory_command_usage_and_missing_entry() {
    common::run_local(async {
        let mut fixture = Fixture::new(false, false, None).await;
        for command in [
            "/memory bogus",
            "/memory show",
            "/memory edit --scope user",
            "/memory list --scope",
            "/memory list --scope bogus",
            "/memory audit --scope project --scope user",
            "/memory show nope extra",
            "/memory audit --force",
            "/memory rebuild --force --force",
        ] {
            assert_eq!(fixture.submit(command).await, USAGE, "{command}");
        }
        assert_eq!(fixture.submit("/memory show nope").await, MISSING);
        assert_eq!(fixture.submit("/memory edit nope").await, MISSING);
    })
    .await;
}

#[tokio::test]
async fn memory_command_does_not_create_directories() {
    common::run_local(async {
        let mut fixture = Fixture::new(false, false, None).await;
        let cwd = fixture.workspace.path().to_owned();
        assert!(!cwd.join(".kiana").exists());
        let status = format!(
            "Memory: disabled\n{ENABLE_HINT}\n{WRITES}\nProject scope: {} (not initialized)\nUser scope: {} (not initialized)",
            fixture.project.root.display(),
            fixture.user.root.display(),
        );
        assert_eq!(fixture.submit("/memory").await, status);
        assert_eq!(fixture.submit("/memory status").await, status);
        assert_eq!(
            fixture.submit("/memory list").await,
            format!(
                "Project memory is not initialized ({}).\nUser memory is not initialized ({}).",
                fixture.project.root.display(),
                fixture.user.root.display(),
            )
        );
        assert_eq!(fixture.submit("/memory show nope").await, MISSING);
        assert_eq!(fixture.submit("/memory bogus").await, USAGE);
        assert_eq!(
            fixture.submit("/memory audit").await,
            format!("Project memory is not initialized ({}).", fixture.project.root.display())
        );
        assert!(!cwd.join(".kiana").exists());
        assert!(!fixture.user.root.exists());
    })
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn memory_command_edit_updates_only_after_a_successful_editor_exit() {
    common::run_local(async {
        let editor_dir = tempfile::tempdir().unwrap();
        let script = editor_dir.path().join("editor.sh");
        let command = format!("sh {}", script.display());
        let fixture = Fixture::new(false, false, Some(&command)).await;
        seed(&fixture.project, ID);
        let path = fixture.project.entry_path(ID);
        let original = fs::read(&path).unwrap();

        for contents in [
            "printf '\\nDraft.\\n' >> \"$1\"\nexit 23\n",
            "printf '\\377' >> \"$1\"\n",
        ] {
            fs::write(&script, contents).unwrap();
            let before = fixture.mode.chat_render_text();
            fixture
                .mode
                .test_handle_memory_command("edit deploy-rule")
                .await;
            assert_eq!(
                fixture.output_since(&before),
                "External editor failed; memory entry was not updated."
            );
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(read_audit(&fixture.project.audit_path).unwrap().len(), 1);
        }

        fs::write(&script, "printf '\\nDeploy on Mondays.\\n' >> \"$1\"\n").unwrap();
        let before = fixture.mode.chat_render_text();
        fixture
            .mode
            .test_handle_memory_command("edit deploy-rule")
            .await;
        assert_eq!(
            fixture.output_since(&before),
            "Updated memory entry deploy-rule (revision 2, project scope)."
        );
        let admin = fixture.mode.session().memory_admin();
        let entry = admin.show(fixture.project.scope, ID).unwrap();
        assert_eq!(entry.revision, 2);
        assert!(entry.body.contains("Deploy on Mondays."));
    })
    .await;
}
