use super::*;

#[test]
fn report_records_the_resolved_workdir() {
    let temp = tempfile::tempdir().expect("temp");
    let context = AcceptanceContext::new(temp.path(), &[]);
    let report = evaluate_acceptance(&["file:missing.txt exists".to_string()], &context);
    assert_eq!(
        report.workdir,
        temp.path()
            .canonicalize()
            .expect("canonical")
            .to_string_lossy()
    );
}

#[test]
fn legacy_report_without_workdir_decodes() {
    let legacy = serde_json::json!({"leaves": [], "status": "unverified", "unchecked": []});
    let report: AcceptanceReport =
        serde_json::from_value(legacy).expect("legacy report must decode");
    assert!(report.workdir.is_empty());
}

#[cfg(windows)]
#[test]
fn resolve_scoped_path_keeps_windows_drive_prefix() {
    let temp = tempfile::tempdir().expect("temp");
    let workdir = temp.path();
    std::fs::create_dir_all(workdir.join("sub")).expect("sub");
    let canonical_workdir = workdir.canonicalize().expect("canonical workdir");

    let relative = resolve_scoped_path(workdir, r"sub\file.json").expect("relative path resolves");
    assert!(relative.starts_with(&canonical_workdir), "{relative:?}");
    assert_eq!(
        relative.file_name(),
        Some(std::ffi::OsStr::new("file.json"))
    );

    let absolute_inside = workdir.join("sub").join("file.json");
    let resolved = resolve_scoped_path(workdir, &absolute_inside.to_string_lossy())
        .expect("absolute path inside workdir resolves");
    assert!(resolved.starts_with(&canonical_workdir), "{resolved:?}");
    assert_eq!(
        resolved.file_name(),
        Some(std::ffi::OsStr::new("file.json"))
    );

    let other = tempfile::tempdir().expect("other");
    let outside = other.path().join("file.json");
    assert!(
        resolve_scoped_path(workdir, &outside.to_string_lossy()).is_none(),
        "absolute path outside workdir must be rejected"
    );

    let current_drive = canonical_workdir
        .components()
        .find_map(|component| match component {
            Component::Prefix(prefix) => match prefix.kind() {
                std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) => {
                    Some(letter.to_ascii_uppercase())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("workdir drive letter");
    let other_drive = if current_drive == b'Z' { b'Y' } else { b'Z' };
    let other_drive_path = format!("{}:\\file.json", other_drive as char);
    assert!(
        resolve_scoped_path(workdir, &other_drive_path).is_none(),
        "path on another drive must be rejected"
    );

    assert!(
        resolve_scoped_path(workdir, r"..\outside.json").is_none(),
        "parent traversal outside workdir must be rejected"
    );
}
