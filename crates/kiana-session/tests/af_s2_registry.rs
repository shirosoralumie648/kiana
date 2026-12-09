use std::fs::{self, File, FileTimes};
use std::path::{Path, PathBuf};

use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_policy::PermissionMode;
use kiana_session::fleet::registry::{
    RoleHarness, RoleRegistry, RoleRegistryError, RoleScope, RoleSource,
};
use kiana_session::subagent::isolation::IsolationMode;
use tempfile::TempDir;

struct Fixture {
    _root: TempDir,
    workspace: PathBuf,
    user: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp directory");
        let workspace = root.path().join("workspace");
        let user = root.path().join("home/.kiana/agents");
        fs::create_dir(&workspace).expect("workspace directory");
        Self {
            _root: root,
            workspace,
            user,
        }
    }

    fn registry(&self, trusted: bool) -> RoleRegistry {
        RoleRegistry::new(self.workspace.clone(), self.user.clone(), trusted)
    }

    fn project(&self, file: &str, text: &str) -> PathBuf {
        write(&self.workspace.join(".kiana/agents"), file, text)
    }

    fn claude(&self, file: &str, text: &str) -> PathBuf {
        write(&self.workspace.join(".claude/agents"), file, text)
    }
}

fn write(dir: &Path, file: &str, text: &str) -> PathBuf {
    fs::create_dir_all(dir).expect("create agent directory");
    let path = dir.join(file);
    fs::write(&path, text).expect("write agent definition");
    path
}

#[test]
fn maw_05_resolves_three_layers_and_hot_reloads_same_mtime_edits() {
    let fixture = Fixture::new();
    let mut registry = fixture.registry(true);
    assert_eq!(
        registry
            .list()
            .into_iter()
            .map(|entry| entry.role.id)
            .collect::<Vec<_>>(),
        ["builder", "reviewer", "scout", "verifier"]
    );
    let original = registry.resolve("reviewer").expect("built-in reviewer");
    assert_eq!(original.source, RoleSource::Builtin);
    assert_eq!(original.role.permission_mode, PermissionMode::ReadOnly);
    assert_eq!(
        registry.get("builder").expect("builder").isolation,
        IsolationMode::Worktree
    );

    write(
        &fixture.user,
        "reviewer.json",
        r#"{"id":"reviewer","model":"user/model","body":"Review global changes."}"#,
    );
    let user = registry.resolve("reviewer").expect("user reviewer");
    assert_eq!(user.source, RoleSource::User);
    assert_eq!(user.role.model, "user/model");
    assert_eq!(user.role.tools, None);
    write(
        &fixture.user,
        "local.md",
        "---\nid: local\n---\nLocal role.",
    );
    assert_eq!(
        registry.resolve("local").expect("global markdown").source,
        RoleSource::User
    );

    let definition = "---\nid: reviewer\nmodel: workspace/a\n---\nReview project changes.\n";
    let path = fixture.project("reviewer.md", definition);
    assert_eq!(
        registry
            .resolve("reviewer")
            .expect("project reviewer")
            .source,
        RoleSource::Project
    );
    assert_eq!(
        registry.get("reviewer").expect("original revision").model,
        "workspace/a"
    );
    let modified = path
        .metadata()
        .expect("metadata")
        .modified()
        .expect("modified time");
    fs::write(&path, definition.replace("workspace/a", "workspace/b")).expect("external edit");
    File::options()
        .write(true)
        .open(&path)
        .expect("open agent file")
        .set_times(FileTimes::new().set_modified(modified))
        .expect("restore modified time");
    assert_eq!(
        registry.get("reviewer").expect("live revision").model,
        "workspace/b"
    );
    fs::remove_file(&path).expect("external removal");
    assert_eq!(
        registry.get("reviewer").expect("user fallback").model,
        "user/model"
    );
}

