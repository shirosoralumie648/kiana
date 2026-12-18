//! 处理粘贴内容的清理、折叠、存储与展开。
//! 跟踪文本里的图片附件标记和提交回调。

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Instant;

use regex::Regex;

use crate::accessibility::is_ascii_only;
use crate::keybindings::get_keybindings;
use crate::keys::format_key_hint;
use crate::stdin::PasteChunk;
use crate::text::truncate_to_width;

use super::editing::normalize_text;
use super::segments::{paste_markers, renumber_paste_markers};
use super::utf16::{
    units_to_string, utf16_len, utf16_prefix, utf16_suffix, utf16_unit_at, utf16_units,
};
use super::{
    Editor, EditorImageAttachment, EditorImageSubmitCallback, PasteCollapseConfig, PasteStore,
};

/// `/\w/.test(text)`。
fn is_word_character_js(text: &str) -> bool {
    text.chars()
        .any(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn first_paste_line(text: &str) -> String {
    const MAX_PREVIEW_CHARS: usize = 120;
    let mut characters = text
        .chars()
        .take_while(|character| *character != '\n')
        .filter(|character| !character.is_control());
    let mut preview: String = characters.by_ref().take(MAX_PREVIEW_CHARS).collect();
    if characters.next().is_some() {
        preview.push('…');
    }
    preview.trim().to_owned()
}

#[derive(Debug, Clone)]
pub(super) enum PasteContent {
    Inline(String),
    Stored {
        store: Rc<PasteStore>,
        key: String,
        preview: Rc<OnceCell<Option<String>>>,
    },
}

impl PasteContent {
    fn read(&self) -> Option<Cow<'_, str>> {
        match self {
            Self::Inline(content) => Some(Cow::Borrowed(content)),
            Self::Stored { store, key, .. } => store.read(key).map(Cow::Owned),
        }
    }

    fn preview(&self) -> Option<Cow<'_, str>> {
        match self {
            Self::Inline(content) => Some(Cow::Owned(first_paste_line(content))),
            Self::Stored {
                store,
                key,
                preview,
            } => preview
                .get_or_init(|| store.read(key).map(|text| first_paste_line(&text)))
                .as_deref()
                .map(Cow::Borrowed),
        }
    }
}

impl Editor {
    fn paste_marker_at_cursor(&self) -> Option<(u64, Range<usize>)> {
        if self.pastes.is_empty() {
            return None;
        }
        let line = self.state.lines.get(self.state.cursor_line)?;
        let col = self.state.cursor_col;
        let mut trailing_marker = None;
        for (id, range) in paste_markers(line).filter(|(id, _)| self.pastes.contains_key(id)) {
            let start = utf16_len(&line[..range.start]);
            let end = start + utf16_len(&line[range.clone()]);
            if (start..end).contains(&col) {
                return Some((id, range));
            }
            if col == end {
                trailing_marker = Some((id, range));
            }
        }
        trailing_marker
    }

    pub(super) fn paste_preview(&self, width: usize) -> Option<String> {
        let (id, _) = self.paste_marker_at_cursor()?;
        let key = get_keybindings()
            .get_keys("tui.editor.expandPaste")
            .first()
            .map(|key| format_key_hint(key))?;
        let hint = format!(" {key} expand");
        // Reserve at least a few columns for the preview; narrow layouts keep the compact marker.
        let preview_width = width.checked_sub(hint.len() + 5)?;
        if preview_width < 8 {
            return None;
        }
        let ascii = is_ascii_only();
        let ellipsis = if ascii { "..." } else { "…" };
        let first_line = self.pastes.get(&id)?.preview();
        let raw_preview = first_line.as_deref().unwrap_or("Paste content unavailable");
        let sanitized_preview = if ascii && raw_preview.ends_with('…') {
            Cow::Owned(format!("{}{ellipsis}", raw_preview.trim_end_matches('…')))
        } else {
            Cow::Borrowed(raw_preview)
        };
        let preview = truncate_to_width(&sanitized_preview, preview_width, ellipsis, false);
        let separator = if preview.is_empty() {
            ""
        } else if ascii {
            " | "
        } else {
            " · "
        };
        Some(format!("{hint}{separator}{preview} "))
    }

