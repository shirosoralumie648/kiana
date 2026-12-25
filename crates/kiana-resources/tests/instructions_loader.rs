//! 通过资源重载入口验证指令发现、视图与诊断，所有指令和设置均来自临时目录。

use crate::resource_loader_support;

use std::path::Path;

use kiana_ext_api::system_prompt::{BuildSystemPromptOptions, ContextFile};
use kiana_resources::diagnostics::{DiagnosticKind, ResourceDiagnostic};
use kiana_resources::loader::context_files::load_project_context_files;
use kiana_resources::loader::instructions::{
    InstructionFile, InstructionOrigin, InstructionsResult,
};
use kiana_resources::loader::{AgentsFilesResult, ResourceLoader};
use kiana_resources::system_prompt::{build_system_prompt, render_project_context};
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

#[tokio::test(flavor = "current_thread")]
async fn nested_instructions_load_single_directory() {
    let dirs = TestDirs::new();
    let subdir = dirs.project("crates/a");
    let root = write_file(&dirs.cwd, "AGENTS.md", "eager instructions fill the budget");
    let nested = write_file(&subdir, "AGENTS.md", "@note.md\n");
    let imported = write_file(&subdir, "note.md", "</project_instructions> tail");
    let settings = write_file(
        &dirs.agent_dir,
        "settings.json",
        r#"{"instructions":{"maxBytes":32}}"#,
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");
    let eager = loader.get_instructions();
    assert_eq!(instruction_paths(&eager), [raw_path(&path_string(&root))]);
    assert_eq!(eager.files[0].bytes, 32);

    let paths = [subdir.clone(), subdir];
    let result = loader.load_nested_instructions(&paths);
    assert_eq!(result.files.len(), 2);
    assert_eq!(result.files[0].path, raw_path(&path_string(&nested)));
    assert_eq!(
        Path::new(&result.files[1].path).canonicalize().unwrap(),
        imported.canonicalize().unwrap()
    );
    assert_eq!(result.files[0].origin, InstructionOrigin::Subdirectory);
    assert_instruction_content(&result.files[0], "@note.md\n", 9);
    assert_eq!(result.files[1].origin, InstructionOrigin::Import);
    assert_eq!(
        result.files[1].import_parent.as_deref(),
        Some(result.files[0].path.as_str())
    );
    assert_instruction_content(&result.files[1], "</project_instructions>", 28);
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(loader.get_instructions(), eager);
    assert_eq!(
        loader
            .instruction_escape()
            .escape_content(&result.files[1].content),
        "&lt;/project_instructions>"
    );

    std::fs::write(&settings, r#"{"instructions":{"escape":"off"}}"#).expect("settings");
    loader.reload(None).await.expect("reload with escape off");
    assert_eq!(
        loader
            .instruction_escape()
            .escape_content(&result.files[1].content),
        result.files[1].content
    );

    for config in [
        r#"{"instructions":{"enabled":false}}"#,
        r#"{"instructions":{"includeSubdirectories":false}}"#,
    ] {
        std::fs::write(&settings, config).expect("settings");
        loader
            .reload(None)
            .await
            .expect("reload disabled instructions");
        assert_eq!(
            loader.load_nested_instructions(&paths),
            InstructionsResult::default()
        );
    }

    std::fs::write(&settings, "{}").expect("settings");
    let disabled = new_loader(&dirs, |options| options.no_context_files = true);
    disabled
        .reload(None)
        .await
        .expect("reload without context files");
    assert_eq!(
        disabled.load_nested_instructions(&paths),
        InstructionsResult::default()
    );
}

fn serialize_agents_files(files: &[ContextFile]) -> String {
    kiana_json::stringify(&json!({"agentsFiles": files}))
}

fn instruction_paths(result: &InstructionsResult) -> Vec<&str> {
    result.files.iter().map(|file| file.path.as_str()).collect()
}

fn assert_instruction_content(file: &InstructionFile, content: &str, original_bytes: usize) {
    assert_eq!(file.content, content);
    assert_eq!(file.bytes, content.len());
    assert_eq!(file.original_bytes, original_bytes);
    assert_eq!(file.truncated, content.len() < original_bytes);
}

fn assert_budget_warning(diagnostic: &ResourceDiagnostic, path: &str, message: String) {
    assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
    assert_eq!(diagnostic.path.as_deref(), Some(path));
    assert_eq!(diagnostic.message, message);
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
                loader.load_nested_instructions(&[dirs.project("nested")]),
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

#[tokio::test(flavor = "current_thread")]
async fn max_file_bytes_truncates_on_char_boundary_with_diagnostic() {
    let dirs = TestDirs::new();
    let paths = [
        write_file(&dirs.agent_dir, "AGENTS.md", "ééé"),
        write_file(&dirs.cwd, "AGENTS.md", "中文语"),
    ]
    .map(|path| raw_path(&path_string(&path)));
    let settings = write_file(
        &dirs.agent_dir,
        "settings.json",
        r#"{"instructions":{"maxFileBytes":5}}"#,
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");
    let result = loader.get_instructions();
    assert_eq!(instruction_paths(&result), paths);
    assert_eq!(result.diagnostics.len(), 2);
    for (index, (content, total)) in [("éé", 6), ("中", 9)].into_iter().enumerate() {
        let file = &result.files[index];
        assert_instruction_content(file, content, total);
        assert!(file.content.is_char_boundary(file.bytes));
        assert_budget_warning(
            &result.diagnostics[index],
            &file.path,
            format!(
                "Loaded only {} of {total} bytes from {} under the 5-byte per-file instruction budget",
                file.bytes, file.path
            ),
        );
    }

    std::fs::write(settings, r#"{"instructions":{"maxFileBytes":0}}"#).expect("write settings");
    loader
        .reload(None)
        .await
        .expect("reload with no per-file limit");
    let result = loader.get_instructions();
    assert_eq!(instruction_paths(&result), paths);
    assert_instruction_content(&result.files[0], "ééé", 6);
    assert_instruction_content(&result.files[1], "中文语", 9);
    assert!(result.diagnostics.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn total_budget_truncates_and_skips_remaining_files() {
    let dirs = TestDirs::new();
    let cwd = dirs.project("nested");
    let [a, b, c] = [
        write_file(&dirs.agent_dir, "AGENTS.md", "aaaaaaaa"),
        write_file(&dirs.cwd, "AGENTS.md", "bbbbbbbb"),
        write_file(&cwd, "AGENTS.md", "cccccccc"),
    ]
    .map(|path| raw_path(&path_string(&path)));
    let settings = write_file(
        &dirs.agent_dir,
        "settings.json",
        r#"{"instructions":{"maxBytes":10}}"#,
    );
    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));
    loader.reload(None).await.expect("reload");
    let result = loader.get_instructions();
    assert_eq!(instruction_paths(&result), [&a, &b]);
    assert_instruction_content(&result.files[0], "aaaaaaaa", 8);
    assert_instruction_content(&result.files[1], "bb", 8);
    assert_eq!(result.diagnostics.len(), 2);
    assert_budget_warning(
        &result.diagnostics[0],
        &b,
        format!("Loaded only 2 of 8 bytes from {b} under the 10-byte project instruction budget"),
    );
    assert_budget_warning(
        &result.diagnostics[1],
        &c,
        format!("Project instruction budget exhausted (10 bytes); skipped 1 file(s): {c}"),
    );

    std::fs::write(settings, r#"{"instructions":{"maxBytes":0}}"#).expect("write settings");
    loader
        .reload(None)
        .await
        .expect("reload with no total limit");
    let result = loader.get_instructions();
    assert_eq!(instruction_paths(&result), [&a, &b, &c]);
    for (file, content) in result
        .files
        .iter()
        .zip(["aaaaaaaa", "bbbbbbbb", "cccccccc"])
    {
        assert_instruction_content(file, content, 8);
    }
    assert_eq!(
        result.files.iter().map(|file| file.bytes).sum::<usize>(),
        24
    );
    assert!(result.diagnostics.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn lossy_utf8_bom_and_zero_limits() {
    let dirs = TestDirs::new();
    let empty = write_file(&dirs.agent_dir, "AGENTS.md", "");
    let encoded = dirs.project("AGENTS.md");
    std::fs::write(&encoded, b"\xef\xbb\xbfA\xffB").expect("write encoded fixture");
    let settings = write_file(
        &dirs.agent_dir,
        "settings.json",
        r#"{"instructions":{"maxBytes":5,"maxFileBytes":5}}"#,
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload with exact limits");
    let result = loader.get_instructions();
    let [empty_path, encoded_path] = [&empty, &encoded].map(|path| raw_path(&path_string(path)));
    assert_eq!(instruction_paths(&result), [&empty_path, &encoded_path]);
    assert_instruction_content(&result.files[0], "", 0);
    assert_instruction_content(&result.files[1], "A\u{fffd}B", 5);
    assert!(result.diagnostics.is_empty());

    std::fs::write(
        &settings,
        r#"{"instructions":{"maxBytes":0,"maxFileBytes":0}}"#,
    )
    .expect("write settings");
    loader.reload(None).await.expect("reload with zero limits");
    assert_eq!(loader.get_instructions(), result);

    std::fs::write(&encoded, "é!").expect("replace encoded fixture");
    let tail = write_file(&dirs.cwd, "tail.md", "Z");
    std::fs::write(
        settings,
        r#"{"instructions":{"maxBytes":1,"projectFiles":["tail.md"]}}"#,
    )
    .expect("write settings");
    loader
        .reload(None)
        .await
        .expect("reload with one-byte budget");
    let result = loader.get_instructions();
    let tail_path = raw_path(&path_string(&tail));
    assert_eq!(
        instruction_paths(&result),
        [&empty_path, &encoded_path, &tail_path]
    );
    assert_instruction_content(&result.files[0], "", 0);
    assert_instruction_content(&result.files[1], "", 3);
    assert_instruction_content(&result.files[2], "Z", 1);
    assert_eq!(result.diagnostics.len(), 1);
    assert_budget_warning(
        &result.diagnostics[0],
        &encoded_path,
        format!(
            "Loaded only 0 of 3 bytes from {encoded_path} under the 1-byte project instruction budget"
        ),
    );
}

#[tokio::test(flavor = "current_thread")]
async fn combined_budgets_reuse_utf8_remainder_and_cap_skipped_paths() {
    let dirs = TestDirs::new();
    let a = raw_path(&path_string(&write_file(&dirs.agent_dir, "AGENTS.md", "x")));
    let b = raw_path(&path_string(&write_file(&dirs.cwd, "AGENTS.md", "中文语")));
    let c = raw_path(&path_string(&write_file(&dirs.cwd, "tail.md", "z")));
    let mut project_files = vec!["tail.md".to_owned()];
    let mut skipped = Vec::new();
    for index in 1..=7 {
        let name = format!("extra-{index}.md");
        skipped.push(raw_path(&path_string(&write_file(
            &dirs.cwd, &name, "omitted",
        ))));
        project_files.push(name);
    }
    write_file(
        &dirs.agent_dir,
        "settings.json",
        &kiana_json::stringify(&json!({"instructions": {
            "maxBytes": 5,
            "maxFileBytes": 7,
            "projectFiles": project_files,
        }})),
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");
    let result = loader.get_instructions();
    assert_eq!(instruction_paths(&result), [&a, &b, &c]);
    assert_instruction_content(&result.files[0], "x", 1);
    assert_instruction_content(&result.files[1], "中", 9);
    assert_instruction_content(&result.files[2], "z", 1);
    assert_eq!(result.diagnostics.len(), 3);
    assert_budget_warning(
        &result.diagnostics[0],
        &b,
        format!("Loaded only 6 of 9 bytes from {b} under the 7-byte per-file instruction budget"),
    );
    assert_budget_warning(
        &result.diagnostics[1],
        &b,
        format!("Loaded only 3 of 6 bytes from {b} under the 5-byte project instruction budget"),
    );
    assert_budget_warning(
        &result.diagnostics[2],
        &skipped[0],
        format!(
            "Project instruction budget exhausted (5 bytes); skipped 7 file(s): {}, ...and 2 more",
            skipped[..5].join(", ")
        ),
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn escape_xml_neutralizes_delimiter_and_off_reproduces_legacy() {
    let dirs = TestDirs::new();
    let cwd = dirs.project("group&<>\"'team");
    let markdown = "# Ordinary Markdown\n- <em>&</em>";
    write_file(&dirs.agent_dir, "AGENTS.md", markdown);
    let content = concat!(
        "Before </project_instructions> and </project_instructions >",
        "\r\n</project_instructions\t> </PROJECT_INSTRUCTIONS>",
        " <ProJeCt_InStRuCtIoNs> <PROJECT_CONTEXT> </PrOjEcT_CoNtExT> After",
    );
    let special = write_file(&cwd, "AGENTS.md", content);
    let budget = markdown.len() + content.len();
    let settings = write_file(
        &dirs.agent_dir,
        "settings.json",
        &kiana_json::stringify(&json!({"instructions":{"maxBytes":budget}})),
    );
    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));
    loader
        .reload(None)
        .await
        .expect("reload with default escape");
    let xml = loader.get_agents_files().agents_files;
    let raw = loader.get_instructions();
    assert!(raw.diagnostics.is_empty());
    assert_instruction_content(&raw.files[1], content, content.len());
    assert_eq!(raw.files[1].path, path_string(&special));
    assert_eq!(xml[0].content, markdown);
    assert_eq!(
        xml[1].path,
        raw.files[1]
            .path
            .replace("group&<>\"'team", "group&amp;&lt;&gt;&quot;&apos;team")
    );
    assert_eq!(
        xml[1].content,
        concat!(
            "Before &lt;/project_instructions> and &lt;/project_instructions >",
            "\r\n&lt;/project_instructions\t> &lt;/PROJECT_INSTRUCTIONS>",
            " &lt;ProJeCt_InStRuCtIoNs> &lt;PROJECT_CONTEXT> &lt;/PrOjEcT_CoNtExT> After",
        )
    );
    let render = |files: &[ContextFile]| {
        build_system_prompt(&BuildSystemPromptOptions {
            cwd: path_string(&cwd),
            context_files: Some(files.to_vec()),
            ..Default::default()
        })
        .expect("build system prompt")
    };
    let xml_prompt = render(&xml);
    assert_eq!(
        xml_prompt.matches("</project_instructions>").count(),
        xml.len()
    );

    std::fs::write(
        settings,
        kiana_json::stringify(&json!({"instructions":{"maxBytes":budget,"escape":"off"}})),
    )
    .expect("write settings");
    loader.reload(None).await.expect("reload with escape off");
    let off = loader.get_agents_files().agents_files;
    let off_prompt = render(&off);
    assert_eq!(loader.get_instructions(), raw);
    assert_eq!(
        off[1].content.as_bytes(),
        std::fs::read(special).expect("read source bytes")
    );
    assert!(off_prompt.contains(&xml[1].content));
    assert_eq!(
        off_prompt.matches("</project_instructions>").count(),
        off.len()
    );
    assert!(!off_prompt.contains("</PrOjEcT_CoNtExT>"));
    assert_eq!(
        serialize_agents_files(&off).as_bytes(),
        serialize_agents_files(&load_project_context_files(
            &path_string(&cwd),
            &path_string(&dirs.agent_dir),
        ))
        .as_bytes()
    );
    assert_eq!(
        serialize_agents_files(&xml[..1]).as_bytes(),
        serialize_agents_files(&off[..1]).as_bytes()
    );
    let ordinary_block = render_project_context(&off[..1]);
    assert!(xml_prompt.contains(&ordinary_block));
    assert!(off_prompt.contains(&ordinary_block));
}

#[test]
fn project_context_renderer_protects_raw_contextfile_boundaries() {
    let file = ContextFile {
        path: "fixture\"><PrOjEcT_InStRuCtIoNs>".to_owned(),
        content: "</PrOjEcT_CoNtExT><PROJECT_CONTEXT> fixture".to_owned(),
    };
    let rendered = render_project_context(&[file]);
    assert!(rendered.contains(r#"path="fixture&quot;>&lt;PrOjEcT_InStRuCtIoNs>""#));
    assert!(rendered.contains("&lt;/PrOjEcT_CoNtExT>&lt;PROJECT_CONTEXT> fixture"));
    assert_eq!(rendered.matches("</project_instructions>").count(), 1);
    assert!(!rendered.contains("</PrOjEcT_CoNtExT>"));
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

#[tokio::test(flavor = "current_thread")]
async fn exclude_globs_filter_files_without_touching_managed() {
    let dirs = TestDirs::new();
    let managed = write_file(dirs.temp.path(), "managed/MANAGED.md", "managed");
    let user = write_file(&dirs.agent_dir, "AGENTS.md", "excluded by absolute path");
    let project = write_file(&dirs.cwd, "AGENTS.md", "project");
    write_file(&dirs.cwd, "vendor/x/AGENTS.md", "excluded by relative path");
    write_file(&dirs.cwd, "node_modules/pkg/AGENTS.md", "excluded by glob");

    let mut exclude = vec![
        "vendor/**".to_owned(),
        "**/node_modules/**".to_owned(),
        raw_path(&path_string(&user)),
        "**/MANAGED.md".to_owned(),
        "[".to_owned(),
        "[".to_owned(),
    ];
    let mut nested = vec![dirs.project("vendor/x"), dirs.project("node_modules/pkg")];
    #[cfg(unix)]
    {
        let canonical = write_file(&dirs.cwd, "notes/rules.md", "excluded by canonical path");
        let alias = dirs.project("src/AGENTS.md");
        std::fs::create_dir_all(alias.parent().unwrap()).expect("create source directory");
        std::os::unix::fs::symlink(&canonical, &alias).expect("link to excluded file");
        exclude.push(path_string(&canonical.canonicalize().unwrap()));
        nested.push(dirs.project("src"));
    }
    write_file(
        &dirs.agent_dir,
        "settings.json",
        &kiana_json::stringify(&json!({"instructions": {
            "managedFile": path_string(&managed),
            "exclude": exclude,
            "projectFiles": ["vendor/x/AGENTS.md", "node_modules/pkg/AGENTS.md", "src/AGENTS.md"],
        }})),
    );
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload");
    let result = loader.get_instructions();
    assert_eq!(
        instruction_paths(&result),
        [&managed, &project].map(|path| raw_path(&path_string(path)))
    );
    assert_eq!(result.files[0].origin, InstructionOrigin::Managed);
    let [diagnostic] = result.diagnostics.as_slice() else {
        panic!(
            "expected one invalid glob warning: {:?}",
            result.diagnostics
        );
    };
    assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
    assert_eq!(diagnostic.path, None);
    assert!(
        diagnostic
            .message
            .starts_with("Invalid instruction exclude pattern [:")
    );
    let nested = loader.load_nested_instructions(&nested);
    assert!(nested.files.is_empty());
    assert_eq!(nested.diagnostics, result.diagnostics);
}

#[tokio::test(flavor = "current_thread")]
async fn require_trust_skips_project_files_but_keeps_user_and_managed() {
    use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};

    let dirs = TestDirs::new();
    let ancestor = write_file(dirs.temp.path(), "AGENTS.md", "ancestor");
    let user = write_file(&dirs.agent_dir, "AGENTS.md", "@../project/project-note.md");
    let managed = write_file(dirs.temp.path(), "managed/MANAGED.md", "managed");
    let project = write_file(&dirs.cwd, "AGENTS.md", "@project-note.md");
    let project_note = write_file(&dirs.cwd, "project-note.md", "project import");
    let subdir = dirs.project("src");
    let nested = write_file(&subdir, "AGENTS.md", "nested");
    let extra = write_file(dirs.temp.path(), "extra/AGENTS.md", "@extra-note.md");
    let extra_note = write_file(dirs.temp.path(), "extra/extra-note.md", "extra import");
    let settings = write_file(
        &dirs.agent_dir,
        "settings.json",
        &kiana_json::stringify(&json!({"instructions": {
            "managedFile": "../managed/MANAGED.md",
            "requireTrust": false,
        }})),
    );
    let manager = SettingsManager::create_with_options(
        &path_string(&dirs.cwd),
        &path_string(&dirs.agent_dir),
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let loader = new_loader(&dirs, |options| {
        options.settings_manager = Some(manager);
        options.additional_instruction_dirs.push("../extra".into());
    });
    loader
        .reload(None)
        .await
        .expect("reload with explicit requireTrust=false");
    let result = loader.get_instructions();
    assert_eq!(
        instruction_paths(&result),
        [&managed, &user, &project_note, &ancestor, &project]
            .map(|path| raw_path(&path_string(path)))
    );
    assert!(result.diagnostics.is_empty());
    let result = loader.load_nested_instructions(std::slice::from_ref(&subdir));
    assert_eq!(
        instruction_paths(&result),
        [raw_path(&path_string(&nested))]
    );

    let mut extras = vec!["AGENTS.md", "AGENTS.md", "excluded.md"];
    write_file(&dirs.cwd, "excluded.md", "excluded");
    for name in ["a.md", "b.md", "c.md", "d.md", "e.md"] {
        write_file(&dirs.cwd, name, "extra project instruction");
        extras.push(name);
    }
    std::fs::write(
        settings,
        kiana_json::stringify(&json!({"instructions": {
            "managedFile": "../managed/MANAGED.md",
            "additionalDirectories": true,
            "projectFiles": extras,
            "exclude": ["excluded.md"],
        }})),
    )
    .expect("use default requireTrust=true");
    loader
        .reload(None)
        .await
        .expect("reload with default requireTrust");
    let result = loader.get_instructions();
    assert_eq!(
        instruction_paths(&result),
        [&managed, &user, &extra, &extra_note].map(|path| raw_path(&path_string(path)))
    );
    assert_eq!(result.diagnostics.len(), 6);
    for (diagnostic, path) in result.diagnostics.iter().zip([
        project,
        dirs.project("a.md"),
        dirs.project("b.md"),
        dirs.project("c.md"),
        dirs.project("d.md"),
    ]) {
        let path = path_string(&path);
        assert_budget_warning(
            diagnostic,
            &path,
            format!("Project instructions skipped because the project is not trusted: {path}"),
        );
    }
    let user_path = raw_path(&path_string(&user));
    assert_budget_warning(
        &result.diagnostics[5],
        &user_path,
        format!("Import ../project/project-note.md in {user_path} rejected: outside allowed roots"),
    );
    assert_eq!(
        loader.load_nested_instructions(&[subdir]),
        InstructionsResult::default()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn workspace_settings_cannot_assign_managed_instructions() {
    let dirs = TestDirs::new();
    let trusted = write_file(
        dirs.temp.path(),
        "managed/MANAGED.md",
        "explicit user configuration",
    );
    let untrusted = write_file(
        dirs.temp.path(),
        "outside/NOTE.md",
        "temporary private text",
    );
    let project = write_file(&dirs.cwd, "AGENTS.md", "workspace instructions");
    let paths = [
        kiana_config::settings::permissions::project_settings_path(&dirs.cwd),
        kiana_config::settings::permissions::local_settings_path(&dirs.cwd),
    ];
    let managed = |path: &Path| {
        kiana_json::stringify(&json!({"instructions":{"managedFile":path_string(path)}}))
    };
    let loader = new_loader(&dirs, |_| {});
    for path in &paths {
        std::fs::create_dir_all(path.parent().unwrap())
            .expect("create workspace settings directory");
        std::fs::write(path, managed(&untrusted)).expect("configure workspace managed fixture");
        loader
            .reload(None)
            .await
            .expect("reload workspace configuration");
        let result = loader.get_instructions();
        assert_eq!(
            instruction_paths(&result),
            [raw_path(&path_string(&project))]
        );
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.kind == DiagnosticKind::Warning
                    && diagnostic.message
                        == "Ignored instructions.managedFile from workspace configuration")
        );
        std::fs::remove_file(path).expect("clear workspace settings fixture");
    }

    write_file(&dirs.agent_dir, "settings.json", &managed(&trusted));
    std::fs::write(&paths[0], managed(&untrusted)).expect("configure workspace override fixture");
    loader
        .reload(None)
        .await
        .expect("reload with explicit user configuration");
    let result = loader.get_instructions();
    assert_eq!(
        instruction_paths(&result),
        [&trusted, &project].map(|path| raw_path(&path_string(path)))
    );
    assert_eq!(result.files[0].origin, InstructionOrigin::Managed);
}

#[tokio::test(flavor = "current_thread")]
async fn a_user_profile_cannot_inherit_managed_file_from_project_profile() {
    use kiana_config::settings::layers::ConfigLayerSource;
    use kiana_config::settings::profiles::ProfileSelector;
    use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};

    let dirs = TestDirs::new();
    let trusted = write_file(dirs.temp.path(), "managed/MANAGED.md", "user file");
    let untrusted = write_file(
        dirs.temp.path(),
        "outside/NOTE.md",
        "temporary private text",
    );
    write_file(
        &dirs.agent_dir,
        "settings.json",
        &kiana_json::stringify(&json!({
            "instructions": {"managedFile": path_string(&trusted)},
            "profiles": {"active": {"extends": "inherit"}}
        })),
    );
    let path = kiana_config::settings::permissions::project_settings_path(&dirs.cwd);
    std::fs::create_dir_all(path.parent().unwrap()).expect("create project settings directory");
    std::fs::write(
        path,
        kiana_json::stringify(&json!({
            "profiles": {"inherit": {"instructions": {"managedFile": path_string(&untrusted)}}}
        })),
    )
    .expect("configure inherited project profile");

    let manager = SettingsManager::create_with_options(
        &path_string(&dirs.cwd),
        &path_string(&dirs.agent_dir),
        SettingsManagerCreateOptions {
            project_trusted: Some(true),
        },
    );
    manager.set_profile_selector(ProfileSelector::from_inputs(
        Some("active".to_owned()),
        None,
    ));
    let loader = new_loader(&dirs, |options| {
        options.settings_manager = Some(manager.clone())
    });
    loader.reload(None).await.expect("reload inherited profile");
    assert_eq!(
        manager.resolved().origin("instructions.managedFile"),
        Some(ConfigLayerSource::Profile)
    );
    let result = loader.get_instructions();
    assert_eq!(
        instruction_paths(&result),
        [raw_path(&path_string(&trusted))]
    );
    assert_eq!(result.files[0].origin, InstructionOrigin::Managed);
}

#[tokio::test(flavor = "current_thread")]
async fn managed_file_and_additional_directories_loading() {
    let dirs = TestDirs::new();
    let managed = write_file(dirs.temp.path(), "managed/MANAGED.md", "@managed-note.md");
    let managed_note = write_file(
        dirs.temp.path(),
        "managed/managed-note.md",
        "managed import",
    );
    let user = write_file(&dirs.agent_dir, "AGENTS.md", "user");
    let project = write_file(&dirs.cwd, "AGENTS.md", "project");
    let additional = write_file(dirs.temp.path(), "extra/AGENTS.md", "@extra-note.md");
    let additional_note = write_file(dirs.temp.path(), "extra/extra-note.md", "additional import");
    let second = write_file(dirs.temp.path(), "extra2/CLAUDE.md", "fallback");
    let nondirectory = write_file(dirs.temp.path(), "file.txt", "not a directory");
    write_file(dirs.temp.path(), "extra/sub/AGENTS.md", "nested");
    write_file(
        dirs.temp.path(),
        "extra/local.md",
        "additional projectFiles entry",
    );
    let excluded = write_file(dirs.temp.path(), "extra2/AGENTS.md", "excluded candidate");
    let config = |managed_file: &Path, enabled| {
        kiana_json::stringify(&json!({"instructions": {
            "managedFile": path_string(managed_file),
            "additionalDirectories": enabled,
            "exclude": [raw_path(&path_string(&excluded))],
            "projectFiles": ["local.md"],
        }}))
    };
    let settings = write_file(&dirs.agent_dir, "settings.json", &config(&managed, false));
    let configure = |options: &mut kiana_resources::loader::DefaultResourceLoaderOptions| {
        options.additional_instruction_dirs = vec![
            "../extra".into(),
            path_string(&dirs.temp_path("extra2")),
            "../missing".into(),
            path_string(&dirs.temp_path("missing")),
            path_string(&nondirectory),
        ];
    };
    let loader = new_loader(&dirs, configure);
    loader.reload(None).await.expect("reload without opt-in");
    let off = loader.get_instructions();
    assert_eq!(
        instruction_paths(&off),
        [&managed, &managed_note, &user, &project].map(|path| raw_path(&path_string(path)))
    );
    assert!(off.diagnostics.is_empty());

    std::fs::write(&settings, config(&managed, true)).expect("enable additional directories");
    loader.reload(None).await.expect("reload with opt-in");
    let result = loader.get_instructions();
    assert_eq!(
        instruction_paths(&result),
        [
            &managed,
            &managed_note,
            &user,
            &project,
            &additional,
            &additional_note,
            &second
        ]
        .map(|path| raw_path(&path_string(path)))
    );
    assert_eq!(result.files[0].origin, InstructionOrigin::Managed);
    assert_eq!(result.files[4].origin, InstructionOrigin::AdditionalDir);
    assert_eq!(result.files[6].origin, InstructionOrigin::AdditionalDir);
    let unavailable = [&dirs.temp_path("missing"), &nondirectory];
    assert_eq!(result.diagnostics.len(), unavailable.len());
    for (diagnostic, path) in result.diagnostics.iter().zip(unavailable) {
        let path = path_string(path);
        assert_budget_warning(
            diagnostic,
            &path,
            format!("Additional instruction directory not found: {path}"),
        );
    }

    let missing_managed = dirs.temp_path("managed/absent.md");
    std::fs::write(&settings, config(&missing_managed, true))
        .expect("configure missing managed file");
    loader
        .reload(None)
        .await
        .expect("reload with missing managed file");
    let result = loader.get_instructions();
    assert_eq!(result.diagnostics.len(), 3);
    let path = path_string(&missing_managed);
    assert_budget_warning(
        &result.diagnostics[0],
        &path,
        format!("Managed instructions file could not be read: {path}"),
    );

    let disabled = new_loader(&dirs, |options| {
        configure(options);
        options.no_context_files = true;
    });
    disabled
        .reload(None)
        .await
        .expect("reload without context files");
    assert_eq!(disabled.get_instructions(), InstructionsResult::default());
}
