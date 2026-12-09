use std::fs;

use kiana_core::changelog::LatestKianaRelease;
use kiana_core::release_notes::{
    ReleaseNotes, ReleaseNotesQuery, ReleaseNotesSelection, ReleaseNotesSource,
    parse_release_notes, read_cached_release,
};
use kiana_core::updates::{VersionCheckPolicy, check_version};

const CHANGELOG: &str = r#"# Changelog
## Unreleased
Hidden.
## [0.3.0] - 2026-11-29
### Added
- New feature.

```markdown
## 9.9.9
```
## 0.1.0
Initial release.
## 0.2.0 (2026-10-01)
Update "two".
## [0.3.0-rc.1]
Release candidate.
## Miscellaneous
Omitted.
"#;

fn selected(args: &[&str]) -> ReleaseNotes {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("CHANGELOG.md");
    fs::write(&path, CHANGELOG).unwrap();
    let query = ReleaseNotesQuery::parse(args).unwrap();
    ReleaseNotes::read(&path, "v0.2.0", &query.selection, None)
}

fn versions(notes: &ReleaseNotes) -> Vec<String> {
    notes
        .entries
        .iter()
        .map(|entry| entry.version.to_string())
        .collect()
}

#[test]
fn parses_semver_headings_and_markdown() {
    let notes = parse_release_notes(CHANGELOG);
    assert_eq!(notes.len(), 4);
    assert_eq!(notes[0].date.as_deref(), Some("2026-11-29"));
    assert!(notes[0].body.starts_with("### Added"));
    assert!(notes[0].body.contains("## 9.9.9"));
    assert_eq!(notes[1].date, None);
    assert_eq!(notes[2].date.as_deref(), Some("2026-10-01"));
    assert_eq!(notes[3].body, "Release candidate.");
}

#[test]
fn current_latest_all_and_specific() {
    assert_eq!(versions(&selected(&[])), ["0.2.0"]);
    assert_eq!(versions(&selected(&["latest"])), ["0.3.0"]);
    assert_eq!(
        versions(&selected(&["all"])),
        ["0.3.0", "0.3.0-rc.1", "0.2.0", "0.1.0"]
    );
    assert_eq!(versions(&selected(&["v0.3.0-rc.1"])), ["0.3.0-rc.1"]);
    let missing = selected(&["1.0.0"]);
    assert!(missing.entries.is_empty());
    let query = ReleaseNotesQuery::parse(&["1.0.0"]).unwrap();
    assert_eq!(query.render(&missing), "No release notes found for 1.0.0.");
}

#[test]
fn ranges_use_semver_precedence() {
    assert_eq!(
        versions(&selected(&["--since", "0.2.0"])),
        ["0.3.0", "0.3.0-rc.1"]
    );
    assert_eq!(
        versions(&selected(&["0.1.0..0.3.0-rc.1"])),
        ["0.3.0-rc.1", "0.2.0"]
    );
    assert!(ReleaseNotesQuery::parse(&["0.3.0..0.1.0"]).is_err());
    assert!(ReleaseNotesQuery::parse(&["--since"]).is_err());
    assert!(ReleaseNotesQuery::parse(&["0.3"]).is_err());
}