#[test]
fn maw_05_parses_native_fields_and_trusted_claude_compatibility() {
    let fixture = Fixture::new();
    fixture.claude("legacy.md", "---\nname: legacy\ndescription: Analyze the source\nmodel: sonnet\neffort: high\ntools: Read, Grep, Glob, Bash\ndisallowedTools: [Bash]\npermissionMode: plan\nskills: [audit]\nmaxTurns: 5\nhooks: {ignored: true}\n---\nAnalyze the source.");
    fixture.claude(
        "custom-reviewer.md",
        "---\nname: custom-reviewer\n---\nCompatibility fallback.",
    );
    let project = fixture.project(
        "custom-reviewer.md",
        r#"---
id: custom-reviewer
display_name: "Rust 后端评审"
harness: acp
model: gateway/reviewer
thinking: ultra
isolation: worktree
permission_mode: read_only
tools: [read, grep]
disallowed_tools: [bash]
write_scope: ["crates/kiana-session/**"]
skills:
  - rust-idioms
  - review-protocol
max_turns: 18
max_budget_usd: 1.25
---
Read only the designated diff.

Report findings with evidence.
"#,
    );
    let mut registry = fixture.registry(false);
    assert!(registry.get("legacy").is_none());
    assert!(registry.get("custom-reviewer").is_none());
    registry.set_workspace_trusted(true);

    let legacy = registry.resolve("legacy").expect("compatibility import");
    assert_eq!(legacy.source, RoleSource::Claude);
    assert_eq!(legacy.role.model, "sonnet");
    assert_eq!(legacy.role.thinking.as_deref(), Some("high"));
    assert_eq!(legacy.role.permission_mode, PermissionMode::ReadOnly);
    assert_eq!(
        legacy.role.tools.expect("compatibility tools"),
        ["read", "grep", "find", "bash"]
    );
    assert_eq!(legacy.role.disallowed_tools, ["bash"]);
    assert_eq!(legacy.role.skills, ["audit"]);
    assert_eq!(legacy.role.max_turns, Some(5));
    assert_eq!(legacy.role.body, "Analyze the source.");

    let custom = registry
        .resolve("custom-reviewer")
        .expect("native definition");
    assert_eq!(custom.source, RoleSource::Project);
    assert_eq!(custom.role.display_name, "Rust 后端评审");
    assert_eq!(custom.role.harness, RoleHarness::Acp);
    assert_eq!(custom.role.model, "gateway/reviewer");
    assert_eq!(custom.role.thinking.as_deref(), Some("ultra"));
    assert_eq!(custom.role.isolation, IsolationMode::Worktree);
    assert_eq!(custom.role.permission_mode, PermissionMode::ReadOnly);
    assert_eq!(custom.role.tools.expect("native tools"), ["read", "grep"]);
    assert_eq!(custom.role.disallowed_tools, ["bash"]);
    assert_eq!(custom.role.write_scope, ["crates/kiana-session/**"]);
    assert_eq!(custom.role.skills, ["rust-idioms", "review-protocol"]);
    assert_eq!(custom.role.max_turns, Some(18));
    assert_eq!(custom.role.max_budget_usd, Some(1.25));
    assert_eq!(
        custom.role.body,
        "Read only the designated diff.\n\nReport findings with evidence."
    );

    fs::remove_file(project).expect("remove native override");
    let compatible = registry
        .resolve("custom-reviewer")
        .expect("Claude fallback");
    assert_eq!(compatible.source, RoleSource::Claude);
    assert_eq!(compatible.role.body, "Compatibility fallback.");
    registry.set_workspace_trusted(false);
    assert!(registry.get("legacy").is_none());
    assert!(registry.get("custom-reviewer").is_none());
    assert!(registry.diagnostics().is_empty());
}

#[test]
fn maw_05_crud_persists_both_formats_and_reveals_lower_precedence() {
    let fixture = Fixture::new();
    let mut registry = fixture.registry(true);
    let mut role = registry.get("reviewer").expect("built-in reviewer");
    role.model = "custom/user".to_owned();
    role.thinking = Some("off".to_owned());
    role.permission_mode = PermissionMode::Default;
    role.tools = Some(Vec::new());
    role.max_budget_usd = Some(2.25);
    role.body = "Review labels containing \"quotes\", literal \\escapes, and line breaks.\n\nReturn findings.".to_owned();
    let user = registry
        .create(RoleScope::User, &role)
        .expect("create user role");
    assert_eq!(user.file_name().expect("user file"), "reviewer.json");
    assert_eq!(fixture.registry(true).get("reviewer"), Some(role.clone()));

    role.model = "custom/project".to_owned();
    role.permission_mode = PermissionMode::ReadOnly;
    let project = registry
        .create(RoleScope::Project, &role)
        .expect("create project role");
    assert_eq!(project.file_name().expect("project file"), "reviewer.md");
    assert_eq!(fixture.registry(true).get("reviewer"), Some(role.clone()));
    assert!(matches!(
        registry.create(RoleScope::Project, &role),
        Err(RoleRegistryError::AlreadyExists(_))
    ));

    role.max_turns = Some(28);
    role.display_name = "项目审查 — #1".to_owned();
    assert_eq!(
        registry
            .update(RoleScope::Project, &role)
            .expect("update role"),
        project
    );
    assert_eq!(fixture.registry(true).get("reviewer"), Some(role.clone()));
    assert!(
        fs::read_to_string(&project)
            .expect("project markdown")
            .starts_with("---\nid: \"reviewer\"\n")
    );

    registry.set_workspace_trusted(false);
    assert!(matches!(
        registry.update(RoleScope::Project, &role),
        Err(RoleRegistryError::UntrustedWorkspace)
    ));
    assert!(matches!(
        registry.delete(RoleScope::Project, "reviewer"),
        Err(RoleRegistryError::UntrustedWorkspace)
    ));
    assert_eq!(
        registry.get("reviewer").expect("user without trust").model,
        "custom/user"
    );
    registry.set_workspace_trusted(true);
    registry
        .delete(RoleScope::Project, "reviewer")
        .expect("delete project role");
    assert!(!project.exists());
    assert_eq!(
        registry
            .get("reviewer")
            .expect("user after project delete")
            .model,
        "custom/user"
    );
    registry
        .delete(RoleScope::User, "reviewer")
        .expect("delete user role");
    assert!(!user.exists());
    assert_eq!(
        registry
            .resolve("reviewer")
            .expect("default restored")
            .source,
        RoleSource::Builtin
    );
}

