//! `theme-picker.test.ts` 的逐条移植。

use crate::theme_common;

use kiana_tui::theme::{
    ThemeInfo, get_available_themes, get_available_themes_with_paths, set_registered_themes,
};
use theme_common::{EnvGuard, builtin_json, lock, reset_theme_state, write_theme_file};

#[test]
fn uses_custom_theme_content_names_instead_of_file_names() {
    let _lock = lock();
    reset_theme_state();
    let root = tempfile::tempdir().expect("temp dir");
    let agent_dir = root.path().join("agent");
    std::fs::create_dir_all(agent_dir.join("themes")).expect("themes dir");
    let _env = EnvGuard::set("KIANA_CODING_AGENT_DIR", &agent_dir);
    set_registered_themes(Vec::new()).expect("registered themes reset");

    let mut custom_theme = builtin_json("dark");
    custom_theme["name"] = serde_json::json!("bar");
    let theme_path = write_theme_file(
        &agent_dir.join("themes"),
        "foo.json",
        &kiana_json::js_object::stringify_pretty(&custom_theme, 2),
    );

    assert!(get_available_themes().contains(&"bar".to_string()));
    assert!(!get_available_themes().contains(&"foo".to_string()));
    assert!(get_available_themes_with_paths().contains(&ThemeInfo {
        name: "bar".to_string(),
        path: Some(theme_path),
    }));
    assert!(
        !get_available_themes_with_paths()
            .iter()
            .any(|theme| theme.name == "foo")
    );
    // `system` 永远排第一（TS 的 `system theme` 用例也断言这一点）。
    assert_eq!(get_available_themes()[0], "system");

    set_registered_themes(Vec::new()).expect("registered themes reset");
}

/// `getAvailableThemesWithPaths()` 用 `localeCompare` 排序：大小写不同的名字按
/// 大小写无关的主权重排序（`apple` 在 `Zebra` 之前），而不是字节序。
#[test]
fn sorts_names_with_locale_compare() {
    let _lock = lock();
    reset_theme_state();
    let root = tempfile::tempdir().expect("temp dir");
    let agent_dir = root.path().join("agent");
    std::fs::create_dir_all(agent_dir.join("themes")).expect("themes dir");
    let _env = EnvGuard::set("KIANA_CODING_AGENT_DIR", &agent_dir);
    set_registered_themes(Vec::new()).expect("registered themes reset");

    for (file, name) in [
        ("a.json", "apple"),
        ("b.json", "Zebra"),
        ("c.json", "apple2"),
        ("d.json", "Äpfel"),
        ("e.json", "apfel"),
    ] {
        let mut custom_theme = builtin_json("dark");
        custom_theme["name"] = serde_json::json!(name);
        write_theme_file(
            &agent_dir.join("themes"),
            file,
            &kiana_json::js_object::stringify_pretty(&custom_theme, 2),
        );
    }

    let custom_themes_dir = agent_dir.join("themes");
    let names: Vec<String> = get_available_themes_with_paths()
        .into_iter()
        .filter(|info| {
            info.path.as_deref().and_then(std::path::Path::parent)
                == Some(custom_themes_dir.as_path())
        })
        .map(|info| info.name)
        .collect();
    // 与 Node 26 / ICU 的实测顺序一致（变音符号是二次权重：apfel < Äpfel < apple）。
    assert_eq!(names, vec!["apfel", "Äpfel", "apple", "apple2", "Zebra"]);

    set_registered_themes(Vec::new()).expect("registered themes reset");
}

#[test]
fn readdir_errors_keep_builtin_themes_available() {
    let _lock = lock();
    reset_theme_state();
    let root = tempfile::tempdir().expect("temp dir");
    let agent_dir = root.path().join("agent");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    let _env = EnvGuard::set("KIANA_CODING_AGENT_DIR", &agent_dir);
    set_registered_themes(Vec::new()).expect("registered themes reset");

    let themes_dir = agent_dir.join("themes");
    let builtins = get_available_themes_with_paths();
    assert!(builtins.iter().any(|theme| theme.name == "dark"));
    std::fs::write(&themes_dir, "x").expect("themes file");
    assert_eq!(get_available_themes_with_paths(), builtins);

    std::fs::remove_file(&themes_dir).expect("remove themes file");
    std::fs::create_dir_all(&themes_dir).expect("themes dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&themes_dir, std::fs::Permissions::from_mode(0o000))
            .expect("chmod 000");
        assert_eq!(get_available_themes_with_paths(), builtins);
        std::fs::set_permissions(&themes_dir, std::fs::Permissions::from_mode(0o700))
            .expect("chmod 700");
    }

    set_registered_themes(Vec::new()).expect("registered themes reset");
}
