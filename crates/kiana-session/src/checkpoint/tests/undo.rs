use std::collections::BTreeMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use crate::checkpoint::{
    AgentWriteLedger, CheckpointManager, CheckpointOptions, TakeOutcome, apply_restore_undo,
};
use crate::provenance::FileChangeKind;

struct Fixture {
    state: tempfile::TempDir,
    work: tempfile::TempDir,
    manager: CheckpointManager,
    workdir: std::path::PathBuf,
}

fn run_git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn fixture(mode: u8) -> Fixture {
    let state = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let workdir = work.path().to_path_buf();
    if mode == 0 {
        run_git(&workdir, &["init", "-q"]);
    } else if mode == 1 {
        run_git(&workdir, &["init", "-q"]);
        fs::write(workdir.join("README.md"), "hello\n").unwrap();
        run_git(&workdir, &["add", "README.md"]);
        run_git(&workdir, &["commit", "-qm", "init"]);
    }
    fs::write(workdir.join(".gitignore"), ".env\n").unwrap();
    fs::write(workdir.join("check.py"), "print('ok')\n").unwrap();
    fs::write(workdir.join(".env"), "SECRET=1\n").unwrap();
    fs::create_dir_all(workdir.join("src")).unwrap();
    fs::write(workdir.join("src/a.py"), "a=1\n").unwrap();
    fs::write(workdir.join("src/b.py"), "b=2\n").unwrap();
    let manager = CheckpointManager::new(state.path().join("state"), CheckpointOptions::default());
    Fixture {
        state,
        work,
        manager,
        workdir,
    }
}

impl Fixture {
    fn snapshot(&self) -> String {
        match self.manager.take(&self.workdir, "test", true).unwrap() {
            TakeOutcome::Created(m) | TakeOutcome::Unchanged(m) => m.commit,
            TakeOutcome::Skipped(s) => panic!("skipped: {s:?}"),
        }
    }

    fn tree(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        fn walk(root: &Path, dir: &Path, map: &mut BTreeMap<String, String>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                let p = entry.path();
                if p.file_name().and_then(|s| s.to_str()) == Some(".git") {
                    continue;
                }
                if p.is_dir() {
                    walk(root, &p, map);
                } else {
                    let rel = p
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    map.insert(rel, fs::read_to_string(&p).unwrap());
                }
            }
        }
        walk(&self.workdir, &self.workdir, &mut map);
        map
    }

    fn ledger(&self) -> AgentWriteLedger {
        self.manager.ledger(&self.workdir).unwrap()
    }
}

fn observe(ledger: &mut AgentWriteLedger, items: &[(FileChangeKind, &str, Option<&str>)]) {
    let list: Vec<_> = items
        .iter()
        .map(|(k, p, s)| (*k, (*p).to_string(), s.map(str::to_string)))
        .collect();
    ledger.record_observed_changes(&list).unwrap();
}