#[test]
fn includes_the_newer_api_note_alongside_local_releases() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("CHANGELOG.md");
    fs::write(
        &path,
        "## 0.9.0\nInstalled release.\n## [0.10.0-rc.2]\nSecond candidate.\n## 0.10.0-rc.10\nTenth candidate.\n",
    )
    .unwrap();
    let release = LatestKianaRelease {
        version: "v0.10.0".to_owned(),
        note: Some("Read the [guide](README.md).".to_owned()),
        ..LatestKianaRelease::default()
    };

    for argument in ["latest", "0.10.0"] {
        let query = ReleaseNotesQuery::parse(&[argument]).unwrap();
        let notes = ReleaseNotes::read(&path, "0.9.0", &query.selection, Some(&release));
        assert_eq!(versions(&notes), ["0.10.0"]);
        assert_eq!(notes.source, ReleaseNotesSource::ApiNote);
        assert_eq!(
            query.render(&notes),
            "## 0.10.0\n\nRead the [guide](https://github.com/shirosoralumie648/kiana/blob/v0.10.0/packages/coding-agent/README.md)."
        );
    }

    let all = ReleaseNotes::read(&path, "0.9.0", &ReleaseNotesSelection::All, Some(&release));
    assert_eq!(
        versions(&all),
        ["0.10.0", "0.10.0-rc.10", "0.10.0-rc.2", "0.9.0"]
    );

    let current = ReleaseNotes::read(
        &path,
        "0.9.0",
        &ReleaseNotesSelection::Current,
        Some(&release),
    );
    assert_eq!(versions(&current), ["0.9.0"]);
    assert_eq!(current.entries[0].body, "Installed release.");

    let missing_current = ReleaseNotes::read(
        &path,
        "0.9.1",
        &ReleaseNotesSelection::Current,
        Some(&release),
    );
    assert_eq!(versions(&missing_current), ["0.10.0"]);
    assert_eq!(missing_current.source, ReleaseNotesSource::ApiNote);
}

#[test]
fn keeps_the_local_note_when_the_api_has_the_same_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("CHANGELOG.md");
    fs::write(&path, "## 0.10.0\nLocal release note.\n").unwrap();
    let release = LatestKianaRelease {
        version: "v0.10.0".to_owned(),
        note: Some("Cached API note.".to_owned()),
        ..LatestKianaRelease::default()
    };

    let notes = ReleaseNotes::read(&path, "0.9.0", &ReleaseNotesSelection::All, Some(&release));
    assert_eq!(versions(&notes), ["0.10.0"]);
    assert_eq!(notes.source, ReleaseNotesSource::Changelog);
    assert_eq!(notes.entries[0].body, "Local release note.");
}

#[test]
fn json_contract() {
    let query = ReleaseNotesQuery::parse(&["--json", "0.2.0"]).unwrap();
    assert!(query.json);
    assert_eq!(
        query.render(&selected(&["0.2.0", "--json"])),
        r#"{"currentVersion":"v0.2.0","entries":[{"version":"0.2.0","date":"2026-10-01","body":"Update \"two\"."}],"source":"changelog"}"#
    );
}

#[tokio::test]
async fn fallback_without_changelog() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("CHANGELOG.md");
    let policy = VersionCheckPolicy {
        api_base_url: Some("https://example.invalid"),
        ..VersionCheckPolicy::default()
    };
    check_version(dir.path(), 42, &policy, || async {
        Ok(Some(LatestKianaRelease {
            version: "0.3.0".to_owned(),
            package_name: None,
            note: Some("API release notes".to_owned()),
        }))
    })
    .await
    .unwrap();
    let latest = read_cached_release(dir.path());
    let notes = ReleaseNotes::read(
        &path,
        "0.2.0",
        &ReleaseNotesSelection::Current,
        latest.as_ref(),
    );
    assert_eq!(notes.source, ReleaseNotesSource::ApiNote);
    assert_eq!(
        notes.to_json(),
        r#"{"currentVersion":"0.2.0","entries":[{"version":"0.3.0","date":null,"body":"API release notes"}],"source":"api_note"}"#
    );
}

#[test]
fn empty_missing_or_corrupt_changelog_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("CHANGELOG.md");
    for data in [
        None,
        Some(&b""[..]),
        Some(&b"## invalid\nnotes"[..]),
        Some(&b"\xff"[..]),
    ] {
        if let Some(data) = data {
            fs::write(&path, data).unwrap();
        }
        let notes = ReleaseNotes::read(&path, "0.2.0", &ReleaseNotesSelection::Current, None);
        assert_eq!(notes.source, ReleaseNotesSource::Unavailable);
        assert!(notes.entries.is_empty());
        assert_eq!(
            ReleaseNotesQuery::parse(&[]).unwrap().render(&notes),
            "Release notes are unavailable."
        );
    }
}
