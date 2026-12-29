//! Pasting a path only offers an attachment. Read its bytes after the
//! user chooses Y. A pasted escape sequence cannot approve that prompt.
use super::*;
use kiana_core::image_process::{ProcessImageResult, process_image, read_clipboard_image};
use std::path::Path;

pub(super) struct ImagePrompt {
    path: String,
    pasted: Option<String>,
}
impl ImagePrompt {
    pub(super) fn hint(&self) -> String {
        format!(
            "作为图片附上？Y 附上 · N 保留文字 · Esc 取消  {}",
            self.path
        )
    }
}

fn image_path(input: &str) -> Option<String> {
    let input = input.trim();
    if input.len() > 4096 || input.chars().any(char::is_control) {
        return None;
    }
    let raw = input.trim_matches(['"', '\'']);
    let path = if raw.starts_with("file:") {
        let url = url::Url::parse(raw).ok()?;
        if url.host_str().is_some_and(|h| h != "localhost") {
            return None;
        }
        url.to_file_path()
            .ok()?
            .into_os_string()
            .into_string()
            .ok()?
    } else {
        if raw.contains("://") {
            return None;
        }
        raw.replace("\\ ", " ")
    };
    let suffix = Path::new(&path).extension()?.to_str()?.to_ascii_lowercase();
    (matches!(
        suffix.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
    ) && crate::terminal_ui::clean(&path) == path
        && !path.contains('\n'))
    .then_some(path)
}

impl Ui {
    pub(super) fn image_label(&self) -> String {
        let bytes: usize = self
            .images
            .iter()
            .filter_map(|v| v["data"].as_str())
            .map(|s| s.trim_end_matches('=').len() * 3 / 4)
            .sum();
        format!(
            "  图片 {} · {} KB   ",
            self.images.len(),
            bytes.div_ceil(1024)
        )
    }

    fn add_image(&mut self, bytes: &[u8], mime: &str) -> Result<(), String> {
        match process_image(bytes, mime, None) {
            ProcessImageResult::Ok {
                data, mime_type, ..
            } => {
                if self.recovered_steer && !self.steer_budget_available(&self.images, data.len()) {
                    return Err(
                        "追加恢复空间已满，请先处理其他被拒绝的追加；当前草稿和图片已保留。".into(),
                    );
                }
                self.images
                    .push(json!({"type":"image","mimeType":mime_type,"data":data}));
                Ok(())
            }
            ProcessImageResult::Err { message } => Err(message),
        }
    }

    pub(super) async fn attach(&mut self, input: &str) -> Result<(), String> {
        if input.is_empty() {
            return Err("请用 /attach 图片路径 添加图片。".into());
        }
        let path = Path::new(&self.cwd).join(input.trim_matches(['"', '\'']));
        let metadata = tokio::fs::metadata(&path)
            .await
            .map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > 32 * 1024 * 1024 {
            return Err("请使用不超过 32 MiB 的普通图片文件。".into());
        }
        let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
        let mime = kiana_core::mime::detect_supported_image_mime_type(&bytes)
            .ok_or("无法识别这张图片。")?;
        self.add_image(&bytes, &mime)?;
        self.notice = format!(
            "已添加 {}  ·  /detach 移除",
            crate::terminal_ui::style::clip(input, 50)
        );
        Ok(())
    }

    pub(super) async fn image_decision(&mut self, key: &str) -> Result<(), String> {
        if !matches!(key, "y" | "Y" | "n" | "N")
            && !matches_key(key, "escape")
            && !matches_key(key, "ctrl+c")
        {
            return Ok(());
        }
        let Some(prompt) = self.image_prompt.take() else {
            return Ok(());
        };
        if key.eq_ignore_ascii_case("y") {
            if let Err(error) = self.attach(&prompt.path).await {
                if let Some(body) = prompt.pasted {
                    self.draft
                        .paste_chat(&body, self.session.settings_manager().get_paste_settings());
                }
                return Err(error);
            }
            if prompt.pasted.is_none() {
                self.draft = Editor::default();
            }
        } else if key.eq_ignore_ascii_case("n") {
            if let Some(body) = prompt.pasted {
                self.draft
                    .paste_chat(&body, self.session.settings_manager().get_paste_settings());
            }
            self.keep_text_path = Some(self.draft.text.clone());
        }
        Ok(())
    }

    pub(super) async fn paste_key(&mut self, key: &str) -> Result<bool, String> {
        if matches_key(key, "ctrl+v") {
            if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some()
            {
                self.notice = "远程终端无法读取本机剪贴板，请用 /attach 添加图片。".into();
                return Ok(true);
            }
            if let Ok(Some(image)) = read_clipboard_image(Default::default()).await {
                self.add_image(&image.bytes, &image.mime_type)?;
                self.notice = "已添加剪贴板图片 · /detach 移除".into();
            } else {
                self.notice = "剪贴板没有可读取的图片，请用 /attach 图片路径。".into();
            }
            return Ok(true);
        }
        let pasted = Editor::paste_body(key);
        let enter = matches_key(key, "enter");
        if enter && self.draft.expand_paste() {
            return Ok(true);
        }
        if pasted.is_none() && !enter {
            return Ok(false);
        }
        let body = pasted.unwrap_or(&self.draft.text);
        if (pasted.is_some() || self.keep_text_path.as_ref() != Some(&self.draft.text))
            && let Some(path) = image_path(body)
            && tokio::fs::metadata(Path::new(&self.cwd).join(&path))
                .await
                .is_ok_and(|m| m.is_file())
        {
            self.image_prompt = Some(ImagePrompt {
                path,
                pasted: pasted.map(str::to_owned),
            });
            return Ok(true);
        }
        if let Some(body) = pasted {
            self.keep_text_path = None;
            self.recalled = None;
            self.draft
                .paste_chat(body, self.session.settings_manager().get_paste_settings());
            return Ok(true);
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_image_file_can_trigger_a_path_offer() {
        assert_eq!(image_path("'a b.PNG' ").as_deref(), Some("a b.PNG"));
        assert_eq!(image_path(r"a\ b.webp").as_deref(), Some("a b.webp"));
        assert!(image_path("https://example.invalid/abc.jpg").is_none());
        assert!(image_path("xx\nfilename.png").is_none());
        assert!(image_path("clip.png.log").is_none());
    }
}
