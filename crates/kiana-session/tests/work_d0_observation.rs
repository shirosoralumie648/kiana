use std::fs;
use std::path::Path;

use kiana_session::work_context::WorkContextCheckpoint;
use kiana_session::work_d0::observation::{
    ContentAddressedArchive, HistoricalCheckpointCandidate, InMemoryObservationRegistry, LineRange,
    Observation, ObservationError, ObservationRegistry, SourceDep, WorkPath,
};
use kiana_session::work_d0::{ArchiveId, Digest, ObservationId, WorkUid};

#[test]
fn work_d0_observation_rejects_path_escape_and_symlink_outside_root() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("work");
    let outside = fixture.path().join("workspace-other");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(root.join("src/lib.rs"), b"inside").unwrap();
    fs::write(outside.join("secret"), b"outside").unwrap();

    for input in [
        Path::new("./src//lib.rs"),
        root.join("src/lib.rs").as_path(),
    ] {
        assert_eq!(
            WorkPath::normalize(&root, input).unwrap().as_str(),
            "src/lib.rs"
        );
    }
    assert_eq!(
        WorkPath::normalize(&root, Path::new("src/missing/future.rs"))
            .unwrap()
            .as_str(),
        "src/missing/future.rs",
    );
    for input in ["", ".", "../secret", "src/../../secret", "src/x\0.rs"] {
        assert!(
            WorkPath::normalize(&root, Path::new(input)).is_err(),
            "{input:?}"
        );
    }
    assert!(WorkPath::normalize(&root, &root).is_err());
    assert!(WorkPath::normalize(&root, &outside.join("secret")).is_err());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        symlink(&outside, root.join("external-dir")).unwrap();
        symlink(outside.join("secret"), root.join("external-file")).unwrap();
        symlink(outside.join("missing"), root.join("dangling")).unwrap();
        symlink(root.join("src"), root.join("inside-dir")).unwrap();
        symlink(&root, root.join("root-link")).unwrap();
        symlink(root.join("src"), outside.join("back-inside")).unwrap();

        for input in [
            "external-dir/secret",
            "external-dir/absent/child",
            "external-dir/back-inside/lib.rs",
            "external-file",
            "dangling/child",
            "root-link",
        ] {
            assert!(
                WorkPath::normalize(&root, Path::new(input)).is_err(),
                "{input}"
            );
        }
        assert_eq!(
            WorkPath::normalize(&root, Path::new("inside-dir/lib.rs"))
                .unwrap()
                .as_str(),
            "inside-dir/lib.rs",
        );
    }
}

#[test]
fn work_d0_observation_line_range_one_based_half_open_and_whole_file() {
    assert_eq!(
        LineRange::new(1, 2).unwrap(),
        LineRange::Lines { start: 1, end: 2 }
    );
    assert_eq!(
        LineRange::new(u32::MAX - 1, u32::MAX).unwrap(),
        LineRange::Lines {
            start: u32::MAX - 1,
            end: u32::MAX
        },
    );
    for (start, end) in [(0, 1), (2, 2), (3, 2)] {
        assert!(matches!(
            LineRange::new(start, end),
            Err(ObservationError::InvalidLineRange { .. })
        ));
    }
    let root = tempfile::tempdir().unwrap();
    let mut dep = SourceDep {
        path: WorkPath::normalize(root.path(), Path::new("lib.rs")).unwrap(),
        sha256: Digest::from_bytes(b"one line\n"),
        range: LineRange::WholeFile,
    };
    dep.validate().unwrap();
    dep.range = LineRange::Lines { start: 0, end: 1 };
    assert!(matches!(
        dep.validate(),
        Err(ObservationError::InvalidLineRange { .. })
    ));

    let work = WorkUid::new("work").unwrap();
    let mut archive = ContentAddressedArchive::default();
    let (_, raw) = archive.store(&work, "raw", b"one line\n").unwrap();
    let mut obs = Observation {
        id: ObservationId::new("observation").unwrap(),
        work,
        deps: vec![dep],
        raw,
        archive: None,
        historical: false,
    };
    let mut registry = InMemoryObservationRegistry::default();
    assert!(matches!(
        registry.register(obs.clone(), None),
        Err(ObservationError::InvalidLineRange { .. })
    ));
    obs.deps[0].range = LineRange::WholeFile;
    let mut invalid_digest = obs.clone();
    invalid_digest.deps[0].sha256 = Digest("invalid".into());
    assert!(matches!(
        registry.register(invalid_digest, None),
        Err(ObservationError::InvalidSourceDigest(_))
    ));
    let mut empty_id = obs.clone();
    empty_id.id = ObservationId(" ".into());
    assert!(matches!(
        registry.register(empty_id, None),
        Err(ObservationError::InvalidObservation(_))
    ));
    registry.register(obs, None).unwrap();
}

