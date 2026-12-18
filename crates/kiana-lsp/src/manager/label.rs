//! Human-readable labels for configured and automatically discovered servers.

use super::*;

pub(super) fn server_display_label(name: &str, config: &LspServerConfig) -> String {
    if !name.is_empty() && !name.bytes().all(|byte| byte.is_ascii_digit()) {
        return name.to_owned();
    }
    if let Some((_, language)) = config.extension_to_language.iter().next()
        && !language.trim().is_empty()
    {
        return language.clone();
    }
    if let Some(selector) = config.file_extensions.first() {
        let probe = if let Some(ext) = selector.strip_prefix('.') {
            format!("file.{ext}")
        } else if selector.contains('.') || selector.chars().any(char::is_uppercase) {
            selector.clone()
        } else {
            format!("file.{selector}")
        };
        let language = config.language_id(Path::new(&probe));
        if !language.is_empty() && language != "plaintext" {
            return language;
        }
    }
    if let Some(stem) = Path::new(&config.command)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.trim().is_empty())
    {
        return stem.to_owned();
    }
    name.to_owned()
}
