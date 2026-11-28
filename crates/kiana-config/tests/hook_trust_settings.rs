use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, LayerLoadMode};
use kiana_json::js_object::{stringify, stringify_pretty};
use serde_json::json;

#[test]
fn legacy_settings_load_clean() {
    let directory = tempfile::tempdir().expect("应能创建临时目录");
    let path = directory.path().join("settings.json");
    let settings = json!({
        "hooks": {
            "PreToolUse": [{
                "matcher": "bash",
                "hooks": [
                    { "type": "command", "command": "echo hi", "timeout": 30, "async": true },
                    { "type": "http", "url": "https://example.test/hook" },
                ],
            }],
        },
    });
    std::fs::write(&path, stringify_pretty(&settings, 2)).expect("应能写入配置文件");

    let layer = ConfigLayer::load_file(ConfigLayerSource::Project, &path, LayerLoadMode::Strict)
        .expect("应能以严格模式加载配置")
        .expect("应返回项目配置层");
    assert!(layer.diagnostics.is_empty(), "{:?}", layer.diagnostics);
    assert_eq!(
        stringify(&layer.value["hooks"]),
        stringify(&settings["hooks"]),
    );
}
