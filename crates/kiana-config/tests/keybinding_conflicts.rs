use std::collections::HashSet;
use std::fs;

use kiana_config::keybindings::{
    ESCAPE_PRIORITY, EscapeTarget, KeyIdList, KeybindingEnv, KeybindingsConfig, KeybindingsManager,
    keybindings_for, work_keybinding_slash_equivalents,
};
use kiana_json::js_parse::parse;
use tempfile::tempdir;

#[test]
fn no_existing_id_overwritten() {
    let defaults = keybindings_for(Some("linux"), Some(&KeybindingEnv::new()));
    let legacy = parse(include_str!("fixtures/keybindings_defaults_linux.json")).unwrap();
    let legacy = legacy.as_object().unwrap();
    let actual_ids = defaults.keys().take(legacy.len()).collect::<Vec<_>>();
    assert_eq!(actual_ids, legacy.keys().collect::<Vec<_>>());
    assert_eq!(
        legacy.keys().filter(|id| id.starts_with("tui.")).count(),
        49
    );
    // HEAD also includes the F3 session preview added after the WP15 inventory.
    assert_eq!(
        legacy.keys().filter(|id| id.starts_with("app.")).count(),
        45
    );
    for (id, definition) in legacy {
        let value = &definition["defaultKeys"];
        let keys = if let Some(chord) = value.as_str() {
            KeyIdList::from(chord)
        } else {
            let chords = value.as_array().unwrap();
            KeyIdList::from(
                chords
                    .iter()
                    .map(|chord| chord.as_str().unwrap())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(defaults[id].default_keys, keys, "{id}");
    }
    assert_eq!(
        defaults["app.thinking.toggle"].default_keys.normalize(),
        ["ctrl+t"]
    );
    assert_eq!(
        defaults["app.session.rename"].default_keys.normalize(),
        ["ctrl+r"]
    );
    assert_eq!(
        defaults["app.message.dequeue"].default_keys.normalize(),
        ["alt+up"]
    );
}

#[test]
fn new_work_ids_present() {
    let table = work_keybinding_slash_equivalents();
    let commands = [
        ("board", "f2"),
        ("inbox", "f4"),
        ("approvals", "f5"),
        ("receipts", "f6"),
        ("evidence", "f7"),
        ("budget", "f8"),
        ("decisions", "f9"),
        ("memory", "f10"),
    ];
    let expected = commands
        .into_iter()
        .map(|(action, chord)| {
            (
                format!("app.work.{action}"),
                chord.to_owned(),
                format!("/work {action}"),
            )
        })
        .chain((1..=9).map(|slot| {
            (
                format!("app.work.focus.{slot}"),
                format!("alt+{slot}"),
                "/work use".to_owned(),
            )
        }))
        .collect::<Vec<_>>();
    assert_eq!(table.len(), expected.len());
    for (binding, (id, chord, command)) in table.iter().zip(&expected) {
        assert_eq!(binding.id, id);
        assert_eq!(binding.default_chord, chord);
        assert_eq!(binding.slash_equivalent, command);
    }

    let empty = KeybindingEnv::new();
    let wsl = [("WSL_DISTRO_NAME".to_owned(), "Ubuntu".to_owned())]
        .into_iter()
        .collect();
    for (platform, env) in [
        ("linux", &empty),
        ("linux", &wsl),
        ("win32", &empty),
        ("darwin", &empty),
    ] {
        let definitions = keybindings_for(Some(platform), Some(env));
        let mut chords = definitions
            .iter()
            .filter(|(id, _)| !id.starts_with("app.work."))
            .flat_map(|(_, definition)| definition.default_keys.normalize())
            .collect::<HashSet<_>>();
        assert_eq!(
            definitions
                .keys()
                .filter(|id| id.starts_with("app.work."))
                .count(),
            17
        );
        for binding in table {
            assert_eq!(
                definitions[binding.id].default_keys.normalize(),
                [binding.default_chord]
            );
            assert!(
                chords.insert(binding.default_chord.to_owned()),
                "{platform}: {binding:?}"
            );
        }
    }
}

#[test]
fn esc_priority() {
    assert_eq!(
        ESCAPE_PRIORITY,
        [
            EscapeTarget::ApprovalOrOverlay,
            EscapeTarget::Selector,
            EscapeTarget::AppInterrupt,
        ]
    );
}

#[test]
fn user_override_degrades_to_slash() {
    let directory = tempdir().unwrap();
    let file = directory.path().join("keybindings.json");
    fs::write(
        &file,
        r#"{
            "$schema": "keybindings.schema.json",
            "app.session.rename": "f2",
            "app.message.dequeue": "f10",
            "tui.input.copy": ["alt+1"],
            "app.work.unknown": "f4"
        }"#,
    )
    .unwrap();
    let mut manager = KeybindingsManager::create(directory.path());
    let effective = manager.get_effective_config();
    for (action, chord, work, command) in [
        ("app.session.rename", "f2", "app.work.board", "/work board"),
        (
            "app.message.dequeue",
            "f10",
            "app.work.memory",
            "/work memory",
        ),
        ("tui.input.copy", "alt+1", "app.work.focus.1", "/work use"),
    ] {
        assert_eq!(effective[action].normalize(), [chord]);
        assert!(effective[work].normalize().is_empty());
        assert!(!manager.get_user_bindings().contains_key(work));
        assert_eq!(manager.work_slash_fallback(work), Some(command));
        assert!(manager.diagnostics().iter().any(|message| {
            [action, chord, work, command]
                .iter()
                .all(|text| message.contains(text))
        }));
    }
    assert!(!manager.matches("\x1bOQ", "app.work.board"));
    assert_eq!(manager.get_keys("app.work.inbox"), ["f4"]);
    assert!(!effective.contains_key("app.work.unknown"));
    assert_eq!(manager.diagnostics().len(), 4);
    assert!(manager.diagnostics().iter().any(|message| {
        message.contains("Unknown keybinding action") && message.contains("app.work.unknown")
    }));

    fs::write(file, "{}").unwrap();
    manager.reload();
    assert_eq!(manager.get_keys("app.work.board"), ["f2"]);
    assert_eq!(manager.work_slash_fallback("app.work.board"), None);
    assert!(manager.diagnostics().is_empty());
}

#[test]
fn explicit_work_chords_respect_existing_and_user_bindings() {
    let overrides = [
        ("app.work.board", "ctrl+t"),
        ("app.work.inbox", "alt+2"),
        ("app.work.receipts", "return"),
    ]
    .into_iter()
    .map(|(id, chord)| (id.to_owned(), KeyIdList::One(chord.to_owned())))
    .collect::<KeybindingsConfig>();
    let manager = KeybindingsManager::new(overrides.clone(), None);
    assert_eq!(manager.get_user_bindings(), overrides);
    assert_eq!(manager.get_keys("app.thinking.toggle"), ["ctrl+t"]);
    assert_eq!(
        manager.work_slash_fallback("app.work.board"),
        Some("/work board")
    );
    assert_eq!(
        manager.work_slash_fallback("app.work.receipts"),
        Some("/work receipts")
    );
    assert_eq!(manager.get_keys("app.work.inbox"), ["alt+2"]);
    assert_eq!(
        manager.work_slash_fallback("app.work.focus.2"),
        Some("/work use")
    );
}
