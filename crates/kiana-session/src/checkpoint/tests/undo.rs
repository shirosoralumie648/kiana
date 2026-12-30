use std::collections::BTreeMap;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use crate::checkpoint::undo::apply_restore_undo_report_with_sync;
use crate::checkpoint::{
    AgentWriteLedger, CheckpointError, CheckpointManager, CheckpointOptions, CheckpointOutcome,
    TakeOutcome, apply_restore_undo,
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
        match self
            .manager
            .take(&self.workdir.canonicalize().unwrap(), "test", true)
            .unwrap()
        {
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

#[test]
fn public_checkpoint_can_be_previewed_using_original_path() {
    let fx = fixture(1);
    let before = fx.tree();
    let commit = match fx.manager.ensure_checkpoint(&fx.workdir, "test").unwrap() {
        CheckpointOutcome::Created(meta) | CheckpointOutcome::Unchanged(meta) => meta.commit,
        outcome => panic!("unexpected checkpoint outcome: {outcome:?}"),
    };
    let preview = fx
        .manager
        .preview_restore(&fx.workdir, &commit, &fx.ledger())
        .unwrap();
    assert!(preview.affected_files.is_empty());
    assert_eq!(fx.tree(), before);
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
                let changed_tree = sub.tree();
                let report = sub
                    .manager
                    .restore(&sub.workdir, Some(&base_commit), &ledger)
                    .unwrap();
                let case = format!("apply={apply} record={record} mode={mode}");
                if !record {
                    // 没有记录时不能凭相同内容认定是谁改名或删除。
                    let skipped: Vec<_> = report
                        .skipped_details
                        .iter()
                        .map(|d| d.path.as_str())
                        .collect();
                    let expected = match apply {
                        0 | 1 => vec!["check.py", "renamed.py"],
                        2 => vec!["lib/src/a.py", "lib/src/b.py", "src/a.py", "src/b.py"],
                        _ => vec!["check.py"],
                    };
                    assert_eq!(skipped, expected, "{case}");
                    assert!(
                        report.skipped_details.iter().all(|d| !d.reason.is_empty()),
                        "{case}"
                    );
                    assert!(report.restored.is_empty(), "{case}");
                    assert_eq!(sub.tree(), changed_tree, "{case}");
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

#[test]
fn preview_preserves_unrecorded_renames_and_keeps_recorded_changes() {
    for scenario in 0..4 {
        let fx = fixture(1);
        fs::write(fx.workdir.join("draft.txt"), "same\n").unwrap();
        if scenario == 2 {
            fs::write(fx.workdir.join("draft2.txt"), "same\n").unwrap();
        }
        let commit = match fx.manager.ensure_checkpoint(&fx.workdir, "test").unwrap() {
            CheckpointOutcome::Created(meta) | CheckpointOutcome::Unchanged(meta) => meta.commit,
            outcome => panic!("unexpected checkpoint outcome: {outcome:?}"),
        };
        fs::write(fx.workdir.join("check.py"), "agent change\n").unwrap();
        fs::rename(fx.workdir.join("draft.txt"), fx.workdir.join("notes.txt")).unwrap();
        if scenario == 2 {
            fs::rename(fx.workdir.join("draft2.txt"), fx.workdir.join("notes2.txt")).unwrap();
        }
        let mut ledger = fx.ledger();
        observe(&mut ledger, &[(FileChangeKind::Modify, "check.py", None)]);
        if scenario == 0 {
            let sha = sha_of(&fx.workdir.join("notes.txt"));
            observe(
                &mut ledger,
                &[
                    (FileChangeKind::Delete, "draft.txt", Some(&sha)),
                    (FileChangeKind::Create, "notes.txt", None),
                ],
            );
        }
        if scenario == 3 {
            fs::write(fx.workdir.join("notes.txt"), "user edit\n").unwrap();
        }
        let before = fx.tree();
        let preview = fx
            .manager
            .preview_restore(&fx.workdir, &commit, &ledger)
            .unwrap();
        assert!(
            preview.affected_files.contains(&"check.py".to_string()),
            "scenario={scenario}"
        );
        for path in ["draft.txt", "notes.txt"] {
            if scenario == 0 {
                assert!(
                    preview.affected_files.contains(&path.to_string()),
                    "scenario={scenario} path={path}"
                );
            } else {
                assert!(
                    !preview.affected_files.contains(&path.to_string()),
                    "scenario={scenario} path={path}"
                );
                assert!(
                    preview.skipped_no_ledger.contains(&path.to_string()),
                    "scenario={scenario} path={path}"
                );
            }
        }
        if scenario == 2 {
            for path in ["draft2.txt", "notes2.txt"] {
                assert!(preview.skipped_no_ledger.contains(&path.to_string()));
                assert!(!preview.affected_files.contains(&path.to_string()));
            }
        }
        assert_eq!(fx.tree(), before, "scenario={scenario}");
    }
}

#[test]
fn incomplete_move_record_keeps_both_ends_on_restore() {
    for recorded_source in [false, true] {
        let fx = fixture(1);
        fs::write(fx.workdir.join("draft.txt"), "draft\n").unwrap();
        let commit = fx.snapshot();
        fs::rename(fx.workdir.join("draft.txt"), fx.workdir.join("notes.txt")).unwrap();
        let mut ledger = fx.ledger();
        if recorded_source {
            observe(&mut ledger, &[(FileChangeKind::Delete, "draft.txt", None)]);
        } else {
            observe(&mut ledger, &[(FileChangeKind::Create, "notes.txt", None)]);
        }
        let before = fx.tree();
        let preview = fx
            .manager
            .preview_restore(&fx.workdir, &commit, &ledger)
            .unwrap();
        assert!(
            preview.affected_files.is_empty(),
            "recorded_source={recorded_source}"
        );
        let report = fx
            .manager
            .restore(&fx.workdir, Some(&commit), &ledger)
            .unwrap();
        assert!(
            report.restored.is_empty(),
            "recorded_source={recorded_source}"
        );
        assert!(report.into_undo_files().is_empty());
        assert_eq!(fx.tree(), before, "recorded_source={recorded_source}");
    }
}

#[test]
fn restore_and_redo_keep_unrecorded_renames_and_replay_recorded_changes() {
    for recorded_move in [false, true] {
        let fx = fixture(1);
        fs::write(fx.workdir.join("draft.txt"), "draft\n").unwrap();
        let initial = fx.tree();
        let commit = fx.snapshot();
        fs::write(fx.workdir.join("check.py"), "agent change\n").unwrap();
        fs::rename(fx.workdir.join("draft.txt"), fx.workdir.join("notes.txt")).unwrap();
        let mut ledger = fx.ledger();
        observe(&mut ledger, &[(FileChangeKind::Modify, "check.py", None)]);
        if recorded_move {
            let sha = sha_of(&fx.workdir.join("notes.txt"));
            observe(
                &mut ledger,
                &[
                    (FileChangeKind::Delete, "draft.txt", Some(&sha)),
                    (FileChangeKind::Create, "notes.txt", None),
                ],
            );
        }
        let before_restore = fx.tree();
        let report = fx
            .manager
            .restore(&fx.workdir, Some(&commit), &ledger)
            .unwrap();
        assert!(report.restored.contains(&"check.py".to_string()));
        if recorded_move {
            assert_eq!(fx.tree(), initial);
        } else {
            assert!(!fx.workdir.join("draft.txt").exists());
            assert_eq!(
                fs::read_to_string(fx.workdir.join("notes.txt")).unwrap(),
                "draft\n"
            );
            assert!(report.skipped_no_ledger.contains(&"draft.txt".to_string()));
            assert!(report.skipped_no_ledger.contains(&"notes.txt".to_string()));
        }
        let mut undo_files = report.into_undo_files();
        let undone = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap();
        assert!(undone.contains(&"check.py".to_string()));
        assert!(undo_files.is_empty());
        assert_eq!(fx.tree(), before_restore, "recorded_move={recorded_move}");
    }
}

#[test]
fn redo_failed_move_destination_write_keeps_source_and_can_retry() {
    for (source, dest) in [("a.txt", "z.txt"), ("z.txt", "a.txt")] {
        let fx = fixture(1);
        fs::write(fx.workdir.join(source), "draft\n").unwrap();
        let commit = fx.snapshot();
        fs::rename(fx.workdir.join(source), fx.workdir.join(dest)).unwrap();
        let mut ledger = fx.ledger();
        let sha = sha_of(&fx.workdir.join(dest));
        observe(
            &mut ledger,
            &[
                (FileChangeKind::Delete, source, Some(&sha)),
                (FileChangeKind::Create, dest, None),
            ],
        );
        let report = fx
            .manager
            .restore(&fx.workdir, Some(&commit), &ledger)
            .unwrap();
        let mut undo_files = report.into_undo_files();
        assert!(
            apply_restore_undo_report_with_sync(&fx.workdir, &mut undo_files, |_| {
                Err(std::io::Error::other("injected destination sync failure"))
            })
            .is_err()
        );
        assert_eq!(
            fs::read_to_string(fx.workdir.join(source)).unwrap(),
            "draft\n"
        );
        assert!(!fx.workdir.join(dest).exists());
        assert_eq!(undo_files.len(), 2);
        apply_restore_undo(&fx.workdir, &mut undo_files).unwrap();
        assert!(!fx.workdir.join(source).exists());
        assert_eq!(
            fs::read_to_string(fx.workdir.join(dest)).unwrap(),
            "draft\n"
        );
        assert!(undo_files.is_empty());
    }
}

#[test]
fn restore_failed_move_source_write_keeps_destination() {
    for (source, dest) in [("a.txt", "z.txt"), ("z.txt", "a.txt")] {
        let fx = fixture(1);
        fs::write(fx.workdir.join(source), "draft\n").unwrap();
        let commit = fx.snapshot();
        fs::rename(fx.workdir.join(source), fx.workdir.join(dest)).unwrap();
        let before = fx.tree();
        let mut ledger = fx.ledger();
        let sha = sha_of(&fx.workdir.join(dest));
        observe(
            &mut ledger,
            &[
                (FileChangeKind::Delete, source, Some(&sha)),
                (FileChangeKind::Create, dest, None),
            ],
        );
        assert!(
            fx.manager
                .restore_inner_with_sync(&fx.workdir, Some(&commit), &ledger, false, |_| {
                    Err(std::io::Error::other("injected source sync failure"))
                })
                .is_err()
        );
        assert_eq!(fx.tree(), before, "source={source} dest={dest}");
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
        if record {
            assert!(
                report.skipped_details.is_empty(),
                "{:?}",
                report.skipped_details
            );
            assert_eq!(fx.tree(), before);
        } else {
            assert!(report.restored.is_empty());
            assert_eq!(report.skipped_no_ledger, ["notes2.txt", "untracked.txt"]);
            assert!(fx.workdir.join("notes2.txt").exists());
            assert!(!fx.workdir.join("untracked.txt").exists());
        }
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
                .any(|d| d.path == "check.py" && !d.reason.is_empty())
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
            .any(|d| d.path == "check.py" && d.reason.contains("来源未确认"))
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
    fs::write(fx.workdir.join("src/a.py"), "agent edit a\n").unwrap();
    fs::write(fx.workdir.join("src/b.py"), "agent edit b\n").unwrap();
    fs::remove_file(fx.workdir.join("check.py")).unwrap();
    let mut ledger = fx.ledger();
    observe(
        &mut ledger,
        &[
            (FileChangeKind::Modify, "src/a.py", None),
            (FileChangeKind::Modify, "src/b.py", None),
            (FileChangeKind::Delete, "check.py", None),
        ],
    );
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    let mut undo_files = report.into_undo_files();
    let paths: Vec<&str> = undo_files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, vec!["check.py", "src/a.py", "src/b.py"]);

    // #759 writes before deleting: fail the second write after the first succeeds.
    let calls = std::cell::Cell::new(0);
    let error = apply_restore_undo_report_with_sync(&fx.workdir, &mut undo_files, |file| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            Err(std::io::Error::other("injected fsync failure"))
        } else {
            file.sync_all()
        }
    })
    .unwrap_err();
    assert!(error.to_string().contains("io error"), "{error}");
    assert_eq!(calls.get(), 2);
    assert!(fx.workdir.join("check.py").exists());
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/a.py")).unwrap(),
        "agent edit a\n"
    );
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/b.py")).unwrap(),
        "b=2\n"
    );
    let remaining: Vec<&str> = undo_files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(remaining, vec!["src/b.py", "check.py"]);

    let restored = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap();
    assert_eq!(
        restored,
        vec!["src/b.py".to_string(), "check.py".to_string()]
    );
    assert!(undo_files.is_empty());
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/a.py")).unwrap(),
        "agent edit a\n"
    );
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/b.py")).unwrap(),
        "agent edit b\n"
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
    let leftovers: Vec<_> = fs::read_dir(outside.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp."))
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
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

fn assert_no_restore_temps(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        assert!(
            !name.starts_with(".tmp.")
                && !name.starts_with(crate::checkpoint::guarded::STAGE_PREFIX),
            "leftover restore temporary path: {:?}",
            entry.path()
        );
        if entry.file_type().unwrap().is_dir() && name != ".git" {
            assert_no_restore_temps(&entry.path());
        }
    }
}