#[test]
fn issue_472_table_restores_identical_files_across_git_modes_and_ledger_levels() {
    for mode in 0..3 {
        for record in [true, false] {
            for apply in 0..4 {
                let sub = fixture(mode);
                let base_tree = sub.tree();
                let base_commit = sub.snapshot();
                let mut ledger = sub.ledger();
                match apply {
                    0 => {
                        fs::rename(sub.workdir.join("check.py"), sub.workdir.join("renamed.py"))
                            .unwrap();
                        if record {
                            let sha = sha_of(&sub.workdir.join("renamed.py"));
                            observe(
                                &mut ledger,
                                &[
                                    (FileChangeKind::Delete, "check.py", Some(&sha)),
                                    (FileChangeKind::Create, "renamed.py", None),
                                ],
                            );
                        }
                    }
                    1 => {
                        if mode == 2 {
                            fs::rename(
                                sub.workdir.join("check.py"),
                                sub.workdir.join("renamed.py"),
                            )
                            .unwrap();
                        } else {
                            // git mv 只认已经加进索引的文件。
                            run_git(&sub.workdir, &["add", "check.py"]);
                            run_git(&sub.workdir, &["mv", "check.py", "renamed.py"]);
                        }
                        if record {
                            let sha = sha_of(&sub.workdir.join("renamed.py"));
                            observe(
                                &mut ledger,
                                &[
                                    (FileChangeKind::Delete, "check.py", Some(&sha)),
                                    (FileChangeKind::Create, "renamed.py", None),
                                ],
                            );
                        }
                    }
                    2 => {
                        fs::create_dir_all(sub.workdir.join("lib")).unwrap();
                        fs::rename(sub.workdir.join("src"), sub.workdir.join("lib/src")).unwrap();
                        if record {
                            let sha_a = sha_of(&sub.workdir.join("lib/src/a.py"));
                            let sha_b = sha_of(&sub.workdir.join("lib/src/b.py"));
                            observe(
                                &mut ledger,
                                &[
                                    (FileChangeKind::Delete, "src/a.py", Some(&sha_a)),
                                    (FileChangeKind::Delete, "src/b.py", Some(&sha_b)),
                                    (FileChangeKind::Create, "lib/src/a.py", None),
                                    (FileChangeKind::Create, "lib/src/b.py", None),
                                ],
                            );
                        }
                    }
                    _ => {
                        fs::remove_file(sub.workdir.join("check.py")).unwrap();
                        if record {
                            observe(&mut ledger, &[(FileChangeKind::Delete, "check.py", None)]);
                        }
                    }
                }
                let report = sub
                    .manager
                    .restore(&sub.workdir, Some(&base_commit), &ledger)
                    .unwrap();
                let case = format!("apply={apply} record={record} mode={mode}");
                if apply == 3 && !record {
                    // 没有记录就分不清是谁删的：不擅自放回去，但要说出文件名。
                    let skipped: Vec<_> = report
                        .skipped_details
                        .iter()
                        .map(|d| d.path.as_str())
                        .collect();
                    assert_eq!(skipped, ["check.py"], "{case}");
                    assert!(!sub.workdir.join("check.py").exists(), "{case}");
                    continue;
                }
                assert!(
                    report.skipped_details.is_empty(),
                    "{case}: unexpected skips: {:?}",
                    report.skipped_details
                );
                assert_eq!(sub.tree(), base_tree, "{case}");
            }
        }
    }
}

fn sha_of(path: &Path) -> String {
    crate::subagent::result::sha256_hex(&fs::read(path).unwrap())
}

#[test]
fn untracked_rename_and_edited_rename_keep_user_content_with_reasons() {
    // Untracked rename `mv untracked.txt notes2.txt`.
    for record in [true, false] {
        let fx = fixture(1);
        fs::write(fx.workdir.join("untracked.txt"), "draft\n").unwrap();
        let before = fx.tree();
        let commit = fx.snapshot();
        fs::rename(
            fx.workdir.join("untracked.txt"),
            fx.workdir.join("notes2.txt"),
        )
        .unwrap();
        let mut ledger = fx.ledger();
        if record {
            let sha = sha_of(&fx.workdir.join("notes2.txt"));
            observe(
                &mut ledger,
                &[
                    (FileChangeKind::Delete, "untracked.txt", Some(&sha)),
                    (FileChangeKind::Create, "notes2.txt", None),
                ],
            );
        }
        let report = fx
            .manager
            .restore(&fx.workdir, Some(&commit), &ledger)
            .unwrap();
        assert!(
            report.skipped_details.is_empty(),
            "{:?}",
            report.skipped_details
        );
        assert_eq!(fx.tree(), before);
    }

    // Rename followed by user edit on destination: neither end moves, reason shown.
    for record in [true, false] {
        let fx = fixture(1);
        let commit = fx.snapshot();
        fs::rename(fx.workdir.join("check.py"), fx.workdir.join("renamed.py")).unwrap();
        let mut ledger = fx.ledger();
        if record {
            let sha = sha_of(&fx.workdir.join("renamed.py"));
            observe(
                &mut ledger,
                &[
                    (FileChangeKind::Delete, "check.py", Some(&sha)),
                    (FileChangeKind::Create, "renamed.py", None),
                ],
            );
        }
        fs::write(fx.workdir.join("renamed.py"), "user edits\n").unwrap();
        let report = fx
            .manager
            .restore(&fx.workdir, Some(&commit), &ledger)
            .unwrap();
        assert_eq!(
            fs::read_to_string(fx.workdir.join("renamed.py")).unwrap(),
            "user edits\n"
        );
        assert!(!fx.workdir.join("check.py").exists());
        assert!(
            report
                .skipped_details
                .iter()
                .any(|d| d.path == "renamed.py" && !d.reason.is_empty())
        );
        assert!(
            report
                .skipped_details
                .iter()
                .any(|d| d.path == "check.py" && d.reason.contains("两端"))
        );
    }
}