    pub(super) fn expand_paste_at_cursor(&mut self) -> bool {
        let Some((id, range)) = self.paste_marker_at_cursor() else {
            return false;
        };
        let Some(content) = self.pastes.get(&id).and_then(PasteContent::read) else {
            return true;
        };
        let content = content.into_owned();
        self.cancel_autocomplete();
        self.exit_history_browsing();
        self.last_action = None;
        self.push_undo_snapshot();
        let row = self.state.cursor_line;
        let line = &mut self.state.lines[row];
        let col = utf16_len(&line[..range.start]);
        let marker = line[range.clone()].to_owned();
        line.replace_range(range, "");
        self.set_cursor_col(col);
        self.remove_deleted_pastes(&marker);
        let col = self.state.cursor_col;
        self.insert_text_at_cursor_internal(&content);
        self.state.cursor_line = row;
        self.set_cursor_col(col);
        true
    }

    /// Drop paste entries whose last occurrence was removed by the current edit.
    pub(super) fn remove_deleted_pastes(&mut self, deleted: &str) {
        if self.pastes.is_empty() || !deleted.contains("[paste #") {
            return;
        }
        let mut removed: BTreeSet<_> = paste_markers(deleted)
            .map(|(id, _)| id)
            .filter(|id| self.pastes.contains_key(id))
            .collect();
        for (id, _) in self.state.lines.iter().flat_map(|line| paste_markers(line)) {
            removed.remove(&id);
        }
        if removed.is_empty() {
            return;
        }
        let removed: Vec<_> = removed.into_iter().collect();
        self.pastes = std::mem::take(&mut self.pastes)
            .into_iter()
            .filter_map(|(id, content)| {
                removed.binary_search(&id).is_err().then(|| {
                    let shift = removed.partition_point(|removed| *removed < id) as u64;
                    (id - shift, content)
                })
            })
            .collect();
        self.paste_counter = self.pastes.last_key_value().map_or(0, |(id, _)| *id);

        let cursor_line = &self.state.lines[self.state.cursor_line];
        let col = self.state.cursor_col;
        let before = renumber_paste_markers(&utf16_prefix(cursor_line, col), &removed);
        let after = renumber_paste_markers(&utf16_suffix(cursor_line, col), &removed);
        for (index, line) in self.state.lines.iter_mut().enumerate() {
            if index == self.state.cursor_line {
                *line = format!("{before}{after}");
            } else {
                *line = renumber_paste_markers(line, &removed);
            }
        }
        self.set_cursor_col(utf16_len(&before));
    }

    pub(super) fn handle_input_at(&mut self, now: Instant, mut data: &str) {
        self.poll_paste_timeout(now);
        loop {
            let (chunk, rest) = self.bracketed_paste.next_chunk(now, data);
            match chunk {
                PasteChunk::Data(text) => self.handle_key(text),
                PasteChunk::Paste(content) => {
                    self.jump_mode = None;
                    if !content.is_empty() {
                        self.handle_paste(&content);
                    }
                }
                PasteChunk::Pending => self.jump_mode = None,
            }
            if rest.is_empty() {
                break;
            }
            data = rest;
        }
    }

    pub(super) fn poll_paste_timeout(&mut self, now: Instant) {
        if let Some(content) = self.bracketed_paste.poll_timeout(now)
            && !content.is_empty()
        {
            self.handle_paste(&content);
        }
    }

    /// 展开 paste marker 后的文本（`getExpandedText()`）。
    ///
    /// 按 registry 中 id 升序逐个替换所有对应 marker；registry 里不存在的 id（手打的假
    /// marker）保持字面文本。顺序差异只在“某个粘贴内容里恰好含有另一个 marker 字面量”
    /// 时可见（见模块文档第 7 条）。
    pub fn get_expanded_text(&self) -> String {
        self.expand_paste_markers(&self.get_text())
    }