#[test]
fn restore_one_keeps_original_file_when_fsync_fails() {
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::write(fx.workdir.join("src/a.py"), "agent edit\n").unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Modify, "src/a.py", None)]);
    let error = fx
        .manager
        .restore_inner_with_sync(&fx.workdir, Some(&commit), &ledger, false, |_| {
            Err(std::io::Error::other("injected fsync failure"))
        })
        .unwrap_err();
    match error {
        CheckpointError::RestoreFailed {
            path,
            message,
            rolled_back,
        } => {
            assert_eq!(path, "src/a.py");
            assert!(message.contains("injected fsync failure"), "{message}");
            assert!(rolled_back, "rollback should succeed after restore failure");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/a.py")).unwrap(),
        "agent edit\n"
    );
    assert_no_restore_temps(&fx.workdir);
}

#[test]
fn rollback_keeps_restored_file_when_fsync_fails() {
    let fx = fixture(1);
    let commit = fx.snapshot();
    fs::write(fx.workdir.join("src/a.py"), "agent edit\n").unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Modify, "src/a.py", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    let error = report
        .transaction
        .rollback_with_sync(|_| Err(std::io::Error::other("injected fsync failure")))
        .unwrap_err();
    assert!(
        error.to_string().contains("injected fsync failure"),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/a.py")).unwrap(),
        "a=1\n"
    );
    assert_no_restore_temps(&fx.workdir);
}

