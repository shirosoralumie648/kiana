use super::*;
use std::fs;

fn pair(root: &Path) -> [CopyInfo; 2] {
    ["project", "package"].map(|s| {
        let path = root.join(s).join("SKILL.md");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "baseline\n").unwrap();
        CopyInfo {
            name: "monthly".into(),
            path,
            source: s.into(),
        }
    })
}

#[test]
fn independent_copies_need_a_confirmed_common_reference() {
    let dir = tempfile::tempdir().unwrap();
    let files = pair(dir.path());
    let (text, none) = compare(files.clone(), &|_| true, None, false).unwrap();
    assert!(
        text.contains("内容相同") && text.contains("复制关系与 Git 谱系未知") && none.is_none()
    );
    let (_, baseline) = compare(files.clone(), &|_| true, None, true).unwrap();
    for i in [0, 1] {
        fs::write(&files[i].path, format!("update {i}\n")).unwrap();
        let (result, _) = compare(files.clone(), &|_| true, baseline.as_ref(), false).unwrap();
        assert!(result.contains("相对已确认") && result.contains("update 0"));
        assert!(result.contains(if i == 0 {
            "乙侧 · 内容相同"
        } else {
            "乙侧 · 内容不同"
        }));
    }
    assert!(compare(files.clone(), &|_| true, None, true).is_err());
    let mut other = files.clone();
    other[1].source = "unlocked-package".into();
    assert!(
        compare(other, &|_| true, baseline.as_ref(), false)
            .unwrap()
            .0
            .contains("没有匹配")
    );
    assert!(compare(files.clone(), &|p| p != files[1].path, None, false).is_err());
}

#[test]
fn dirty_checkout_is_left_byte_for_byte_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let files = pair(dir.path());
    let cwd = files[1].path.parent().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(cwd)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
        out.stdout
    };
    git(&["init", "-q"]);
    git(&["add", "SKILL.md"]);
    git(&["commit", "-qm", "first"]);
    let first = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--amend", "-qm", "rewritten"]);
    assert_ne!(first, git(&["rev-parse", "HEAD"]));
    fs::write(&files[1].path, "local edits").unwrap();
    let status = git(&["status", "--porcelain"]);
    let bytes = fs::read(&files[1].path).unwrap();
    let result = compare(files.clone(), &|_| true, None, false).unwrap().0;
    assert!(result.contains("local edits") && result.contains("没有匹配"));
    assert!(result.contains("谱系未知"));
    assert_eq!(status, git(&["status", "--porcelain"]));
    assert_eq!(bytes, fs::read(&files[1].path).unwrap());
}

#[cfg(unix)]
#[test]
fn aliases_are_not_independent_files() {
    let dir = tempfile::tempdir().unwrap();
    let files = pair(dir.path());
    for hard in [false, true] {
        fs::remove_file(&files[1].path).unwrap();
        if hard {
            fs::hard_link(&files[0].path, &files[1].path).unwrap()
        } else {
            std::os::unix::fs::symlink(&files[0].path, &files[1].path).unwrap()
        }
        let (s, base) = compare(files.clone(), &|_| true, None, true).unwrap();
        assert!(s.contains("同一文件") && base.is_none());
    }
}

#[test]
fn compare_preserves_endings_and_escapes_terminal_controls() {
    let delta = show_delta("line\r\n", "line\n");
    assert!(delta.contains(r"line\r\n") && delta.contains(r"line\n"));
    let delta = show_delta("line\n", "line");
    assert!(delta.contains(r"line\n") && delta.contains("\"line\""));
    let delta = show_delta("line\x1b[31m", "line");
    assert!(!delta.contains('\x1b'));
}
