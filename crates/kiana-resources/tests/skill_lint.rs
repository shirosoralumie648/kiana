//! `kiana skill lint` 的检查项覆盖：10 个问题样例、干净技能与内置技能不误报。

use std::path::{Path, PathBuf};

use kiana_resources::skills::{
    SkillLintIssueKind, SkillLintOptions, lint_skill_dir_with_options, lint_skill_path,
    lint_skill_paths, lint_skills_root,
};

fn write_file(root: &Path, relative: &str, content: impl AsRef<[u8]>) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

fn write_skill(root: &Path, name: &str, body: &str) {
    write_file(
        root,
        &format!("{name}/SKILL.md"),
        format!("---\nname: {name}\ndescription: Fixture skill {name}\n---\n\n{body}\n"),
    );
}

/// 10 个独立问题样例（每个技能恰好一个问题），外加一个干净技能。
fn build_fixture(root: &Path) {
    // 1. 混进来的 .git 目录。
    write_skill(root, "junk-git", "Clean body.");
    write_file(root, "junk-git/.git/config", "[core]\n");

    // 2. node_modules 缓存目录。
    write_skill(root, "junk-node-modules", "Clean body.");
    write_file(
        root,
        "junk-node-modules/node_modules/pkg/index.js",
        "module.exports = 1;\n",
    );

    // 3. 编译产物 target 目录。
    write_skill(root, "junk-target", "Clean body.");
    write_file(root, "junk-target/target/debug/bin", "binary");

    // 4. 编译缓存文件（.pyc）。
    write_skill(root, "junk-pyc", "Clean body.");
    write_file(root, "junk-pyc/scripts/tool.pyc", "bytecode");

    // 5. 失效链接。
    write_skill(
        root,
        "broken-link",
        "Read [the guide](docs/missing.md) first.",
    );

    // 6. 没有被引用的 references/ 文件。
    write_skill(root, "unused-reference", "Clean body.");
    write_file(root, "unused-reference/references/unused.md", "# Unused\n");

    // 7. 没有被引用的根目录 Markdown。
    write_skill(root, "unused-root-md", "Clean body.");
    write_file(root, "unused-root-md/notes.md", "# Notes\n");

    // 8. 两份内容完全相同的大素材。
    write_skill(root, "duplicate-asset", "Clean body.");
    let payload = vec![b'z'; 40 * 1024];
    write_file(root, "duplicate-asset/assets/a.bin", &payload);
    write_file(root, "duplicate-asset/assets/b.bin", &payload);

    // 9. 正文过长。
    write_skill(root, "long-body", &"x".repeat(8_500));

    // 10. reference/ 与 references/ 重复目录。
    write_skill(
        root,
        "duplicate-dir",
        "Read [a](reference/a.md) and [b](references/b.md).",
    );
    write_file(root, "duplicate-dir/reference/a.md", "# A\n");
    write_file(root, "duplicate-dir/references/b.md", "# B\n");

    // 干净技能：链接指向存在的参考文件，没有多余目录或素材。
    write_skill(
        root,
        "clean-skill",
        "Read [the guide](references/guide.md).",
    );
    write_file(root, "clean-skill/references/guide.md", "# Guide\n");
}