#[test]
fn undo_keeps_restored_file_when_fsync_fails() {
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
    let error = apply_restore_undo_report_with_sync(&fx.workdir, &mut undo_files, |_| {
        Err(std::io::Error::other("injected fsync failure"))
    })
    .unwrap_err();
    assert!(
        error.to_string().contains("injected fsync failure"),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(fx.workdir.join("src/a.py")).unwrap(),
        "a=1\n"
    );
    assert_eq!(undo_files.len(), 1);
    assert_eq!(undo_files[0].path, "src/a.py");
    assert_no_restore_temps(&fx.workdir);
}

#[cfg(unix)]
#[test]
fn restore_and_undo_preserve_executable_script() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture(1);
    let script = fx.workdir.join("run.sh");
    fs::write(&script, "#!/bin/sh\necho restored\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let commit = fx.snapshot();
    fs::write(&script, "#!/bin/sh\necho agent\n").unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Modify, "run.sh", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    assert_eq!(report.restored, vec!["run.sh".to_string()]);
    let mode = fs::metadata(&script).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o755, "existing executable bit must be preserved");
    let output = Command::new(&script).output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "restored\n");

    let mut undo_files = report.into_undo_files();
    let restored = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap();
    assert_eq!(restored, vec!["run.sh".to_string()]);
    let mode = fs::metadata(&script).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o755, "undo must keep the previous executable bit");
    assert_eq!(
        fs::read_to_string(&script).unwrap(),
        "#!/bin/sh\necho agent\n"
    );

    // A deleted executable script is recreated with 0755 from the git mode.
    let fx = fixture(1);
    let script = fx.workdir.join("run.sh");
    fs::write(&script, "#!/bin/sh\necho recreated\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let commit = fx.snapshot();
    fs::remove_file(&script).unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Delete, "run.sh", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    assert_eq!(report.restored, vec!["run.sh".to_string()]);
    let mode = fs::metadata(&script).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o755, "new executable script must be created 0755");
    let output = Command::new(&script).output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "recreated\n");
}

