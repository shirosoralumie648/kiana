#![cfg(test)]

use super::*;
use crate::settings::permissions::project_settings_path;

#[test]
fn internal_replacement_clears_pending_events_and_preserves_external_edits() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let path = dir.join("settings.json");
    let paths = ConfigPaths {
        system_dir: dir.join("system"),
        managed_settings: dir.join("managed.json"),
        enterprise_settings: dir.join("enterprise.json"),
        user_settings: path.clone(),
    };
    let dark = br#"{"settingsVersion":1,"theme":"dark"}"#;
    let light = br#"{"settingsVersion":1,"theme":"light"}"#;
    fs::write(&path, dark).unwrap();
    let project = project_settings_path(dir);
    fs::create_dir(project.parent().unwrap()).unwrap();
    fs::write(&project, br#"{"settingsVersion":1}"#).unwrap();
    let mut watcher = SettingsWatcher::start(dir, dir, &paths);
    let raw = |kind| RawEvent {
        dir: fs::canonicalize(dir).unwrap(),
        filename: Some("settings.json".into()),
        kind,
    };
    let writes = global_internal_writes();

    let mark = writes.mark_contents(&path, light);
    watcher.on_raw_event(raw(WatchEventType::Change));
    assert_eq!(watcher.debouncer.pending_len(), 1);

    let replacement = dir.join("replacement");
    fs::write(&replacement, light).unwrap();
    fs::rename(replacement, &path).unwrap();
    watcher.on_raw_event(raw(WatchEventType::Rename));
    watcher.on_raw_event(raw(WatchEventType::Change));
    assert!(!writes.discard(mark));
    assert_eq!(watcher.debouncer.pending_len(), 0);

    fs::write(&path, dark).unwrap();
    watcher.on_raw_event(raw(WatchEventType::Change));
    let [event] = watcher
        .debouncer
        .poll(Instant::now() + Duration::from_millis(DEBOUNCE_MS))
        .try_into()
        .unwrap();
    let change = watcher.reload(event);
    assert_eq!(change.kind, WatchKind::Modify);
    assert_eq!(change.keys, ["theme"]);
    assert_eq!(
        change.fingerprint.as_deref(),
        Some(load_merged(dir, &paths).unwrap().fingerprint())
    );

    fs::write(
        &project,
        br#"{"settingsVersion":1,"hideThinkingBlock":true}"#,
    )
    .unwrap();
    watcher.on_raw_event(RawEvent {
        dir: fs::canonicalize(project.parent().unwrap()).unwrap(),
        filename: project
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
        kind: WatchEventType::Change,
    });
    write_settings_atomic(&path, light).unwrap();
    watcher.on_raw_event(raw(WatchEventType::Rename));
    let [event] = watcher
        .debouncer
        .poll(Instant::now() + Duration::from_millis(DEBOUNCE_MS))
        .try_into()
        .unwrap();
    let change = watcher.reload(event);
    assert_eq!(change.file, project);
    assert!(change.keys.iter().any(|key| key == "hideThinkingBlock"));

    let mark = writes.mark_contents(&path, dark);
    fs::write(&path, br#"{"settingsVersion":1,"theme":"blue"}"#).unwrap();
    watcher.on_raw_event(raw(WatchEventType::Change));
    assert!(writes.discard(mark));
    assert_eq!(watcher.debouncer.pending_len(), 1);
}