#[test]
fn reports_all_ten_problem_samples_and_ignores_clean_skill() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    build_fixture(&root);

    let issues = lint_skills_root(&root);
    assert_eq!(issues.len(), 10, "issues: {issues:#?}");
    let expected = [
        ("junk-git", SkillLintIssueKind::JunkEntry),
        ("junk-node-modules", SkillLintIssueKind::JunkEntry),
        ("junk-target", SkillLintIssueKind::JunkEntry),
        ("junk-pyc", SkillLintIssueKind::JunkEntry),
        ("broken-link", SkillLintIssueKind::BrokenLink),
        ("unused-reference", SkillLintIssueKind::UnreferencedFile),
        ("unused-root-md", SkillLintIssueKind::UnreferencedFile),
        ("duplicate-asset", SkillLintIssueKind::DuplicateAsset),
        ("long-body", SkillLintIssueKind::BodyTooLong),
        ("duplicate-dir", SkillLintIssueKind::DuplicateDirectory),
    ];
    for (skill, kind) in expected {
        let matched: Vec<_> = issues.iter().filter(|issue| issue.skill == skill).collect();
        assert_eq!(matched.len(), 1, "skill {skill}: {matched:#?}");
        assert_eq!(matched[0].kind, kind, "skill {skill}: {matched:#?}");
    }
    assert!(
        !issues.iter().any(|issue| issue.skill == "clean-skill"),
        "clean skill must not be reported: {issues:#?}"
    );

    let report = lint_skill_paths(&[root.clone()]);
    assert_eq!(report.skill_count, 11);
    assert_eq!(report.issues.len(), 10);
    assert!(!report.is_clean());
}

#[test]
fn builtin_skills_have_no_lint_issues() {
    let pmp_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/system_prompt/pmp");
    let issues = lint_skills_root(&pmp_root);
    assert!(issues.is_empty(), "builtin issues: {issues:#?}");
    let report = lint_skill_paths(&[pmp_root]);
    assert_eq!(report.skill_count, 9);
    assert!(report.is_clean(), "{report:#?}");
}

#[test]
fn lint_skill_path_accepts_skill_file_directory_and_ignores_non_skills() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    build_fixture(&root);

    let single_file = root.join("broken-link/SKILL.md");
    let from_file = lint_skill_path(&single_file);
    assert_eq!(from_file.len(), 1);
    assert_eq!(from_file[0].kind, SkillLintIssueKind::BrokenLink);

    let from_dir = lint_skill_path(&root.join("unused-reference"));
    assert_eq!(from_dir.len(), 1);
    assert_eq!(from_dir[0].kind, SkillLintIssueKind::UnreferencedFile);

    let empty = temp.path().join("not-a-skill");
    std::fs::create_dir_all(&empty).unwrap();
    write_file(&empty, "readme.md", "nothing here");
    assert!(lint_skill_path(&empty).is_empty());
    assert!(lint_skill_path(&empty.join("readme.md")).is_empty());
    assert!(lint_skill_path(&temp.path().join("missing")).is_empty());

    // 同一技能目录重复传入只统计一次。
    let report = lint_skill_paths(&[
        root.clone(),
        root.join("broken-link"),
        root.join("broken-link/SKILL.md"),
    ]);
    assert_eq!(report.skill_count, 11);
    assert_eq!(report.issues.len(), 10);
}

#[test]
fn options_control_body_length_and_duplicate_thresholds() {
    let temp = tempfile::tempdir().unwrap();
    let skill_dir = temp.path().join("tiny");
    write_skill(
        temp.path(),
        "tiny",
        "This body is definitely longer than ten characters.",
    );
    let payload = b"0123456789abcdef";
    write_file(&skill_dir, "assets/a.bin", payload);
    write_file(&skill_dir, "assets/b.bin", payload);

    let options = SkillLintOptions {
        max_body_chars: 10,
        duplicate_min_bytes: 8,
    };
    let issues = lint_skill_dir_with_options(&skill_dir, &options);
    let kinds: Vec<_> = issues.iter().map(|issue| issue.kind).collect();
    assert!(
        kinds.contains(&SkillLintIssueKind::BodyTooLong),
        "{issues:#?}"
    );
    assert!(
        kinds.contains(&SkillLintIssueKind::DuplicateAsset),
        "{issues:#?}"
    );

    let lenient = SkillLintOptions {
        max_body_chars: 8_000,
        duplicate_min_bytes: 32 * 1024,
    };
    assert!(lint_skill_dir_with_options(&skill_dir, &lenient).is_empty());
}