#[cfg(unix)]
#[test]
fn restore_keeps_existing_restrictive_mode_and_undo_accepts_it() {
    use std::os::unix::fs::PermissionsExt;

    let fx = fixture(1);
    let file = fx.workdir.join("src/a.py");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    let commit = fx.snapshot();
    fs::write(&file, "agent edit\n").unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Modify, "src/a.py", None)]);
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o7777;
    assert_eq!(
        mode, 0o700,
        "restore must preserve the existing target mode"
    );
    let mut undo_files = report.into_undo_files();
    assert_eq!(undo_files.len(), 1);
    assert_eq!(
        undo_files[0].installed.as_ref().and_then(|rev| rev.mode),
        Some(0o700)
    );
    let restored = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap();
    assert_eq!(restored, vec!["src/a.py".to_string()]);
    assert_eq!(fs::read_to_string(&file).unwrap(), "agent edit\n");
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o700, "undo must keep the previous target mode");
}

fn time_bulk_restore(sync_targets: bool) -> std::time::Duration {
    let fx = fixture(0);
    let bulk = fx.workdir.join("bulk");
    fs::create_dir_all(&bulk).unwrap();
    for index in 0..1000 {
        fs::write(
            bulk.join(format!("file-{index}.txt")),
            format!("old {index}\n"),
        )
        .unwrap();
    }
    let commit = fx.snapshot();
    let mut ledger = fx.ledger();
    let mut observed = Vec::new();
    for index in 0..1000 {
        let relative = format!("bulk/file-{index}.txt");
        fs::write(fx.workdir.join(&relative), format!("new {index}\n")).unwrap();
        observed.push((FileChangeKind::Modify, relative, None));
    }
    let observed_refs: Vec<_> = observed
        .iter()
        .map(|(kind, path, summary)| (*kind, path.as_str(), *summary))
        .collect();
    observe(&mut ledger, &observed_refs);

    let calls = std::cell::Cell::new(0);
    let started = Instant::now();
    let report = if sync_targets {
        fx.manager.restore(&fx.workdir, Some(&commit), &ledger)
    } else {
        // Test-only control. Snapshot, guarded publication and directory sync stay enabled.
        fx.manager
            .restore_inner_with_sync(&fx.workdir, Some(&commit), &ledger, false, |_| {
                calls.set(calls.get() + 1);
                Ok(())
            })
    }
    .unwrap();
    let elapsed = started.elapsed();
    if !sync_targets {
        assert_eq!(calls.get(), 1000);
    }
    assert_eq!(report.restored.len(), 1000);
    for index in 0..1000 {
        assert_eq!(
            fs::read_to_string(bulk.join(format!("file-{index}.txt"))).unwrap(),
            format!("old {index}\n")
        );
    }

    assert_no_restore_temps(&fx.workdir);
    elapsed
}