#[test]
fn ignored_env_reports_missing_snapshot_and_restore_can_be_undone() {
    for mode in 0..3 {
        let fx = fixture(mode);
        let commit = fx.snapshot();
        fs::write(fx.workdir.join(".env"), "SECRET=2\n").unwrap();
        let mut ledger = fx.ledger();
        ledger
            .record_agent_write_file(fx.workdir.join(".env"))
            .unwrap();
        fs::remove_file(fx.workdir.join("check.py")).unwrap();
        observe(&mut ledger, &[(FileChangeKind::Delete, "check.py", None)]);
        ledger.save().unwrap();

        // Persisted ledger reload keeps entries and pairings.
        let reloaded = fx.ledger();
        let preview = fx
            .manager
            .preview_restore(&fx.workdir, &commit, &reloaded)
            .unwrap();
        assert!(preview.skipped_no_ledger.contains(&".env".to_string()));
        assert!(
            preview
                .skipped_details
                .iter()
                .any(|d| d.path == ".env" && d.reason.contains("被 Git 忽略，没有快照"))
        );
        assert_eq!(preview.affected_files, vec!["check.py".to_string()]);

        let report = fx
            .manager
            .restore(&fx.workdir, Some(&commit), &reloaded)
            .unwrap();
        assert_eq!(
            fs::read_to_string(fx.workdir.join("check.py")).unwrap(),
            "print('ok')\n"
        );
        assert_eq!(
            fs::read_to_string(fx.workdir.join(".env")).unwrap(),
            "SECRET=2\n"
        );

        // Undo the undo: check.py removed again (its pre-restore state).
        let mut undo_files = report.into_undo_files();
        apply_restore_undo(&fx.workdir, &mut undo_files).unwrap();
        assert!(!fx.workdir.join("check.py").exists());

        // A user edit after restore blocks undo instead of overwriting it.
        fs::write(fx.workdir.join(".env"), "USER\n").unwrap();
    }
}

#[test]
fn apply_restore_undo_refuses_overwriting_post_restore_edits() {
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::remove_file(fx.workdir.join("check.py")).unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Delete, "check.py", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    let mut undo_files = report.into_undo_files();
    fs::write(fx.workdir.join("check.py"), "changed after restore\n").unwrap();
    assert!(apply_restore_undo(&fx.workdir, &mut undo_files).is_err());
    assert_eq!(
        fs::read_to_string(fx.workdir.join("check.py")).unwrap(),
        "changed after restore\n"
    );
}

#[test]
fn unledgered_rename_does_not_pair_edited_snapshot_file() {
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::remove_file(fx.workdir.join("check.py")).unwrap();
    fs::write(fx.workdir.join("src/a.py"), "print('ok')\n").unwrap();
    let ledger = fx.ledger();
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    assert!(
        report.restored.is_empty(),
        "restored: {:?}",
        report.restored
    );
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/a.py")).unwrap(),
        "print('ok')\n"
    );
    assert!(!fx.workdir.join("check.py").exists());
    assert!(
        report
            .skipped_details
            .iter()
            .any(|d| d.path == "check.py" && d.reason.contains("两端"))
    );
    assert!(
        report
            .skipped_details
            .iter()
            .any(|d| d.path == "src/a.py" && d.reason.contains("保留现状"))
    );
}

