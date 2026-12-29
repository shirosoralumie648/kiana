use super::*;
use crate::truncate::{TruncationOptions, format_size, truncate_head};

impl ReadExecute {
    /// 本地目录直接列出一层内容，过滤、排序、截断与 `ls` 保持一致。
    pub(super) async fn read_directory(&self, directory: &Path) -> AgentToolResult<JsonValue> {
        if self
            .path_filter
            .as_ref()
            .is_some_and(|filter| !filter(directory))
        {
            return read_failure(ToolOperationError::with_code(
                "permission_denied",
                "Permission denied: directory path is blocked.",
            ));
        }
        let mut reader = match tokio::fs::read_dir(directory).await {
            Ok(reader) => reader,
            Err(error) => {
                return read_failure(ToolOperationError::from_io("scandir", directory, error));
            }
        };
        let mut names = Vec::new();
        loop {
            match reader.next_entry().await {
                Ok(Some(entry)) => names.push(entry.file_name()),
                Ok(None) => break,
                Err(error) => {
                    return read_failure(ToolOperationError::from_io("scandir", directory, error));
                }
            }
        }
        names.sort();
        let mut entries = Vec::new();
        for name in names {
            let Some(name) = name.to_str().map(str::to_owned) else {
                continue;
            };
            let full_path = directory.join(&name);
            if self
                .path_filter
                .as_ref()
                .is_some_and(|filter| !filter(&full_path))
            {
                continue;
            }
            entries.push(name);
        }
        entries.sort_by(|left, right| {
            kiana_core::locale_compare(&left.to_lowercase(), &right.to_lowercase())
        });
        let mut results = Vec::new();
        let mut entry_limit_reached = false;
        for entry in entries {
            if results.len() >= DIRECTORY_LISTING_LIMIT {
                entry_limit_reached = true;
                break;
            }
            let full_path = directory.join(&entry);
            let suffix = match tokio::fs::metadata(&full_path).await {
                Ok(metadata) if metadata.is_dir() => "/",
                Ok(_) => "",
                Err(_) => continue,
            };
            results.push(format!("{entry}{suffix}"));
        }
        let output = if results.is_empty() {
            "(empty directory)".to_owned()
        } else {
            let raw_output = results.join("\n");
            let truncation = truncate_head(
                &raw_output,
                &TruncationOptions::default().with_max_lines(crate::find::max_safe_integer_usize()),
            );
            let mut output = truncation.content.clone();
            let mut notices = Vec::new();
            if entry_limit_reached {
                notices.push(format!(
                    "{DIRECTORY_LISTING_LIMIT} entries limit reached. Use ls for more"
                ));
            }
            if truncation.truncated {
                notices.push(format!(
                    "{} limit reached",
                    format_size(DEFAULT_MAX_BYTES as u64)
                ));
            }
            if !notices.is_empty() {
                output.push_str(&format!("\n\n[{}]", notices.join(". ")));
            }
            output
        };
        let content = vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: output,
            text_signature: None,
        })];
        read_success(content, None)
    }
}