#[test]
fn restore_1000_files_reports_atomic_and_baseline_timing() {
    let atomic_elapsed = time_bulk_restore(true);
    let control_elapsed = time_bulk_restore(false);

    let baseline = tempfile::tempdir().unwrap();
    let baseline_started = Instant::now();
    for index in 0..1000 {
        let target = baseline.path().join(format!("file-{index}.txt"));
        let temp = baseline.path().join(format!(".file-{index}.tmp"));
        fs::write(&temp, format!("old {index}\n")).unwrap();
        fs::rename(&temp, &target).unwrap();
    }
    let baseline_elapsed = baseline_started.elapsed();
    eprintln!(
        "restore 1000 files: atomic={atomic_elapsed:?}, \
         restore_without_target_sync_not_durable={control_elapsed:?}, \
         raw_write_rename_into_empty_dir={baseline_elapsed:?}"
    );
}

#[cfg(unix)]
#[test]
fn restore_and_undo_follow_symlink_target() {
    let fx = fixture(1);
    let real = fx.workdir.join("real.txt");
    let link = fx.workdir.join("alias.txt");
    fs::write(&real, "before\n").unwrap();
    symlink("real.txt", &link).unwrap();
    let commit = fx.snapshot();

    fs::write(&link, "agent edit\n").unwrap();
    assert_eq!(fs::read_to_string(&real).unwrap(), "agent edit\n");
    let mut ledger = fx.ledger();
    let written = ledger.record_agent_write_file(&link).unwrap();
    assert_eq!(written.as_deref(), Some("real.txt"));
    assert!(ledger.entries().contains_key("real.txt"));
    assert!(!ledger.entries().contains_key("alias.txt"));
    ledger.save().unwrap();

    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    assert!(
        report.restored.contains(&"real.txt".to_string()),
        "restore should restore the symlink target: {:?}",
        report.restored
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), "before\n");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "restore must leave the symlink in place"
    );

    let mut undo_files = report.into_undo_files();
    let restored = apply_restore_undo(&fx.workdir, &mut undo_files).unwrap();
    assert!(
        restored.contains(&"real.txt".to_string()),
        "undo should restore the symlink target: {restored:?}"
    );
    assert_eq!(fs::read_to_string(&real).unwrap(), "agent edit\n");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "undo must leave the symlink in place"
    );
}

