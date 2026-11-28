//! 经资源重载入口验证导入顺序、文件边界和提示视图，所有导入目标均来自临时夹具。

mod resource_loader_support;

use std::path::Path;

use kiana_resources::diagnostics::DiagnosticKind;
use kiana_resources::loader::instructions::{InstructionOrigin, InstructionsResult};
use kiana_resources::system_prompt::render_project_context;
use resource_loader_support::{TestDirs, new_loader, write_file};
use serde_json::{Value, json};

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn raw_path(path: &Path) -> String {
    let path = path_string(path);
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path
    }
}

fn paths(result: &InstructionsResult) -> Vec<&str> {
    result.files.iter().map(|file| file.path.as_str()).collect()
}

fn settings(dirs: &TestDirs, config: Value) {
    write_file(
        &dirs.agent_dir,
        "settings.json",
        &kiana_json::stringify(&json!({"instructions": config})),
    );
}

fn assert_warning(result: &InstructionsResult, index: usize, path: &str, message: String) {
    let diagnostic = &result.diagnostics[index];
    assert_eq!(diagnostic.kind, DiagnosticKind::Warning);
    assert_eq!(diagnostic.path.as_deref(), Some(path));
    assert_eq!(diagnostic.message, message);
}

#[cfg(unix)]
fn fixture_home(test_name: &str) -> Option<std::path::PathBuf> {
    // 仅在子进程覆盖 HOME，避免并行测试共享可变环境，也无需读取真实 home。
    const FIXTURE: &str = "KIANA_INSTRUCTION_TEST_HOME";
    if let Some(home) = std::env::var_os(FIXTURE) {
        return Some(home.into());
    }
    let home = tempfile::tempdir().expect("temporary home");
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", test_name])
        .env(FIXTURE, home.path())
        .env("HOME", home.path())
        .output()
        .expect("run with temporary home");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    None
}

