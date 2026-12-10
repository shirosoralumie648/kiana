//! WP11-AC08 的 `/memory` 交互分派、固定文案与只读语义。

mod common;

use std::fs;
use std::sync::Once;

use kiana_config::settings::TuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_memory::{
    MEMORY_TTL_MS, MemoryConfig, MemoryEntryDraft, MemoryService, MemoryStore, MemoryType,
    ScopePaths, WriteBatch, WriteSource, now_millis, read_audit,
};
use kiana_tui::autocomplete::GetSuggestionsOptions;
use kiana_tui::theme::{THEME, ThemeColor};
use kiana_tui::{components::text_component::Text, text::strip_terminal_sequences, tui::Component};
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
        THEME.call_once(|| kiana_tui::theme::init_theme(Some("dark"), false));
        let workspace = tempfile::tempdir().unwrap();
        let project = ScopePaths::project_at(workspace.path());
        let user = ScopePaths::user_at(workspace.path().join("home"));
        let host = common::runtime_host(common::RuntimeHostOptions {
            cwd: Some(workspace.path().to_str().unwrap().into()),
            project_trusted: true,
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

    async fn assert_panel(&mut self, command: &str, expected: impl AsRef<str>) {
        assert_eq!(
            self.submit(command).await,
            rendered_panel(expected.as_ref()),
            "{command}"
        );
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

fn rendered_panel(expected: &str) -> String {
    // chat_render_text renders at 120 columns. Apply the panel's standard text
    // layout to the independently specified logical lines before comparing.
    expected
        .lines()
        .flat_map(|line| {
            let line = THEME.fg(ThemeColor::Muted, line).expect("theme");
            Text::with_padding(line, 1, 0).render(120)
        })
        .map(|line| {
            let line = strip_terminal_sequences(&line);
            line.strip_prefix(' ')
                .unwrap_or(&line)
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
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
async fn dream_command_consolidates_populated_memory_and_reports_layer_boundaries() {
    common::run_local(async {
        let mut fixture = Fixture::new(true, false, None).await;
        for id in ["alpha", "beta", "expired"] {
            seed(&fixture.project, id);
            seed(&fixture.user, id);
        }
        let device = ScopePaths::device_for(fixture.workspace.path(), "test-device").unwrap();
        seed(&device, "device-only-topic");
        let original_device = fs::read(&device.index_path).unwrap();
        let original_user = fs::read(&fixture.user.index_path).unwrap();
        let store = MemoryStore::open(fixture.project.clone(), MemoryConfig::default()).unwrap();
        let mut expired = store.read_entry("expired").unwrap();
        expired.last_verified_at_ms = Some(now_millis().saturating_sub(MEMORY_TTL_MS));
        fs::write(
            fixture.project.entry_path("expired"),
            expired.to_file_bytes(),
        )
        .unwrap();

        let before = fixture.mode.chat_render_text();
        fixture.mode.test_set_editor_text("/dream");
        fixture.mode.test_dispatch_submit("/dream");
        assert_eq!(fixture.mode.test_editor_text(), "");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !fixture
                .mode
                .chat_render_text()
                .contains("Memory consolidation")
            {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(fixture.mode.test_pending_user_input_count(), 0);
        assert_eq!(
            fixture.output_since(&before),
            rendered_panel(concat!(
                "Memory consolidation\n1 pruned · 1 merged · 0 promoted\n",
                "UserGlobal: unavailable in this session\n",
                "ProjectShared: 1 pruned · 1 merged · 0 unresolved conflicts\n",
                "DeviceLocal: local to the device · sync off\n",
                "EphemeralSession: in memory only · sync off",
            )),
        );
        let index = fs::read_to_string(&fixture.project.index_path).unwrap();
        assert!(!index.contains("expired.md"));
        assert_ne!(index.contains("alpha.md"), index.contains("beta.md"));
        assert!(fixture.project.entry_path("expired").is_file());
        assert_eq!(fs::read(&fixture.user.index_path).unwrap(), original_user);
        assert_eq!(fs::read(&device.index_path).unwrap(), original_device);
    })
    .await;
}

#[tokio::test]
async fn dream_is_discoverable_and_disabled_memory_remains_unmodified() {
    common::run_local(async {
        let mut fixture = Fixture::new(false, false, None).await;
        seed(&fixture.project, "alpha");
        seed(&fixture.project, "beta");
        let original = fs::read(&fixture.project.index_path).unwrap();
        fixture.assert_panel("/dream wrong", "Usage: /dream").await;
        fixture
            .assert_panel(
                "/dream",
                "Memory is disabled. Set memory.enabled to true in settings to use /dream.",
            )
            .await;
        assert_eq!(fs::read(&fixture.project.index_path).unwrap(), original);
        fixture.mode.init().await;
        fixture.mode.test_dispatch_submit("/help dream");
        assert!(
            fixture
                .mode
                .test_selector_render_text()
                .contains("/dream  Consolidate persistent memory")
        );
        let mut provider = fixture
            .mode
            .test_autocomplete_provider_for_editor()
            .unwrap();
        let lines = ["/dre".to_owned()];
        let suggestions = provider
            .get_suggestions(&lines, 0, 4, &GetSuggestionsOptions::default())
            .await
            .unwrap();
        let dream = suggestions
            .items
            .iter()
            .find(|item| item.value == "dream")
            .unwrap();
        let completion = provider.apply_completion(&lines, 0, 4, dream, &suggestions.prefix);
        assert_eq!(completion.lines, ["/dream "]);
    })
    .await;
}

#[tokio::test]
async fn memory_command_status_list_show_audit() {
    common::run_local(async {
        for (auto_extract, state) in [(true, "on"), (false, "off")] {
            let mut enabled = Fixture::new(true, auto_extract, None).await;
            enabled.assert_panel(
                "/memory",
                format!(
                    "Memory: enabled (autoExtract: {state})\n{WRITES}\nProject scope: {} (revision 0, 0 entries)\nUser scope: {} (not initialized)",
                    enabled.project.root.display(),
                    enabled.user.root.display(),
                )
            ).await;
        }

        let mut fixture = Fixture::new(false, false, None).await;
        seed(&fixture.project, ID);
        seed(&fixture.user, "user-rule");
        fixture.assert_panel(
            "/memory status",
            format!(
                "Memory: disabled\n{ENABLE_HINT}\n{WRITES}\nProject scope: {} (revision 1, 1 entries)\nUser scope: {} (revision 1, 1 entries)",
                fixture.project.root.display(),
                fixture.user.root.display(),
            )
        ).await;

        let project_list = format!("Project memory (revision 1):\n  {ID}  user  {ID}  (24 chars)");
        let user_list = "User memory (revision 1):\n  user-rule  user  user-rule  (24 chars)";
        assert_eq!(fixture.submit("/memory list --scope project").await, project_list);
        assert_eq!(fixture.submit("/memory list --scope user").await, user_list);
        assert_eq!(fixture.submit("/memory list").await, format!("{project_list}\n{user_list}"));

        for (command, id, path) in [
            ("/memory show deploy-rule", ID, fixture.project.entry_path(ID)),
            ("/memory show user-rule --scope user", "user-rule", fixture.user.entry_path("user-rule")),
        ] {
            fixture.assert_panel(
                command,
                format!(
                    "id: {id}\nname: {id}\ndescription: Deploy guidance\ntype: user\nrevision: 1\npath: {}\n\n---\n\n{BODY}",
                    path.display(),
                )
            ).await;
        }

        let audit = read_audit(&fixture.project.audit_path).unwrap();
        fixture.assert_panel(
            "/memory audit",
            format!(
                "Audit (project, last 1 of 1):\nts_ms={} source=tool op=add outcome=applied entry={ID} revision=1",
                audit[0].ts_ms,
            )
        ).await;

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
        fixture.assert_panel("/memory audit --scope user", expected).await;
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
        fixture.assert_panel(
            "/memory rebuild --force",
            format!(
                "Rebuilt project memory index: 1 entries, revision 2.\nBacked up previous index to {}.",
                backup.display(),
            )
        ).await;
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
        fixture.assert_panel("/memory", &status).await;
        fixture.assert_panel("/memory status", &status).await;
        fixture.assert_panel(
            "/memory list",
            format!(
                "Project memory is not initialized ({}).\nUser memory is not initialized ({}).",
                fixture.project.root.display(),
                fixture.user.root.display(),
            )
        ).await;
        assert_eq!(fixture.submit("/memory show nope").await, MISSING);
        assert_eq!(fixture.submit("/memory bogus").await, USAGE);
        fixture.assert_panel(
            "/memory audit",
            format!("Project memory is not initialized ({}).", fixture.project.root.display())
        ).await;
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