fn observed_edit(path: &str, before: &str, after: &str) -> super::super::history::ToolFileChange {
    use super::super::history::{FileRevision, ToolFileChange};
    use crate::subagent::result::sha256_hex;

    let revision = |text: &str| FileRevision {
        sha: sha256_hex(text.as_bytes()),
        text: Some(text.to_owned()),
    };
    ToolFileChange {
        path: path.into(),
        before: Some(revision(before)),
        after: Some(revision(after)),
        peer: None,
        proven: true,
        allow_merge: true,
    }
}

#[test]
fn sequential_branch_restores_reload_evidence_and_preserve_user_content() {
    for mode in 0..3 {
        let fx = fixture(mode);
        let path = "src/a.py";
        let values = ["a=1\n", "a=2\n", "a=3\n", "a=4\n"];
        let mut steps = Vec::new();
        for (index, revisions) in values.windows(2).enumerate() {
            let checkpoint = fx.snapshot();
            fs::write(fx.workdir.join(path), revisions[1]).unwrap();
            let dispatch = format!("dispatch-{index}");
            fx.manager
                .store_tool_history(
                    &fx.workdir,
                    "session",
                    &dispatch,
                    vec![observed_edit(path, revisions[0], revisions[1])],
                )
                .unwrap();
            steps.push((checkpoint, dispatch, revisions[0]));
        }
        let user = "def 我的函数():\n    return 42\n";
        fs::write(fx.workdir.join(path), format!("{}{user}", values[3])).unwrap();
        let reopened = CheckpointManager::new(fx.manager.state_dir(), CheckpointOptions::default());
        for (checkpoint, dispatch, before) in steps.into_iter().rev() {
            let history = reopened
                .load_tool_history(&fx.workdir, "session", &[Some(dispatch)])
                .unwrap();
            let report = reopened
                .restore_branch(&fx.workdir, &checkpoint, &history, false)
                .unwrap();
            assert_eq!(report.restored, [path]);
            assert!(report.skipped_user_edits.is_empty());
            assert_eq!(
                fs::read_to_string(fx.workdir.join(path)).unwrap(),
                format!("{before}{user}")
            );
        }
    }
}

#[test]
fn conflicting_branch_rewind_reports_lines_and_preserves_the_entire_file() {
    let fx = fixture(2);
    let path = "src/a.py";
    let before = "a=1\n# middle\nb=2\n";
    let after = "a=3\n# middle\nb=4\n";
    let user = "a=99\n# middle\nb=4\n";
    let file = fx.workdir.join(path);
    fs::write(&file, before).unwrap();
    let commit = fx.snapshot();
    fs::write(&file, user).unwrap();
    let history = vec![Some(vec![observed_edit(path, before, after)])];
    let report = fx
        .manager
        .restore_branch(&fx.workdir, &commit, &history, false)
        .unwrap();
    assert_eq!(report.skipped_user_edits, [path]);
    assert!(report.restored.is_empty());
    assert!(
        report.skipped_details[0]
            .reason
            .contains("工作区第 1 行冲突")
    );
    assert!(
        report.skipped_details[0]
            .reason
            .contains("第 1 行、第 3 行")
    );
    assert_eq!(fs::read_to_string(file).unwrap(), user);
}

#[test]
fn incomplete_or_ignored_branch_evidence_never_replaces_files() {
    let fx = fixture(2);
    let commit = fx.snapshot();
    let path = "src/a.py";
    fs::write(fx.workdir.join(path), "a=7\n").unwrap();
    fs::write(fx.workdir.join(".env"), "SECRET=2\n").unwrap();
    fx.manager
        .store_tool_history(
            &fx.workdir,
            "session",
            "with-history",
            vec![
                observed_edit(path, "a=1\n", "a=7\n"),
                observed_edit(".env", "SECRET=1\n", "SECRET=2\n"),
            ],
        )
        .unwrap();
    let present = Some("with-history".into());
    let history = fx
        .manager
        .load_tool_history(&fx.workdir, "session", &[present.clone()])
        .unwrap();
    let ignored = history[0]
        .as_ref()
        .unwrap()
        .iter()
        .find(|file| file.path == ".env")
        .unwrap();
    assert!(!ignored.proven);
    assert!(ignored.before.is_none() && ignored.after.is_none());
    let history = fx
        .manager
        .load_tool_history(
            &fx.workdir,
            "session",
            &[present, Some("interrupted".into())],
        )
        .unwrap();
    let report = fx
        .manager
        .restore_branch(&fx.workdir, &commit, &history, false)
        .unwrap();
    assert!(report.restored.is_empty());
    assert_eq!(fs::read_to_string(fx.workdir.join(path)).unwrap(), "a=7\n");
    assert_eq!(
        fs::read_to_string(fx.workdir.join(".env")).unwrap(),
        "SECRET=2\n"
    );
}

