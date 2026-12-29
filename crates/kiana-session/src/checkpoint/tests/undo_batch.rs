use super::*;

#[test]
fn restore_batch_handles_binary_empty_and_spaced_paths() {
    let fx = fixture(1);
    let names: Vec<(&str, &[u8])> = vec![("empty file", b""), ("binary file", b"\0\xff\n")];
    for (name, contents) in &names {
        fs::write(fx.workdir.join(name), contents).unwrap();
    }
    let commit = fx.snapshot();
    let mut ledger = fx.ledger();
    for (name, _) in &names {
        fs::write(fx.workdir.join(name), b"agent").unwrap();
        observe(&mut ledger, &[(FileChangeKind::Modify, name, None)]);
    }
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    for (name, contents) in names {
        assert!(report.restored.contains(&name.to_string()));
        assert_eq!(fs::read(fx.workdir.join(name)).unwrap(), contents);
    }
}

#[cfg(unix)]
#[test]
fn restore_batch_preserves_distinct_modes_for_identical_content_and_newline_paths() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture(1);
    let names = [("normal name", 0o644), ("line\nname", 0o755)];
    for (name, mode) in names {
        let path = fx.workdir.join(name);
        fs::write(&path, b"identical").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }
    let commit = fx.snapshot();
    let mut ledger = fx.ledger();
    for (name, _) in names {
        fs::remove_file(fx.workdir.join(name)).unwrap();
        observe(&mut ledger, &[(FileChangeKind::Delete, name, None)]);
    }
    let report = fx
        .manager
        .restore(&fx.workdir, Some(&commit), &ledger)
        .unwrap();
    for (name, mode) in names {
        let path = fx.workdir.join(name);
        assert!(report.restored.contains(&name.to_string()));
        assert_eq!(fs::read(&path).unwrap(), b"identical");
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
}

#[test]
fn missing_later_batch_object_fails_and_rolls_back_prior_file() {
    use std::cell::Cell;
    let fx = fixture(1);
    fs::write(fx.workdir.join("aa-batch"), b"first original unique").unwrap();
    fs::write(fx.workdir.join("zz-batch"), b"second original unique").unwrap();
    let commit = fx.snapshot();
    let git_dir = fx
        .manager
        .project_paths(&fx.workdir.canonicalize().unwrap())
        .git_dir;
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(&git_dir)
        .args(["rev-parse", &format!("{commit}:zz-batch")])
        .output()
        .unwrap();
    assert!(output.status.success());
    let oid = String::from_utf8(output.stdout).unwrap().trim().to_owned();
    let object = git_dir.join("objects").join(&oid[..2]).join(&oid[2..]);
    assert!(object.is_file());
    let mut ledger = fx.ledger();
    for name in ["aa-batch", "zz-batch"] {
        fs::write(fx.workdir.join(name), b"agent edit").unwrap();
        observe(&mut ledger, &[(FileChangeKind::Modify, name, None)]);
    }
    let removed = Cell::new(false);
    let error = fx
        .manager
        .restore_inner_with_sync(&fx.workdir, Some(&commit), &ledger, false, |file| {
            file.sync_all()?;
            if !removed.replace(true) {
                fs::remove_file(&object)?;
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
    assert_eq!(
        fs::read(fx.workdir.join("aa-batch")).unwrap(),
        b"agent edit"
    );
    assert_eq!(
        fs::read(fx.workdir.join("zz-batch")).unwrap(),
        b"agent edit"
    );
}
