use super::*;
use std::fs;
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn fixture(root: &Path) -> String {
    git(root, &["init", "-q"]);
    fs::write(
        root.join("旧 名.py"),
        "def parse(data):\n    return data.get('legacy', data['new'])\n",
    )
    .unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "initial support"]);
    git(root, &["mv", "旧 名.py", "parse.py"]);
    git(root, &["commit", "-qm", "tracked move"]);
    fs::write(
        root.join("parse.py"),
        "def parse(data):\n    return data['new']\n",
    )
    .unwrap();
    git(root, &["commit", "-qam", "drop fallback"]);
    let deleted = git(root, &["rev-parse", "HEAD"]);
    git(root, &["revert", "--no-edit", "HEAD"]);
    fs::create_dir(root.join("other")).unwrap();
    fs::write(root.join("other/parse.py"), "legacy").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "unrelated name"]);
    deleted
}

#[tokio::test]
async fn quotes_verified_chain_without_mutation_or_same_name_leakage() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let deleted = fixture(&root);
    fs::write(root.join("parse.py"), "# local work in progress").unwrap();
    let dirty = git(&root, &["status", "--porcelain"]);
    let report = report(&root, "parse.py", "legacy", |_| true).await.unwrap();
    assert!(
        report.contains(&format!("撤销 {deleted}")) && report.contains("撤销记录的明确引用"),
        "{report}"
    );
    assert!(report.contains("旧 名.py") && report.contains("可追溯改名"));
    assert_eq!(report.matches("标题原文").count(), 3);
    assert!(!report.contains("unrelated name") && !report.contains("initial support"));
    assert_eq!(dirty, git(&root, &["status", "--porcelain"]));
    assert!(report.len() <= LIMIT);
}

#[tokio::test]
async fn stops_before_disallowed_rename_and_marks_shallow_history_unknown() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fixture(&root);
    assert!(
        report(&root, "../parse.py", "legacy", |_| true)
            .await
            .is_err()
    );
    assert!(
        report(&root, "parse.py", "legacy", |_| false)
            .await
            .is_err()
    );
    let limited = report(&root, "parse.py", "legacy", |p| !p.ends_with("旧 名.py"))
        .await
        .unwrap();
    assert!(!limited.contains("旧 名.py") && !limited.contains("tracked move"));
    assert!(limited.contains("停止追溯"));
    let commit = git(&root, &["rev-parse", "HEAD"]);
    fs::write(root.join(".git/shallow"), format!("{commit}\n")).unwrap();
    let shallow = report(&root, "parse.py", "legacy", |_| true).await.unwrap();
    assert!(shallow.contains("浅克隆") && shallow.contains("未知"));
    assert!(!shallow.contains("drop fallback"));
}

#[test]
fn path_reuse_stops_at_first_unrelated_add() {
    let hash = "f".repeat(40);
    let text = format!("{hash}\0new file\0\0\nA\0a\0{hash}\0old name\0\0\nM\0a\0");
    assert_eq!(parse(&text, "a").unwrap().len(), 1);
    assert!(parse(&text, "b").is_err());
}
