use super::*;

#[cfg(unix)]
#[test]
fn recursive_package_scans_warn_about_cycles_and_depth() {
    use crate::diagnostics::DiagnosticKind;
    use crate::directory_scan::MAX_SCAN_DEPTH;
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    symlink(".", root.join("loop")).expect("directory loop");
    symlink("b", root.join("a")).expect("first cyclic link");
    symlink("a", root.join("b")).expect("second cyclic link");
    write(&root.join("kept/SKILL.md"), "kept");

    let deepest = (0..MAX_SCAN_DEPTH).fold(root.to_path_buf(), |path, _| path.join("nested"));
    write(&deepest.join("included.md"), "at limit");
    write(&deepest.join("nested/SKILL.md"), "below limit");

    let dir = root.to_str().expect("utf8");
    for resource_type in [ResourceType::Skills, ResourceType::Prompts] {
        let mut scan = PackageScan::new(dir, None);
        let mut files = Vec::new();
        if resource_type == ResourceType::Skills {
            collect_skill_entries_inner(dir, SkillDiscoveryMode::Kiana, 0, &mut scan, &mut files);
        } else {
            collect_files_inner(dir, resource_type, 0, &mut scan, &mut files);
            assert!(files.contains(&deepest.join("included.md").to_string_lossy().into_owned()));
        }
        assert!(files.contains(&root.join("kept/SKILL.md").to_string_lossy().into_owned()));
        assert!(
            !files.contains(
                &deepest
                    .join("nested/SKILL.md")
                    .to_string_lossy()
                    .into_owned()
            )
        );

        let diagnostics = scan.directories.diagnostics;
        for name in ["loop", "a", "b"] {
            let expected_path = root.join(name);
            assert!(diagnostics.iter().any(|diag| {
                diag.kind == DiagnosticKind::Warning
                    && diag.path.as_deref() == expected_path.to_str()
                    && diag.message.contains("cycle")
            }));
        }
        assert!(diagnostics.iter().any(|diag| {
            diag.kind == DiagnosticKind::Warning && diag.message.contains("Maximum scan depth")
        }));
    }
}

fn write(path: &std::path::Path, contents: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, contents).expect("write");
}

#[test]
fn prefix_ignore_pattern_matches_ts() {
    assert_eq!(prefix_ignore_pattern("  ", ""), None);
    assert_eq!(prefix_ignore_pattern("# comment", ""), None);
    assert_eq!(
        prefix_ignore_pattern("\\# not comment", ""),
        Some("\\# not comment".into())
    );
    assert_eq!(
        prefix_ignore_pattern("!keep", "sub/"),
        Some("!sub/keep".into())
    );
    assert_eq!(
        prefix_ignore_pattern("\\!literal", "sub/"),
        Some("sub/!literal".into())
    );
    assert_eq!(
        prefix_ignore_pattern("/anchored", "sub/"),
        Some("sub/anchored".into())
    );
}

#[test]
fn collect_skill_entries_stops_at_skill_md() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(&root.join("root-skill").join("SKILL.md"), "x");
    write(
        &root.join("root-skill").join("nested").join("SKILL.md"),
        "y",
    );
    write(&root.join("loose.md"), "z");
    let entries =
        collect_auto_skill_entries(root.to_str().expect("utf8"), SkillDiscoveryMode::Kiana);
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .any(|entry| entry.ends_with("root-skill/SKILL.md"))
    );
    assert!(entries.iter().any(|entry| entry.ends_with("loose.md")));
    assert!(!entries.iter().any(|entry| entry.contains("nested")));
}

#[test]
fn agents_mode_only_collects_loose_markdown_below_root() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(&root.join("root-file.md"), "x");
    write(&root.join("nested-skill").join("SKILL.md"), "y");
    write(&root.join("third-party").join("child-skill.md"), "z");
    let entries =
        collect_auto_skill_entries(root.to_str().expect("utf8"), SkillDiscoveryMode::Agents);
    assert!(!entries.iter().any(|entry| entry.ends_with("root-file.md")));
    assert!(
        entries
            .iter()
            .any(|entry| entry.ends_with("nested-skill/SKILL.md"))
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.ends_with("child-skill.md"))
    );
}