    /// Apply paste thresholds and return a diagnostic when a limit was clamped.
    pub fn set_paste_collapse_config(
        &mut self,
        mut config: PasteCollapseConfig,
    ) -> Option<&'static str> {
        let diagnostic = if config.max_lines <= 0 {
            Some("ui.paste.maxLines must be positive; using 1")
        } else if config.max_chars == 0 {
            Some("ui.paste.maxChars must be positive; using 1")
        } else {
            None
        };
        config.max_lines = config.max_lines.max(1);
        config.max_chars = config.max_chars.max(1);
        self.paste_collapse = config;
        diagnostic
    }

    /// Set the store for future collapsed pastes. Existing markers keep their own store.
    pub fn set_paste_store(&mut self, store: Option<Rc<PasteStore>>) {
        self.paste_store = store;
    }

    /// Look up a persistent key to save alongside a draft's display text.
    pub fn stored_paste_key(&self, id: u64) -> Option<&str> {
        match self.pastes.get(&id)? {
            PasteContent::Stored { key, .. } => Some(key),
            PasteContent::Inline(_) => None,
        }
    }

    /// Reassociate a paste marker with a saved content key after restoring a draft.
    pub fn register_stored_paste(&mut self, id: u64, key: String) -> bool {
        let Some(store) = self.paste_store.clone() else {
            return false;
        };
        if id == 0 || id == u64::MAX || self.pastes.contains_key(&id) {
            return false;
        }
        self.pastes.insert(
            id,
            PasteContent::Stored {
                store,
                key,
                preview: Rc::new(OnceCell::new()),
            },
        );
        self.paste_counter = self.paste_counter.max(id);
        true
    }

    /// Insert an attachment marker as one undoable edit and return its identifier.
    pub fn insert_image_attachment(&mut self, attachment: EditorImageAttachment) -> u64 {
        self.cancel_autocomplete();
        self.exit_history_browsing();
        self.last_action = None;
        self.push_undo_snapshot();
        self.image_counter += 1;
        let id = self.image_counter;
        self.images.insert(id, Rc::new(attachment));
        self.insert_text_at_cursor_internal(&format!("[Image #{id}]"));
        id
    }

    /// Return registered images whose markers are still present, in insertion order.
    pub fn get_image_attachments(&self) -> Vec<EditorImageAttachment> {
        static IMAGE_MARKER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\[Image #([1-9][0-9]*)\]").expect("image marker regex"));
        if self.images.is_empty() {
            return Vec::new();
        }
        let text = self.get_text();
        let ids: BTreeSet<_> = IMAGE_MARKER
            .captures_iter(&text)
            .filter_map(|capture| capture[1].parse::<u64>().ok())
            .collect();
        ids.into_iter()
            .filter_map(|id| self.images.get(&id).map(|image| image.as_ref().clone()))
            .collect()
    }

    /// Install an attachment-aware submit callback in place of the text-only callback.
    pub fn set_on_submit_with_images(&mut self, callback: Option<EditorImageSubmitCallback>) {
        self.on_submit_with_images = callback;
    }

    /// `handlePaste(pastedText)`。
    ///
    /// 处理顺序：解码 tmux popup 的 CSI-u Ctrl 序列（`ESC[<code>;5u` → 控制字符）→
    /// `normalize_text`（CRLF/CR/tab）→ 按 UTF-16 码元过滤不可打印字符（保留换行）→
    /// 若粘贴内容以 `/`、`~`、`.` 开头且光标前是词字符，前置一个空格（避免和前面的词粘连）
    /// → 折叠判断。
    ///
    /// 折叠阈值：按 `\n` 切分**超过 10 行**，或 UTF-16 长度**超过 1000**。折叠时内容存入
    /// 内部的 `pastes` 表（id 递增），光标处只插入 `[paste #id +N lines]`（行数形态，N 是
    /// 切分后的行数）或 `[paste #id N chars]`（字符数形态）；小粘贴直接插入。方法开头只
    /// push 一次撤销快照，因此一次粘贴是一个撤销单元。
    pub(super) fn handle_paste(&mut self, pasted_text: &str) {
        self.cancel_autocomplete();
        self.exit_history_browsing();
        self.last_action = None;

        self.push_undo_snapshot();

        // tmux popup 的 CSI-u Ctrl 序列解码。
        static CSI_U_CTRL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\x1b\[([0-9]+);5u").expect("CSI-u regex compiles"));
        let decoded_text = CSI_U_CTRL
            .replace_all(pasted_text, |captures: &regex::Captures<'_>| {
                let Some(code) = captures.get(1) else {
                    return captures[0].to_string();
                };
                let Ok(code) = code.as_str().parse::<u32>() else {
                    return captures[0].to_string();
                };
                if (97..=122).contains(&code) {
                    char::from_u32(code - 96)
                        .map(|ch| ch.to_string())
                        .unwrap_or_else(|| captures[0].to_string())
                } else if (65..=90).contains(&code) {
                    char::from_u32(code - 64)
                        .map(|ch| ch.to_string())
                        .unwrap_or_else(|| captures[0].to_string())
                } else {
                    captures[0].to_string()
                }
            })
            .into_owned();

        let clean_text = normalize_text(&decoded_text);

        // 过滤不可打印字符（保留换行）；JS `split("")` 是 UTF-16 码元粒度。
        let filtered_text = {
            let units = utf16_units(&clean_text);
            let kept: Vec<u16> = units
                .into_iter()
                .filter(|unit| *unit == 0x0A || *unit >= 0x20)
                .collect();
            units_to_string(&kept)
        };

        // 粘贴路径（以 /、~、. 开头）且光标前一个字符是词字符时，前置一个空格。
        let mut filtered_text = filtered_text;
        if filtered_text.starts_with(['/', '~', '.']) {
            let current_line = self
                .state
                .lines
                .get(self.state.cursor_line)
                .cloned()
                .unwrap_or_default();
            let char_before_cursor = if self.state.cursor_col > 0 {
                utf16_unit_at(&current_line, self.state.cursor_col - 1)
                    .and_then(|unit| char::from_u32(u32::from(unit)))
                    .map(|ch| ch.to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            if !char_before_cursor.is_empty() && is_word_character_js(&char_before_cursor) {
                filtered_text = format!(" {filtered_text}");
            }
        }

        let config = self.paste_collapse;
        if config.enabled {
            let lines = filtered_text.split('\n').count();
            let chars = utf16_len(&filtered_text);
            let over_line_limit = lines as u64 > config.max_lines as u64;
            if over_line_limit || chars as u64 > config.max_chars {
                let Some(next_id) = self.paste_counter.checked_add(1) else {
                    self.insert_text_at_cursor_internal(&filtered_text);
                    return;
                };
                self.paste_counter = next_id;
                let paste_id = self.paste_counter;
                let marker = if over_line_limit {
                    format!("[paste #{paste_id} +{lines} lines]")
                } else {
                    format!("[paste #{paste_id} {chars} chars]")
                };
                let content = match &self.paste_store {
                    Some(store) => PasteContent::Stored {
                        store: Rc::clone(store),
                        key: store.store(&filtered_text),
                        preview: Rc::new(OnceCell::from(Some(first_paste_line(&filtered_text)))),
                    },
                    None => PasteContent::Inline(filtered_text),
                };
                self.pastes.insert(paste_id, content);
                self.insert_text_at_cursor_internal(&marker);
                return;
            }
        }

        self.insert_text_at_cursor_internal(&filtered_text);
    }

    /// `expandPasteMarkers(text)`。
    ///
    /// 按 `pastes` 的键（BTreeMap，升序）逐个构造 `[paste #id ...]` 正则并替换。只对
    /// registry 中存在的 id 做替换；手打一个未注册 id 的相似文本保持原样（注意：手打的
    /// 文本如果恰好复用了已注册的 id，也会被展开——实现只认 id，不追踪文本来源）。
    pub(super) fn expand_paste_markers(&self, text: &str) -> String {
        let mut result = text.to_string();
        for (paste_id, paste_content) in &self.pastes {
            let pattern = format!(r"\[paste #{}( (\+[0-9]+ lines|[0-9]+ chars))?\]", paste_id);
            let Ok(regex) = Regex::new(&pattern) else {
                continue;
            };
            if !regex.is_match(&result) {
                continue;
            }
            let Some(content) = paste_content.read() else {
                continue;
            };
            result = regex
                .replace_all(&result, regex::NoExpand(&content))
                .into_owned();
        }
        result
    }
}