#[test]
fn work_d0_observation_rejects_cross_work_and_digest_mismatch() {
    let root = tempfile::tempdir().unwrap();
    let work = WorkUid::new("work").unwrap();
    let other = WorkUid::new("other").unwrap();
    let mut archive = ContentAddressedArchive::default();
    let (id, raw) = archive.store(&work, "raw", b"tool output").unwrap();
    let (_, source) = archive.store(&other, "source", b"source contents").unwrap();
    let mut registry = InMemoryObservationRegistry::default();
    let obs = Observation {
        id: ObservationId::new("observation").unwrap(),
        work: work.clone(),
        deps: vec![SourceDep {
            path: WorkPath::normalize(root.path(), Path::new("lib.rs")).unwrap(),
            sha256: source.sha256,
            range: LineRange::new(1, 2).unwrap(),
        }],
        raw,
        archive: Some(id),
        historical: false,
    };

    let mut wrong_work = obs.clone();
    wrong_work.work = other.clone();
    assert!(matches!(
        registry.register(wrong_work.clone(), Some(&archive)),
        Err(ObservationError::CrossWork { .. })
    ));
    wrong_work.raw.work = other.clone();
    assert!(matches!(
        registry.register(wrong_work, Some(&archive)),
        Err(ObservationError::CrossWork { .. })
    ));

    let mut wrong_digest = obs.clone();
    wrong_digest.raw.sha256 = Digest::from_bytes(b"different bytes");
    assert!(matches!(
        registry.register(wrong_digest, Some(&archive)),
        Err(ObservationError::DigestMismatch { .. })
    ));
    assert!(matches!(
        registry.register(obs.clone(), None),
        Err(ObservationError::MissingArchive(_))
    ));
    assert!(matches!(
        registry.register(obs.clone(), Some(&archive)),
        Err(ObservationError::MissingSource { .. })
    ));
    assert!(registry.list_for_work(&work).is_empty());

    archive.store(&work, "source", b"source contents").unwrap();
    registry.register(obs.clone(), Some(&archive)).unwrap();
    registry.register(obs.clone(), Some(&archive)).unwrap();
    let mut changed = obs.clone();
    changed.deps[0].range = LineRange::WholeFile;
    assert!(matches!(
        registry.register(changed, Some(&archive)),
        Err(ObservationError::DuplicateObservation { .. })
    ));
    assert_eq!(registry.get(&work, &obs.id), Some(&obs));
    assert_eq!(registry.list_for_work(&work), vec![&obs]);
    assert!(registry.get(&other, &obs.id).is_none());
    assert!(registry.list_for_work(&other).is_empty());
}

#[test]
fn work_d0_observation_archive_addressable_and_verifies_bytes() {
    let work = WorkUid::new("work").unwrap();
    let other = WorkUid::new("other").unwrap();
    let bytes = b"raw\x00evidence\xff";
    let mut archive = ContentAddressedArchive::default();
    let (id, raw) = archive.store(&work, "raw", bytes).unwrap();
    assert_eq!(
        archive.store(&work, "raw", bytes).unwrap(),
        (id.clone(), raw.clone())
    );
    assert_eq!(raw.sha256, Digest::from_bytes(bytes));
    assert_eq!(archive.load_verified(&work, &id, &raw).unwrap(), bytes);
    let (other_id, other_raw) = archive.store(&other, "raw", bytes).unwrap();
    assert_ne!(other_id, id);
    assert!(matches!(
        archive.load_verified(&other, &id, &other_raw),
        Err(ObservationError::CrossWork { .. })
    ));
    assert!(matches!(
        archive.load_verified(&work, &ArchiveId::new("missing").unwrap(), &raw),
        Err(ObservationError::MissingArchive(_))
    ));

    let mut wrong_length = raw.clone();
    wrong_length.byte_len -= 1;
    assert!(matches!(
        archive.load_verified(&work, &id, &wrong_length),
        Err(ObservationError::LengthMismatch { .. })
    ));
    let mut wrong_id = raw;
    wrong_id.id = "another raw entry".into();
    assert!(matches!(
        archive.load_verified(&work, &id, &wrong_id),
        Err(ObservationError::EvidenceIdMismatch(_))
    ));
}

#[test]
fn work_d0_observation_imports_work_context_checkpoint_as_historical_candidate() {
    for work_uid in [Some("work".to_owned()), None] {
        let checkpoint = WorkContextCheckpoint {
            work_uid,
            work_id: "42".to_owned(),
            summary: "A compressed Work summary".to_owned(),
            covered_entry_ids: vec!["entry-b".to_owned(), "entry-a".to_owned()],
            created_at_ms: 7,
            policy_version: 2,
        };
        let candidate = HistoricalCheckpointCandidate::from(&checkpoint);
        assert!(candidate.historical);
        assert_eq!(candidate.covered_entry_ids(), &["entry-b", "entry-a"]);
        assert_eq!(candidate.checkpoint, checkpoint);
    }
}