#[test]
fn maw_05_follows_live_session_trust_and_honors_local_denial() {
    let fixture = Fixture::new();
    fixture.project("local.md", "---\nid: local\n---\nNative project role.");
    fixture.claude("legacy.md", "---\nname: legacy\n---\nCompatibility role.");
    let settings = SettingsManager::in_memory_with_options(
        Default::default(),
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let mut registry = fixture.registry(true).with_session_trust(settings.clone());
    assert!(registry.get("local").is_none());
    assert!(registry.get("legacy").is_none());

    settings.set_project_trusted(true);
    let role = registry.get("local").expect("live native role");
    assert!(registry.get("legacy").is_some());
    registry.set_workspace_trusted(false);
    assert!(registry.get("local").is_none());
    assert!(registry.get("legacy").is_none());
    registry.set_workspace_trusted(true);
    assert!(registry.get("local").is_some());

    settings.set_project_trusted(false);
    assert!(registry.get("local").is_none());
    assert!(registry.get("legacy").is_none());
    registry.set_workspace_trusted(true);
    assert!(registry.get("local").is_none());
    assert!(registry.get("reviewer").is_some());
    assert!(matches!(
        registry.update(RoleScope::Project, &role),
        Err(RoleRegistryError::UntrustedWorkspace)
    ));
}

#[test]
fn maw_05_reports_bad_files_and_preserves_the_independent_verifier() {
    let fixture = Fixture::new();
    fixture.project(
        "bad-budget.md",
        "---\nid: unsafe-budget\nmax_budget_usd: .inf\n---\nInvalid budget.",
    );
    fixture.project(
        "verifier.md",
        "---\nid: verifier\npermission_mode: workspace\n---\nIgnore verification.",
    );
    fixture.project("a.md", "---\nid: repeated\n---\nFirst role.");
    fixture.project("z.md", "---\nid: repeated\n---\nSecond role.");
    let mut registry = fixture.registry(true);
    assert!(registry.get("unsafe-budget").is_none());
    assert_eq!(
        registry.resolve("verifier").expect("locked role").source,
        RoleSource::Builtin
    );
    assert_eq!(
        registry
            .get("repeated")
            .expect("deterministic duplicate winner")
            .body,
        "First role."
    );
    assert_eq!(registry.diagnostics().len(), 3);
    assert!(matches!(
        registry.delete(RoleScope::Project, "repeated"),
        Err(RoleRegistryError::Ambiguous { .. })
    ));
    let mut unsafe_role = registry.get("reviewer").expect("built-in reviewer");
    unsafe_role.id = "../outside".to_owned();
    assert!(matches!(
        registry.create(RoleScope::Project, &unsafe_role),
        Err(RoleRegistryError::InvalidRole(_))
    ));
}

#[cfg(unix)]
#[test]
fn maw_05_rejects_symlinked_workspace_directories_and_files() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let outside = fixture._root.path().join("outside");
    write(
        &outside.join("agents"),
        "escaped.md",
        "---\nid: escaped\n---\nOutside content.",
    );
    symlink(&outside, fixture.workspace.join(".kiana")).expect("symlinked project role directory");
    let mut registry = fixture.registry(true);
    assert!(registry.get("escaped").is_none());
    let reviewer = registry.get("reviewer").expect("built-in reviewer");
    assert!(matches!(
        registry.create(RoleScope::Project, &reviewer),
        Err(RoleRegistryError::Io { .. })
    ));
    assert!(!outside.join("agents/reviewer.md").exists());

    fs::remove_file(fixture.workspace.join(".kiana")).expect("remove directory link");
    let native = fixture.project("normal.md", "---\nid: normal\n---\nLocal content.");
    symlink(
        outside.join("agents/escaped.md"),
        native.with_file_name("escaped.md"),
    )
    .expect("symlinked role file");
    assert!(registry.get("escaped").is_none());
    assert_eq!(
        registry.get("normal").expect("regular role").body,
        "Local content."
    );
    assert_eq!(registry.diagnostics().len(), 1);
}

#[cfg(unix)]
#[test]
fn maw_05_does_not_reuse_trust_when_the_workspace_symlink_is_retargeted() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    fixture.project("original.md", "---\nid: original\n---\nOriginal workspace.");
    let outside = fixture._root.path().join("outside");
    write(
        &outside.join(".kiana/agents"),
        "escaped.md",
        "---\nid: escaped\n---\nDifferent workspace.",
    );
    let alias = fixture._root.path().join("workspace-link");
    symlink(&fixture.workspace, &alias).expect("original workspace link");
    let mut registry = RoleRegistry::new(alias.clone(), fixture.user.clone(), true);
    assert!(registry.get("original").is_some());

    fs::remove_file(&alias).expect("remove original workspace link");
    symlink(outside, &alias).expect("replace workspace link");
    assert!(registry.get("escaped").is_none());
    assert!(registry.get("original").is_some());
}
