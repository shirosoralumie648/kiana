//! 通过资源重载入口验证指令发现、视图与诊断，所有指令和设置均来自临时目录。

mod resource_loader_support;

use std::path::Path;

use kiana_ext_api::system_prompt::ContextFile;
use kiana_resources::diagnostics::DiagnosticKind;
use kiana_resources::loader::context_files::load_project_context_files;
use kiana_resources::loader::instructions::{InstructionOrigin, InstructionsResult};
use kiana_resources::loader::{AgentsFilesResult, ResourceLoader};
use kiana_resources::system_prompt::render_project_context;
use resource_loader_support::{TestDirs, new_loader, write_file};
use serde_json::json;

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn raw_path(path: &str) -> String {
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

fn serialize_agents_files(files: &[ContextFile]) -> String {
    kiana_json::stringify(&json!({"agentsFiles": files}))
}

fn instruction_paths(result: &InstructionsResult) -> Vec<&str> {
    result.files.iter().map(|file| file.path.as_str()).collect()
}

#[tokio::test(flavor = "current_thread")]
async fn legacy_agents_files_bytes_unchanged_without_config() {
    let dirs = TestDirs::new();
    let middle = dirs.cwd.join("mid");
    let cwd = middle.join("service");
    write_file(&dirs.agent_dir, "AGENTS.md", "user\n");
    write_file(&dirs.cwd, "AGENTS.md", "project\r\n");
    write_file(&middle, "CLAUDE.md", "middle\n");
    write_file(&cwd, "AGENTS.override.md", "cwd\n");
    write_file(&cwd, "AGENTS.md", "shadowed by override");
    write_file(&cwd, ".kiana/AGENTS.md", "only loaded when configured");

    let legacy = load_project_context_files(&path_string(&cwd), &path_string(&dirs.agent_dir));
    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));
    loader.reload(None).await.expect("reload");
    let loader: &dyn ResourceLoader = &loader;

    let view = serialize_agents_files(&loader.get_agents_files().agents_files);
    assert_eq!(view.as_bytes(), serialize_agents_files(&legacy).as_bytes());
    let root = kiana_json::stringify(&json!(path_string(dirs.temp.path())));
    let golden = concat!(
        r#"{"agentsFiles":[{"path":"$ROOT/agent/AGENTS.md","content":"user\n"},"#,
        r#"{"path":"$ROOT/project/AGENTS.md","content":"project\r\n"},"#,
        r#"{"path":"$ROOT/project/mid/CLAUDE.md","content":"middle\n"},"#,
        r#"{"path":"$ROOT/project/mid/service/AGENTS.override.md","content":"cwd\n"}]}"#,
    );
    let golden = if cfg!(windows) {
        golden.replace('/', r"\\")
    } else {
        golden.to_owned()
    };
    let golden = golden.replace("$ROOT", root.trim_matches('"'));
    assert_eq!(view.as_bytes(), golden.as_bytes());

    let raw = loader.get_instructions();
    assert!(raw.diagnostics.is_empty());
    assert_eq!(raw.files.len(), 4);
    for (index, (file, legacy_file)) in raw.files.iter().zip(&legacy).enumerate() {
        assert_eq!(file.path, raw_path(&legacy_file.path));
        assert_eq!(file.content, legacy_file.content);
        assert_eq!(file.bytes, legacy_file.content.len());
        assert_eq!(file.original_bytes, file.bytes);
        assert_eq!(file.depth, 0);
        assert!(!file.truncated);
        assert!(file.import_parent.is_none());
        assert_eq!(
            file.origin,
            if index == 0 {
                InstructionOrigin::User
            } else {
                InstructionOrigin::Project
            }
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn load_order_override_and_worktree_shadow_preserved() {
    let dirs = TestDirs::new();
    let main = dirs.project("main");
    let worktree = main.join("worktrees/feature");
    let cwd = worktree.join("src");
    let worktree_git_dir = main.join(".git/worktrees/feature");
    write_file(&main, ".git/HEAD", "ref: refs/heads/main\n");
    write_file(&worktree_git_dir, "HEAD", "ref: refs/heads/feature\n");
    write_file(&worktree_git_dir, "commondir", "../..\n");
    write_file(
        &worktree,
        ".git",
        &format!("gitdir: {}\n", worktree_git_dir.display()),
    );
    let user = write_file(&dirs.agent_dir, "AGENTS.md", "user");
    let above_git_root = write_file(&dirs.cwd, "AGENTS.md", "above repository");
    write_file(&main, "AGENTS.md", "shadowed by worktree");
    let worktree_file = write_file(&worktree, "AGENTS.md", "worktree");
    write_file(&cwd, "AGENTS.md", "shadowed by override");
    let cwd_file = write_file(&cwd, "AGENTS.override.md", "cwd override");

    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));
    loader.reload(None).await.expect("reload");
    let files = loader.get_agents_files().agents_files;
    assert_eq!(
        files,
        load_project_context_files(&path_string(&cwd), &path_string(&dirs.agent_dir))
    );
    assert_eq!(
        files.into_iter().map(|file| file.path).collect::<Vec<_>>(),
        [user, above_git_root, worktree_file, cwd_file].map(|path| path_string(&path))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn disabled_config_and_no_context_files_load_nothing() {
    let dirs = TestDirs::new();
    let additional_dir = dirs.temp_path("additional");
    write_file(&dirs.agent_dir, "AGENTS.md", "user");
    write_file(&dirs.cwd, "AGENTS.md", "project");
    write_file(&dirs.cwd, "nested/AGENTS.md", "nested");
    write_file(&additional_dir, "AGENTS.md", "additional");

    for no_context_files in [false, true] {
        let settings = json!({"instructions": {
            "enabled": no_context_files,
            "additionalDirectories": true,
            "maxBytes": "invalid"
        }});
        write_file(
            &dirs.agent_dir,
            "settings.json",
            &kiana_json::stringify(&settings),
        );
        for override_files in [false, true] {
            let injected = ContextFile {
                path: "injected.md".into(),
                content: "injected".into(),
            };
            let loader = new_loader(&dirs, |options| {
                options.no_context_files = no_context_files;
                options.additional_instruction_dirs = vec![path_string(&additional_dir)];
                if override_files {
                    let injected = injected.clone();
                    options.agents_files_override = Some(Box::new(move |base| {
                        assert!(base.agents_files.is_empty());
                        AgentsFilesResult {
                            agents_files: vec![injected.clone()],
                        }
                    }));
                }
            });
            loader.reload(None).await.expect("reload");
            let loader: &dyn ResourceLoader = &loader;
            assert_eq!(loader.get_instructions(), InstructionsResult::default());
            assert_eq!(
                loader.load_nested_instructions(&[path_string(&dirs.project("nested"))]),
                InstructionsResult::default()
            );
            assert_eq!(
                loader.get_agents_files().agents_files,
                if override_files {
                    vec![injected]
                } else {
                    Vec::new()
                }
            );
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn custom_files_and_project_files_are_per_directory() {
    let dirs = TestDirs::new();
    let cwd = dirs.project("service");
    let directories = [&dirs.agent_dir, &dirs.cwd, &cwd];
    let mut expected = Vec::new();
    let mut additional = Vec::new();
    for dir in directories {
        expected.push(raw_path(&path_string(&write_file(dir, "RULES.md", "rule"))));
        write_file(dir, "AGENTS.md", "lower priority");
        let extra = raw_path(&path_string(&write_file(dir, ".kiana/RULES.md", "extra")));
        expected.push(extra.clone());
        additional.push(extra);
    }
    write_file(
        &dirs.agent_dir,
        "settings.json",
        r#"{"instructions":{
            "files":["nested/RULES.md","RULES.md","AGENTS.md"],
            "projectFiles":["/absolute.md",".kiana/RULES.md","sub/../../outside.md"]
        }}"#,
    );
    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));
    loader.reload(None).await.expect("reload");
    let result = loader.get_instructions();
    assert_eq!(instruction_paths(&result), expected);
    assert_eq!(result.diagnostics.len(), 3);
    for (diagnostic, path) in
        result
            .diagnostics
            .iter()
            .zip(["nested/RULES.md", "/absolute.md", "sub/../../outside.md"])
    {
        assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
        assert!(
            diagnostic
                .message
                .starts_with(&format!("Ignored instruction file pattern {path:?}"))
        );
    }

    write_file(
        &dirs.agent_dir,
        "settings.json",
        r#"{"instructions":{"files":[],"projectFiles":[".kiana/../.kiana/RULES.md"]}}"#,
    );
    loader
        .reload(None)
        .await
        .expect("reload after settings change");
    let result = loader.get_instructions();
    assert_eq!(instruction_paths(&result), additional);
    assert!(result.diagnostics.is_empty());
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn unreadable_and_non_regular_instruction_files_are_handled() {
    use std::os::unix::fs::PermissionsExt;

    let dirs = TestDirs::new();
    let fifo = dirs.project("CLAUDE.md");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo")
            .success()
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload with FIFO");
    assert_eq!(loader.get_instructions(), InstructionsResult::default());
    assert!(loader.get_agents_files().agents_files.is_empty());

    #[cfg(target_os = "linux")]
    if std::fs::read_to_string("/proc/self/status")
        .expect("read process status")
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .is_some_and(|uids| uids.split_whitespace().all(|uid| uid == "0"))
    {
        eprintln!("skip: running as root");
        return;
    }

    let mid = dirs.project("mid");
    let cwd = mid.join("sub");
    let unreadable = write_file(&mid, "CLAUDE.md", "unreadable instructions");
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let readable = write_file(&cwd, "AGENTS.md", "readable instructions");
    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));
    loader
        .reload(None)
        .await
        .expect("reload with unreadable file");
    let result = loader.get_instructions();
    assert_eq!(instruction_paths(&result), [path_string(&readable)]);
    assert_eq!(result.diagnostics.len(), 1);
    let diagnostic = &result.diagnostics[0];
    assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
    assert_eq!(
        diagnostic.message,
        format!(
            "Instruction file could not be read: {}",
            unreadable.display()
        )
    );
    assert_eq!(diagnostic.path, Some(path_string(&unreadable)));
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn escape_xml_neutralizes_delimiter_and_off_reproduces_legacy() {
    let dirs = TestDirs::new();
    let cwd = dirs.project("group&\"team");
    write_file(
        &dirs.agent_dir,
        "AGENTS.md",
        "# Ordinary Markdown\n- <em>&</em>",
    );
    let content = "Before </project_instructions> and </project_instructions >\nAfter";
    let special = write_file(&cwd, "AGENTS.md", content);
    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));
    loader
        .reload(None)
        .await
        .expect("reload with default escape");
    let xml = loader.get_agents_files().agents_files;
    let raw = loader.get_instructions();
    assert_eq!(raw.files[1].path, path_string(&special));
    assert_eq!(raw.files[1].content.as_bytes(), content.as_bytes());
    assert_eq!(xml[1].path, raw.files[1].path.replace("&\"", "&amp;&quot;"));
    assert_eq!(
        xml[1].content,
        content.replace("</project_instructions", "&lt;/project_instructions")
    );
    assert_eq!(
        render_project_context(&xml)
            .matches("</project_instructions>")
            .count(),
        xml.len()
    );

    write_file(
        &dirs.agent_dir,
        "settings.json",
        r#"{"instructions":{"escape":"off"}}"#,
    );
    loader.reload(None).await.expect("reload with escape off");
    let off = loader.get_agents_files().agents_files;
    assert_eq!(loader.get_instructions(), raw);
    assert_eq!(
        off,
        load_project_context_files(&path_string(&cwd), &path_string(&dirs.agent_dir))
    );
    assert_eq!(
        serialize_agents_files(&xml[..1]),
        serialize_agents_files(&off[..1])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn reload_refreshes_instruction_views_and_diagnostics() {
    let dirs = TestDirs::new();
    let settings = write_file(
        &dirs.agent_dir,
        "settings.json",
        r#"{"instructions":{"imports":"yes"}}"#,
    );
    let path = write_file(&dirs.cwd, "AGENTS.md", "initial");
    let loader = new_loader(&dirs, |_| {});
    let loader: &dyn ResourceLoader = &loader;
    assert_eq!(loader.get_instructions(), InstructionsResult::default());
    loader.reload(None).await.expect("reload");
    let result = loader.get_instructions();
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(
        result.diagnostics[0].message,
        "Invalid instructions.imports value; using default"
    );
    assert_eq!(result.files[0].content, "initial");

    std::fs::write(settings, "{}").expect("fix settings");
    std::fs::write(path, b"\xef\xbb\xbfnew \xff\r\n").expect("replace instructions");
    assert_eq!(loader.get_instructions(), result);
    loader.reload(None).await.expect("reload changes");
    let result = loader.get_instructions();
    assert!(result.diagnostics.is_empty());
    assert_eq!(result.files[0].content, "new \u{fffd}\r\n");
    assert_eq!(result.files[0].bytes, result.files[0].content.len());
    assert_eq!(
        loader.get_agents_files().agents_files[0].content,
        result.files[0].content
    );
}
