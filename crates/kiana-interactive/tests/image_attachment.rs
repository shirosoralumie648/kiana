mod common;

use kiana_core::image_process::ClipboardImage;
use kiana_interactive::interactive_mode::input::ClipboardSource;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_tui::terminal_image::base64_decode;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
struct Clipboard(Vec<u8>);

#[async_trait::async_trait(?Send)]
impl ClipboardSource for Clipboard {
    async fn read_file_paths(&self) -> Result<Option<Vec<String>>, String> {
        Ok(None)
    }
    async fn read_image(&self) -> Result<Option<ClipboardImage>, String> {
        Ok(Some(ClipboardImage {
            bytes: self.0.clone(),
            mime_type: "image/png".to_string(),
        }))
    }
    async fn read_text(&self) -> Result<Option<String>, String> {
        Ok(None)
    }
}

async fn fixture(settings: serde_json::Value) -> (InteractiveMode, String, tempfile::TempDir) {
    kiana_tui::theme::init_theme(Some("dark"), false);
    let host = common::runtime_host(common::RuntimeHostOptions {
        agent_settings: Some(settings),
        ..Default::default()
    })
    .await;
    let mut mode = InteractiveMode::new(
        host.runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            ..Default::default()
        },
    );
    mode.init().await;
    (mode, host.agent_dir, host.temp_dir)
}

fn clipboard_files() -> std::collections::BTreeSet<std::ffi::OsString> {
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .filter(|name| name.to_string_lossy().starts_with("kiana-clipboard-"))
        .collect()
}

#[tokio::test]
async fn image_becomes_attachment() {
    common::run_local(async {
        let (mut mode, _, _temp) = fixture(serde_json::json!({})).await;
        let before = clipboard_files();
        let bytes = base64_decode(PNG);
        mode.test_handle_clipboard_paste_with(&Clipboard(bytes.clone()))
            .await;
        assert_eq!(mode.test_editor_text(), "[Image #1]");
        assert_eq!(clipboard_files(), before);
        mode.test_send_to_active_editor("\r");
        let (text, images) = mode.test_get_user_input_with_images().await;
        assert_eq!(text, "[Image #1]");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].mime_type, "image/png");
        assert_eq!(base64_decode(&images[0].data), bytes);
    })
    .await;
}

#[tokio::test]
async fn marker_removal_drops_image() {
    common::run_local(async {
        let (mut mode, _, _temp) = fixture(serde_json::json!({})).await;
        mode.test_handle_clipboard_paste_with(&Clipboard(base64_decode(PNG)))
            .await;
        assert_eq!(mode.test_editor_text(), "[Image #1]");
        mode.test_send_to_active_editor("\x7f");
        mode.test_send_to_active_editor("prompt");
        mode.test_send_to_active_editor("\r");
        let (_, images) = mode.test_get_user_input_with_images().await;
        assert!(images.is_empty());
    })
    .await;
}

#[tokio::test]
async fn block_images_setting() {
    common::run_local(async {
        let (mut mode, _, _temp) =
            fixture(serde_json::json!({"images":{"blockImages":true}})).await;
        mode.test_handle_clipboard_paste_with(&Clipboard(base64_decode(PNG)))
            .await;
        assert_eq!(mode.test_editor_text(), "");
        assert!(mode.chat_render_text().contains("images.blockImages"));
    })
    .await;
}

#[tokio::test]
async fn oversize_without_resize() {
    common::run_local(async {
        let (mut mode, _, _temp) =
            fixture(serde_json::json!({"images":{"autoResize":false}})).await;
        mode.test_handle_clipboard_paste_with(&Clipboard(vec![0; 4_000_000]))
            .await;
        assert_eq!(mode.test_editor_text(), "");
        assert!(mode.chat_render_text().contains("size limit"));
    })
    .await;
}

#[tokio::test]
async fn configured_paste_folds_and_persists() {
    common::run_local(async {
        let (mut mode, agent_dir, _temp) =
            fixture(serde_json::json!({"ui":{"paste":{"maxLines":3}}})).await;
        let text = "first\nsecond\nthird\nfourth\n";
        mode.test_send_to_active_editor(&format!("\x1b[200~{text}\x1b[201~"));
        assert_eq!(mode.test_editor_text(), "[paste #1 +5 lines]");
        let store = kiana_tui::components::editor::PasteStore::new(
            std::path::Path::new(&agent_dir).join("paste-cache"),
        );
        let key = store.store(text);
        assert_eq!(store.read(&key).as_deref(), Some(text));
    })
    .await;
}