#[test]
fn readdir_order_is_sorted_like_node() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    // 按非字典序创建，确认遍历不看文件系统顺序。
    write(&root.join("z.md"), "z");
    write(&root.join("a.md"), "a");
    write(&root.join("m.md"), "m");
    write(&root.join("z-skill").join("SKILL.md"), "z");
    write(&root.join("a-skill").join("SKILL.md"), "a");
    write(&root.join("m-dir").join("child.md"), "m");

    let root_text = root.to_str().expect("utf8");
    assert_eq!(
        collect_auto_prompt_entries(root_text),
        vec![
            root.join("a.md").to_string_lossy().into_owned(),
            root.join("m.md").to_string_lossy().into_owned(),
            root.join("z.md").to_string_lossy().into_owned(),
        ]
    );
    // 目录条目在原位置递归：a-skill -> a.md -> m-dir -> m.md -> z-skill -> z.md。
    assert_eq!(
        collect_auto_skill_entries(root_text, SkillDiscoveryMode::Kiana),
        vec![
            root.join("a-skill/SKILL.md").to_string_lossy().into_owned(),
            root.join("a.md").to_string_lossy().into_owned(),
            root.join("m.md").to_string_lossy().into_owned(),
            root.join("z-skill/SKILL.md").to_string_lossy().into_owned(),
            root.join("z.md").to_string_lossy().into_owned(),
        ]
    );
    assert_eq!(
        collect_resource_files(root_text, ResourceType::Prompts, None),
        vec![
            root.join("a-skill/SKILL.md").to_string_lossy().into_owned(),
            root.join("a.md").to_string_lossy().into_owned(),
            root.join("m-dir/child.md").to_string_lossy().into_owned(),
            root.join("m.md").to_string_lossy().into_owned(),
            root.join("z-skill/SKILL.md").to_string_lossy().into_owned(),
            root.join("z.md").to_string_lossy().into_owned(),
        ]
    );
}

#[test]
fn gitignore_is_prefixed_and_respected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(&root.join(".gitignore"), "venv\n");
    write(&root.join("good").join("SKILL.md"), "x");
    write(&root.join("venv").join("bad").join("SKILL.md"), "y");
    let entries =
        collect_auto_skill_entries(root.to_str().expect("utf8"), SkillDiscoveryMode::Kiana);
    assert!(entries.iter().any(|entry| entry.contains("good")));
    assert!(!entries.iter().any(|entry| entry.contains("venv")));
}

#[test]
fn ignore_matcher_matches_node_ignore_defaults() {
    // npm `ignore()` 默认 `ignorecase: true`（package-manager.ts 的 `ignore()` 无参数）。
    let mut matcher = IgnoreMatcher::new("/root");
    matcher.add_line("foo");
    assert!(matcher.ignores("foo", false));
    assert!(matcher.ignores("FOO", false));
    assert!(matcher.ignores("sub/Foo", false));
    assert!(!matcher.ignores("foobar", false));

    // brace 是字面量（不展开）。
    let mut matcher = IgnoreMatcher::new("/root");
    matcher.add_line("a{b,c}");
    assert!(matcher.ignores("a{b,c}", false));
    assert!(!matcher.ignores("ab", false));
    assert!(!matcher.ignores("ac", false));

    // POSIX 字符类按 git wildmatch 解释。
    let mut matcher = IgnoreMatcher::new("/root");
    matcher.add_line("a[[:alpha:]]");
    assert!(matcher.ignores("ab", false));
    assert!(!matcher.ignores("a1", false));

    // 目录规则只在目录路径（带尾部 `/`）上生效。
    let mut matcher = IgnoreMatcher::new("/root");
    matcher.add_line("foo/");
    assert!(matcher.ignores("foo", true));
    assert!(!matcher.ignores("foo", false));

    // 非 basename 模式的结尾断言不匹配后代路径。
    let mut matcher = IgnoreMatcher::new("/root");
    matcher.add_line("a/**");
    matcher.add_line("!a/b");
    assert!(!matcher.ignores("a/b", false));
    assert!(matcher.ignores("a/b/c", false));
}

#[test]
fn gitignore_matching_is_case_insensitive_during_discovery() {
    // node-ignore 默认 ignorecase；混合大小写目录也必须被剪枝。
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(&root.join(".gitignore"), "venv\n");
    write(&root.join("good").join("SKILL.md"), "x");
    write(&root.join("VENV").join("bad").join("SKILL.md"), "y");
    let entries =
        collect_auto_skill_entries(root.to_str().expect("utf8"), SkillDiscoveryMode::Kiana);
    assert!(entries.iter().any(|entry| entry.contains("good")));
    assert!(!entries.iter().any(|entry| entry.contains("VENV")));
}