#[test]
fn rollback_keeps_a_user_edit_made_while_a_later_replacement_syncs() {
    let fx = fixture(2);
    let commit = fx.snapshot();
    let first = fx.workdir.join("src/a.py");
    let second = fx.workdir.join("src/b.py");
    fs::write(&first, "agent first\n").unwrap();
    fs::write(&second, "agent second\n").unwrap();
    let mut ledger = fx.ledger();
    observe(
        &mut ledger,
        &[
            (FileChangeKind::Modify, "src/a.py", None),
            (FileChangeKind::Modify, "src/b.py", None),
        ],
    );
    let calls = std::cell::Cell::new(0);
    let error = fx
        .manager
        .restore_inner_with_sync(&fx.workdir, Some(&commit), &ledger, false, |file| {
            file.sync_all()?;
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                fs::write(&second, "user concurrent edit\n")?;
            }
            Ok(())
        })
        .unwrap_err();
    assert!(matches!(
        error,
        CheckpointError::RestoreFailed {
            rolled_back: true,
            ..
        }
    ));
    assert_eq!(fs::read_to_string(first).unwrap(), "agent first\n");
    assert_eq!(
        fs::read_to_string(second).unwrap(),
        "user concurrent edit\n"
    );
}

#[test]
fn redo_does_not_recreate_a_file_the_user_deleted_during_preparation() {
    let fx = fixture(2);
    let commit = fx.snapshot();
    let file = fx.workdir.join("src/a.py");
    fs::write(&file, "agent edit\n").unwrap();
    let mut ledger = fx.ledger();
    observe(&mut ledger, &[(FileChangeKind::Modify, "src/a.py", None)]);
    let mut pending = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap()
        .into_undo_files();
    let err = apply_restore_undo_report_with_sync(&fx.workdir, &mut pending, |stage| {
        stage.sync_all()?;
        fs::remove_file(&file)
    })
    .unwrap_err();
    assert!(matches!(err, CheckpointError::RestoreRace { .. }));
    assert!(!file.exists());
    assert_eq!(pending.len(), 1);
}

#[cfg(unix)]
#[test]
fn an_editor_that_kept_the_old_inode_can_still_save_after_undo_and_redo() {
    use std::io::Write;

    let fx = fixture(2);
    let file = fx.workdir.join("src/a.py");
    let commit = fx.snapshot();
    fs::write(&file, "a=7\nuser line\n").unwrap();
    let mut old_editor = fs::OpenOptions::new().append(true).open(&file).unwrap();
    let history = vec![Some(vec![observed_edit("src/a.py", "a=1\n", "a=7\n")])];
    let report = fx
        .manager
        .restore_branch(&fx.workdir, &commit, &history, false)
        .unwrap();
    let old_archive = report.retained_originals[0].recovery_path.clone();
    assert!(old_archive.starts_with(fx.manager.state_dir()));
    writeln!(old_editor, "saved after undo").unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "a=1\nuser line\n");
    assert_eq!(
        fs::read_to_string(&old_archive).unwrap(),
        "a=7\nuser line\nsaved after undo\n"
    );

    let mut redo_editor = fs::OpenOptions::new().append(true).open(&file).unwrap();
    let redo =
        crate::checkpoint::apply_restore_undo_report(&fx.workdir, &mut report.into_undo_files())
            .unwrap();
    writeln!(redo_editor, "saved after redo").unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "a=7\nuser line\n");
    assert_eq!(
        fs::read_to_string(&redo.retained_originals[0].recovery_path).unwrap(),
        "a=1\nuser line\nsaved after redo\n"
    );
}

#[path = "undo_batch.rs"]
mod batch_tests;
