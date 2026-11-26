//! golden 由改造前代码生成，不得重跑覆盖。
//! 在改造前的源码上运行此测试，只生成缺失的 golden。

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_json::js_object::{sort_js_keys, stringify_pretty};

#[test]
#[ignore = "generate missing golden files using the pre-WP01 settings manager"]
fn generate_v0_effective_baseline() {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/settings/v0_effective_baseline");
    let mut cases: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    cases.sort();
    assert_eq!(cases.len(), 8);

    for case in cases {
        let golden = case.join("golden.json");
        if golden.exists() {
            continue;
        }

        let temp = tempfile::tempdir().unwrap();
        let agent = temp.path().join("agent");
        let cwd = temp.path().join("project");
        fs::create_dir(&agent).unwrap();
        fs::create_dir_all(cwd.join(".kiana")).unwrap();
        for (name, path) in [
            ("user.json", agent.join("settings.json")),
            ("project.json", cwd.join(".kiana/settings.json")),
        ] {
            fs::copy(case.join(name), path).unwrap();
        }

        let manager = SettingsManager::create_with_options(
            cwd.to_str().unwrap(),
            agent.to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
        );
        assert!(manager.drain_errors().is_empty(), "{}", case.display());
        let value = serde_json::to_value(manager.get_settings()).unwrap();
        let json = stringify_pretty(&sort_js_keys(&value), 2);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&golden)
        {
            Ok(mut file) => writeln!(file, "{json}").unwrap(),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => panic!("{}: {error}", golden.display()),
        }
    }
}
