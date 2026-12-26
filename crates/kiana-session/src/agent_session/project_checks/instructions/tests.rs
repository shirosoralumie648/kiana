use super::*;
use std::fs;

fn loaded(path: &Path, content: &str) -> InstructionFile {
    InstructionFile {
        path: path.display().to_string(),
        content: content.into(),
        origin: InstructionOrigin::Subdirectory,
        import_parent: None,
        bytes: content.len(),
        original_bytes: content.len(),
        truncated: false,
        depth: 0,
        rule_trigger: None,
    }
}

#[test]
fn migration_tracks_only_loaded_paths_and_never_executes_manifest_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let nested = root.join("pkg");
    fs::create_dir_all(nested.join("tests/unit")).unwrap();
    fs::write(
        nested.join("package.json"),
        r#"{"scripts":{"test":"touch unexpected"}}"#,
    )
    .unwrap();
    let doc = loaded(
        &nested.join("AGENTS.md"),
        r#"try running cargo test
<!-- kiana-check {"testTarget":"tests/unit"} -->
<!-- kiana-check {"script":"test"} -->
<!-- kiana-check {"script":"old"} -->"#,
    );
    let old = report(&root, std::slice::from_ref(&doc), &|_| true, None);
    assert!(
        old.contains("AGENTS.md:2")
            && old.contains("指令版本")
            && old.contains(nested.to_str().unwrap())
    );
    assert_eq!(old.matches("已过期").count(), 1);
    fs::rename(nested.join("tests/unit"), nested.join("tests/new")).unwrap();
    let new = report(&root, &[doc], &|_| true, None);
    assert_eq!(new.matches("已过期").count(), 2);
    assert!(!nested.join("unexpected").exists());
    assert!(report(&root, &[], &|_| true, None).contains("没有可检查"));
}

#[test]
fn missing_prerequisites_and_access_failures_are_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let doc = loaded(
        &root.join("AGENTS.md"),
        r#"<!-- kiana-check {"path":"node_modules/a"} -->
<!-- kiana-check {"path":"generated/data"} -->
<!-- kiana-check {"path":"hidden"} -->
<!-- kiana-check {"path":"../external"} -->
<!-- kiana-check {"script":"run ; exit 0"} -->
<!-- kiana-check {"path":"output","generated":true} -->
<!-- kiana-check {"testTarget":"cargo test --all"} -->"#,
    );
    let text = report(&root, &[doc], &|p| !p.ends_with("hidden"), None);
    assert_eq!(text.matches("无法核实").count(), 7, "{text}");
    assert!(!text.contains("已过期"));
}

#[test]
fn unavailable_or_mismatched_receipts_do_not_prove_zero_tests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let doc = loaded(
        &root.join("AGENTS.md"),
        r#"<!-- kiana-check {"testTarget":"."} -->"#,
    );
    let note = ProjectTestReceipt {
        root: root.clone(),
        target: ".".into(),
        version: "outdated".into(),
        collected: 0,
    };
    let text = report(&root, &[doc], &|_| true, Some(&note));
    assert!(text.contains("未运行") && !text.contains("未收集测试"));
}

#[test]
fn zero_requires_a_matching_target_and_revision_and_never_claims_success() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .current_dir(&root)
                .args([
                    "-c",
                    "user.name=Tester",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false"
                ])
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q"]);
    fs::write(root.join("suite.py"), "# no tests yet").unwrap();
    git(&["add", "suite.py"]);
    git(&["commit", "-qm", "empty suite"]);
    let doc = loaded(
        &root.join("AGENTS.md"),
        r#"<!-- kiana-check {"testTarget":"suite.py"} -->
<!-- kiana-check {"testTarget":"suite.py","allowZero":true} -->
<!-- kiana-check {"testTarget":"."} -->"#,
    );
    let mut note = ProjectTestReceipt {
        root: root.clone(),
        target: "suite.py".into(),
        version: crate::receipt::workspace_fingerprint(&root).unwrap(),
        collected: 0,
    };
    let inspect = |note: &ProjectTestReceipt| {
        report(&root, std::slice::from_ref(&doc), &|_| true, Some(note))
    };
    let result = inspect(&note);
    assert_eq!(result.matches("未收集测试").count(), 1);
    assert_eq!(result.matches("声明允许").count(), 1);
    assert_eq!(result.matches("未运行").count(), 1);
    note.collected = 4;
    let result = inspect(&note);
    assert!(result.contains("收集了 4 项") && !result.contains("通过"));
    fs::write(root.join("suite.py"), "# different version").unwrap();
    assert!(!inspect(&note).contains("回执"));
}