#[test]
fn apply_restore_undo_keeps_finished_files_when_a_later_file_fails() {
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::write(fx.workdir.join("src/a.py"), "agent edit\n").unwrap();
    fs::remove_file(fx.workdir.join("check.py")).unwrap();
    let mut ledger = fx.ledger();
    observe(
        &mut ledger,
        &[
            (FileChangeKind::Modify, "src/a.py", None),
            (FileChangeKind::Delete, "check.py", None),
        ],
    );
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    assert_eq!(
        report.restored,
        vec!["check.py".to_string(), "src/a.py".to_string()]
    );
    let mut undo_files = report.into_undo_files();
    let paths: Vec<&str> = undo_files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, vec!["check.py", "src/a.py"]);

    // A directory where the temp file must go makes the second undo fail.
    let blocker = fx
        .workdir
        .canonicalize()
        .unwrap()
        .join("src")
        .join(format!("a.py.kiana-tmp.{}", std::process::id()));
    fs::create_dir(&blocker).unwrap();
    let error = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap_err();
    assert!(error.to_string().contains("io error"), "{error}");
    assert!(!fx.workdir.join("check.py").exists());
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/a.py")).unwrap(),
        "a=1\n"
    );
    assert_eq!(undo_files.len(), 1);
    assert_eq!(undo_files[0].path, "src/a.py");

    // Once the obstacle is gone, retrying only undoes the remaining file.
    fs::remove_dir(&blocker).unwrap();
    let restored = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap();
    assert_eq!(restored, vec!["src/a.py".to_string()]);
    assert!(undo_files.is_empty());
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/a.py")).unwrap(),
        "agent edit\n"
    );
    assert!(!fx.workdir.join("check.py").exists());
}

#[cfg(unix)]
#[test]
fn apply_restore_undo_refuses_symlink_target() {
    // Undo that would delete a restored file.
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::remove_file(fx.workdir.join("check.py")).unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Delete, "check.py", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    let mut undo_files = report.into_undo_files();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("check.py"), "print('ok')\n").unwrap();
    fs::remove_file(fx.workdir.join("check.py")).unwrap();
    symlink(outside.path().join("check.py"), fx.workdir.join("check.py")).unwrap();
    let error = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap_err();
    assert!(error.to_string().contains("symbolic link"), "{error}");
    assert!(
        fs::symlink_metadata(fx.workdir.join("check.py"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("check.py")).unwrap(),
        "print('ok')\n"
    );
    assert_eq!(undo_files.len(), 1);

    // Undo that would write back pre-restore bytes.
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::write(fx.workdir.join("src/a.py"), "agent edit\n").unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Modify, "src/a.py", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    let mut undo_files = report.into_undo_files();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("a.py"), "a=1\n").unwrap();
    fs::remove_file(fx.workdir.join("src/a.py")).unwrap();
    symlink(outside.path().join("a.py"), fx.workdir.join("src/a.py")).unwrap();
    let error = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap_err();
    assert!(error.to_string().contains("symbolic link"), "{error}");
    assert!(
        fs::symlink_metadata(fx.workdir.join("src/a.py"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("a.py")).unwrap(),
        "a=1\n"
    );
    assert_eq!(undo_files.len(), 1);
}

#[cfg(unix)]
#[test]
fn apply_restore_undo_refuses_symlink_parent_directory() {
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::write(fx.workdir.join("src/a.py"), "agent edit\n").unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Modify, "src/a.py", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    let mut undo_files = report.into_undo_files();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("a.py"), "a=1\n").unwrap();
    fs::remove_dir_all(fx.workdir.join("src")).unwrap();
    symlink(outside.path(), fx.workdir.join("src")).unwrap();
    let error = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap_err();
    assert!(error.to_string().contains("symbolic link"), "{error}");
    assert!(
        fs::symlink_metadata(fx.workdir.join("src"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(outside.path().join("a.py")).unwrap(),
        "a=1\n"
    );
    let temp = format!("a.py.kiana-tmp.{}", std::process::id());
    assert!(!outside.path().join(temp).exists());
    assert_eq!(undo_files.len(), 1);
}

#[cfg(unix)]
#[test]
fn apply_restore_undo_refuses_symlink_parent_when_recreating_file() {
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::write(fx.workdir.join("src/new.py"), "new\n").unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Create, "src/new.py", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    assert_eq!(report.restored, vec!["src/new.py".to_string()]);
    assert!(!fx.workdir.join("src/new.py").exists());
    let mut undo_files = report.into_undo_files();
    let outside = tempfile::tempdir().unwrap();
    fs::remove_dir_all(fx.workdir.join("src")).unwrap();
    symlink(outside.path(), fx.workdir.join("src")).unwrap();
    let error = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap_err();
    assert!(error.to_string().contains("symbolic link"), "{error}");
    assert!(!outside.path().join("new.py").exists());
    assert!(
        fs::symlink_metadata(fx.workdir.join("src"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(undo_files.len(), 1);
}