#[tokio::test(flavor = "current_thread")]
async fn imports_load_depth_first_with_per_file_blocks() {
    #[cfg(unix)]
    let Some(home) = fixture_home("imports_load_depth_first_with_per_file_blocks") else {
        return;
    };
    let dirs = TestDirs::new();
    let mut expected = vec![
        dirs.project("AGENTS.md"),
        write_file(&dirs.cwd, ".kiana/instructions/a.md", "@./c.md"),
        write_file(&dirs.cwd, ".kiana/instructions/c.md", "child"),
        write_file(&dirs.cwd, "b.md", "second sibling"),
    ];
    #[cfg(unix)]
    expected.push(write_file(&home, "agent-note.md", "home note"));
    expected.push(write_file(&dirs.cwd, "dir/with space.md", "space"));
    write_file(
        &dirs.cwd,
        "AGENTS.md",
        &format!(
            "@.kiana/instructions/a.md#section\n@./b.md\n{}@dir/with\\ space.md#heading\n@.kiana/instructions/a.md\n@.kiana/instructions/../instructions/a.md\n@nope.md",
            if cfg!(unix) { "@~/agent-note.md\n" } else { "" }
        ),
    );
    let loader = new_loader(&dirs, |options| {
        #[cfg(unix)]
        options.additional_instruction_dirs.push(path_string(&home));
        #[cfg(not(unix))]
        let _ = options;
    });
    loader.reload(None).await.expect("reload");
    let result = loader.get_instructions();
    assert_eq!(
        paths(&result),
        expected
            .iter()
            .map(|path| raw_path(path))
            .collect::<Vec<_>>()
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    for (index, file) in result.files.iter().enumerate().skip(1) {
        let (depth, parent) = if index == 2 { (2, 1) } else { (1, 0) };
        assert_eq!(file.origin, InstructionOrigin::Import);
        assert_eq!(file.depth, depth);
        assert_eq!(
            file.import_parent.as_deref(),
            Some(result.files[parent].path.as_str())
        );
    }
    let prompt = render_project_context(&loader.get_agents_files().agents_files);
    assert_eq!(
        prompt.matches("</project_instructions>").count(),
        expected.len()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn import_depth_limit_stops_chain() {
    let dirs = TestDirs::new();
    let root = write_file(&dirs.cwd, "AGENTS.md", "@a.md");
    let mut expected = vec![raw_path(&root)];
    for (name, content) in [
        ("a.md", "@b.md"),
        ("b.md", "@c.md"),
        ("c.md", "@d.md"),
        ("d.md", "@e.md"),
        ("e.md", "@f.md\n@f.md"),
        ("f.md", "too deep"),
    ] {
        expected.push(raw_path(&write_file(&dirs.cwd, name, content)));
    }

    let loader = new_loader(&dirs, |_| {});
    loader
        .reload(None)
        .await
        .expect("reload with default depth");
    let result = loader.get_instructions();
    assert_eq!(paths(&result), expected[..6]);
    assert_eq!(
        result
            .files
            .iter()
            .map(|file| file.depth)
            .collect::<Vec<_>>(),
        [0, 1, 2, 3, 4, 5]
    );
    assert_eq!(result.diagnostics.len(), 1);
    assert_warning(
        &result,
        0,
        &expected[5],
        format!(
            "Import depth limit (5) exceeded at {}; skipped f.md",
            expected[5]
        ),
    );

    for config in [json!({"maxImportDepth": 0}), json!({"imports": false})] {
        settings(&dirs, config);
        loader
            .reload(None)
            .await
            .expect("reload with imports disabled");
        let result = loader.get_instructions();
        assert_eq!(paths(&result), expected[..1]);
        assert!(result.diagnostics.is_empty());
    }
}

#[tokio::test(flavor = "current_thread")]
async fn import_cycles_are_reported_once() {
    let dirs = TestDirs::new();
    let [root, a, b, d, c] = [
        ("AGENTS.md", "@a.md @c.md"),
        ("a.md", "@b.md @d.md"),
        ("b.md", "@a.md @./a.md#again @d.md"),
        ("d.md", "shared"),
        ("c.md", "@c.md @./c.md"),
    ]
    .map(|(path, content)| raw_path(&write_file(&dirs.cwd, path, content)));
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload with cycles");
    let result = loader.get_instructions();
    assert_eq!(paths(&result), [&root, &a, &b, &d, &c]);
    assert_eq!(result.diagnostics.len(), 2);
    assert_warning(
        &result,
        0,
        &b,
        format!("Import cycle detected: {a} -> {b} -> {a}"),
    );
    assert_warning(&result, 1, &c, format!("Import cycle detected: {c} -> {c}"));
}

#[tokio::test(flavor = "current_thread")]
async fn imports_reject_outside_roots_urls_directories_and_symlink_escapes() {
    #[cfg(unix)]
    let Some(home) =
        fixture_home("imports_reject_outside_roots_urls_directories_and_symlink_escapes")
    else {
        return;
    };
    let dirs = TestDirs::new();
    let cwd = dirs.project("nested");
    std::fs::create_dir_all(&cwd).expect("create nested cwd");
    write_file(&dirs.cwd, ".git", "gitdir: elsewhere");
    let outside = write_file(dirs.temp.path(), "outside.md", "outside content");
    let similarly_named_root = write_file(
        dirs.temp.path(),
        "project-other/secret.md",
        "outside prefix",
    );
    let good = write_file(&dirs.cwd, "rules/allowed.md", "inside project");
    let outside_url = url::Url::from_file_path(&outside)
        .expect("outside file URL")
        .to_string();
    let inside_url = url::Url::from_file_path(&good)
        .expect("inside file URL")
        .to_string();
    let mut rejects = vec![
        (
            raw_path(&outside).replace(' ', "\\ "),
            raw_path(&outside),
            "outside allowed roots",
        ),
        (
            "https://example.com/a.md".into(),
            "https://example.com/a.md".into(),
            "URL imports are not supported",
        ),
        (outside_url.clone(), outside_url, "outside allowed roots"),
        (
            "../../outside.md".into(),
            "../../outside.md".into(),
            "outside allowed roots",
        ),
        (
            raw_path(&similarly_named_root).replace(' ', "\\ "),
            raw_path(&similarly_named_root),
            "outside allowed roots",
        ),
        ("../rules".into(), "../rules".into(), "path is a directory"),
        (
            inside_url.clone(),
            inside_url,
            "URL imports are not supported",
        ),
        (
            "https://".into(),
            "https://".into(),
            "URL imports are not supported",
        ),
    ];
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        write_file(&home, "outside-agent-note.md", "outside home");
        rejects.push((
            "~/outside-agent-note.md".into(),
            "~/outside-agent-note.md".into(),
            "outside allowed roots",
        ));
        symlink(&good, cwd.join("allowed-alias.md")).expect("create in-root alias");
        symlink(&outside, cwd.join("escape.md")).expect("create escaping link");
        symlink(cwd.join("loop.md"), cwd.join("loop.md")).expect("create link cycle");
        rejects.push((
            "escape.md".into(),
            "escape.md".into(),
            "outside allowed roots",
        ));
        rejects.push(("loop.md".into(), "loop.md".into(), "unresolvable path"));
    }
    #[cfg(not(unix))]
    let _ = &mut rejects;
    let body = rejects
        .iter()
        .map(|(token, _, _)| format!("@{token}\n"))
        .collect::<String>();
    let alias = if cfg!(unix) { " @allowed-alias.md" } else { "" };
    let root = raw_path(&write_file(
        &cwd,
        "AGENTS.md",
        &format!("{body}@../rules/allowed.md{alias}"),
    ));
    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));
    loader
        .reload(None)
        .await
        .expect("reload with rejected paths");
    let result = loader.get_instructions();
    assert_eq!(paths(&result), [&root, &raw_path(&good)]);
    assert_eq!(result.files[1].content, "inside project");
    assert_eq!(result.diagnostics.len(), rejects.len());
    for (index, (_, import, reason)) in rejects.iter().enumerate() {
        assert_warning(
            &result,
            index,
            &root,
            format!("Import {import} in {root} rejected: {reason}"),
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn imports_use_nearest_project_root_agent_and_configured_roots() {
    let dirs = TestDirs::new();
    let cwd = dirs.project("repo/nested");
    let repo = dirs.project("repo");
    write_file(&dirs.cwd, ".git", "gitdir: outer");
    write_file(&repo, ".git", "gitdir: nearest");
    let outer = write_file(&dirs.cwd, "outer.md", "outer");
    let agent = write_file(&dirs.agent_dir, "agent.md", "user");
    let managed_root = write_file(dirs.temp.path(), "managed/MANAGED.md", "managed root");
    let managed = write_file(dirs.temp.path(), "managed/part.md", "managed");
    let additional = write_file(dirs.temp.path(), "additional/part.md", "additional");
    let project = write_file(&repo, "part.md", "project");
    settings(&dirs, json!({"managedFile": path_string(&managed_root)}));
    let root = write_file(
        &cwd,
        "AGENTS.md",
        "@../../outer.md @../part.md @../../../agent/agent.md @../../../managed/part.md @../../../additional/part.md",
    );
    let loader = new_loader(&dirs, |options| {
        options.cwd = path_string(&cwd);
        options.additional_instruction_dirs = vec!["../../../additional".into()];
    });
    loader
        .reload(None)
        .await
        .expect("reload with configured roots");
    let result = loader.get_instructions();
    assert_eq!(
        paths(&result),
        [
            &managed_root,
            &root,
            &project,
            &agent,
            &managed,
            &additional
        ]
        .map(|path| raw_path(path))
    );
    assert_eq!(result.diagnostics.len(), 1);
    assert_warning(
        &result,
        0,
        &raw_path(&root),
        format!(
            "Import ../../outer.md in {} rejected: outside allowed roots",
            raw_path(&root)
        ),
    );
    assert!(
        result
            .files
            .iter()
            .all(|file| file.path != raw_path(&outer))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn code_regions_and_emails_are_not_imports() {
    let dirs = TestDirs::new();
    let root = write_file(
        &dirs.cwd,
        "AGENTS.md",
        concat!(
            "```md\n @a.md\n````\n",
            "~~~\n@a.md\n~~~\n",
            "Use ` @b.md ` or ``one ` @b.md\ncontinued``.\n",
            "user@example.com @@x @ \n",
            "<!-- @c.md\n @c.md --> @./d.md\n",
            "<!-- note --> @./d.md @nope.md\n",
            "Inline <span title=\"> @c.md\">html</span>\n",
            "@./d.md<span title=\" @c.md \">html</span>\n",
            "<div>\n@c.md\n</div>\n\n",
            "Unpaired ` punctuation @123.md\n",
            "@中文.md\n",
            "\n@with`tick.md\n",
            "<!-- @c.md",
        ),
    );
    for name in ["a.md", "b.md", "c.md", "example.com", "x", "@x"] {
        write_file(&dirs.cwd, name, "ignored");
    }
    let expected = [
        root,
        write_file(&dirs.cwd, "d.md", "after comment"),
        write_file(&dirs.cwd, "123.md", "digit"),
        write_file(&dirs.cwd, "中文.md", "Unicode"),
        write_file(&dirs.cwd, "with`tick.md", "literal backtick"),
    ]
    .map(|path| raw_path(&path));
    let loader = new_loader(&dirs, |_| {});
    loader.reload(None).await.expect("reload markdown");
    let result = loader.get_instructions();
    assert_eq!(paths(&result), expected);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}

#[tokio::test(flavor = "current_thread")]
async fn imports_respect_budget_escape_and_global_dedup() {
    let dirs = TestDirs::new();
    let root_body = "@./nested/AGENTS.md";
    let root = raw_path(&write_file(&dirs.cwd, "AGENTS.md", root_body));
    let cwd = dirs.project("nested");
    let parent = raw_path(&write_file(
        &cwd,
        "AGENTS.md",
        &format!("@../AGENTS.md\n{}\n@details&.md", "x".repeat(48)),
    ));
    let closer = "</project_instructions>";
    let body = format!("{closer}é and a longer payload");
    let imported = raw_path(&write_file(&cwd, "details&.md", &body));
    let total = root_body.len() + 40 + closer.len() + 1;
    let loader = new_loader(&dirs, |options| options.cwd = path_string(&cwd));

    for escape in ["xml", "off"] {
        settings(
            &dirs,
            json!({"maxFileBytes": 40, "maxBytes": total, "escape": escape}),
        );
        loader
            .reload(None)
            .await
            .expect("reload with budget and escape");
        let result = loader.get_instructions();
        assert_eq!(paths(&result), [&root, &parent, &imported]);
        assert_eq!(result.files[0].origin, InstructionOrigin::Project);
        assert_eq!(result.files[1].origin, InstructionOrigin::Project);
        assert_eq!(result.files[1].bytes, 40);
        assert_eq!(result.files[2].origin, InstructionOrigin::Import);
        assert_eq!(
            result.files[2].import_parent.as_deref(),
            Some(parent.as_str())
        );
        assert_eq!(result.files[2].content, closer);
        assert_eq!(result.files[2].original_bytes, body.len());
        assert_eq!(result.files[2].bytes, closer.len());
        assert!(result.files[2].truncated);
        assert_eq!(result.diagnostics.len(), 3);
        assert_warning(
            &result,
            2,
            &imported,
            format!(
                "Loaded only {} of 40 bytes from {imported} under the {total}-byte project instruction budget",
                closer.len()
            ),
        );

        let view = loader.get_agents_files().agents_files;
        let prompt = render_project_context(&view);
        if escape == "xml" {
            assert!(view[2].path.ends_with("details&amp;.md"));
            assert_eq!(view[2].content, "&lt;/project_instructions>");
            assert_eq!(prompt.matches(closer).count(), 3);
        } else {
            assert_eq!(view[2].path, path_string(&cwd.join("details&.md")));
            assert_eq!(view[2].content.as_bytes(), closer.as_bytes());
            assert_eq!(prompt.matches(closer).count(), 4);
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn import_fanout_is_bounded_by_max_import_files() {
    let dirs = TestDirs::new();
    let imports = |range: std::ops::RangeInclusive<usize>| -> String {
        range.map(|index| format!("@f{index}.md\n")).collect()
    };
    let root = raw_path(&write_file(&dirs.cwd, "AGENTS.md", &imports(1..=70)));
    let expected = (1..=70)
        .map(|index| raw_path(&write_file(&dirs.cwd, &format!("f{index}.md"), "x")))
        .collect::<Vec<_>>();
    let loader = new_loader(&dirs, |_| {});

    for (config, limit, loaded) in [
        (json!({}), 64, 64),
        (json!({"maxImportFiles": 0}), 0, 70),
        (json!({"maxImportFiles": 1}), 1, 1),
    ] {
        settings(&dirs, config);
        loader.reload(None).await.expect("reload with fanout limit");
        let result = loader.get_instructions();
        assert_eq!(result.files[0].path, root);
        assert_eq!(paths(&result)[1..], expected[..loaded]);
        assert!(
            result.files[1..]
                .iter()
                .all(|file| file.origin == InstructionOrigin::Import)
        );
        assert_eq!(result.diagnostics.len(), usize::from(loaded < 70));
        if loaded < 70 {
            assert_warning(
                &result,
                0,
                &root,
                format!(
                    "Import limit ({limit}) reached; skipped {} import(s) from {root}",
                    70 - loaded
                ),
            );
        }
    }

    settings(&dirs, json!({"projectFiles": ["second.md"]}));
    write_file(
        &dirs.cwd,
        "AGENTS.md",
        &format!("@missing.md\n{}@f1.md", imports(1..=60)),
    );
    let second = raw_path(&write_file(&dirs.cwd, "second.md", &imports(61..=70)));
    loader.reload(None).await.expect("reload with two roots");
    let result = loader.get_instructions();
    assert_eq!(result.files[0].path, root);
    assert_eq!(paths(&result)[1..61], expected[..60]);
    assert_eq!(result.files[61].path, second);
    assert_eq!(paths(&result)[62..], expected[60..64]);
    assert_eq!(result.diagnostics.len(), 1);
    assert_warning(
        &result,
        0,
        &second,
        format!("Import limit (64) reached; skipped 6 import(s) from {second}"),
    );
}
