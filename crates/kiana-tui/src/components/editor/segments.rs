//! 识别粘贴标记，并按字素和单词切分编辑器文本。
//! 为按词或按行的移动和删除保留粘贴标记的原子性。

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::text::{
    PushOptions, WordNavigationOptions, WordSegment, find_word_backward, find_word_forward,
    get_grapheme_segmenter, get_word_segments,
};

use super::utf16::{utf16_len, utf16_prefix, utf16_slice, utf16_suffix};
use super::{Editor, LastAction, TextSegment};

// ============================================================================
// Paste marker
// ============================================================================

/// 匹配 `[paste #1 +123 lines]` / `[paste #2 1234 chars]` 的全局正则。
///
/// JS 的 `\d` 是 ASCII `[0-9]`，Rust `regex` 的 `\d` 是 Unicode 数字类，因此显式写 `[0-9]`。
/// 用 `captures_iter` 时按出现顺序产生**互不重叠**的匹配，[`marker_spans`] 依赖这一点。
static PASTE_MARKER_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[paste #([0-9]+)( (\+[0-9]+ lines|[0-9]+ chars))?\]")
        .expect("PASTE_MARKER_REGEX compiles")
});

/// 单段版本（`PASTE_MARKER_SINGLE`）。
static PASTE_MARKER_SINGLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[paste #([0-9]+)( (\+[0-9]+ lines|[0-9]+ chars))?\]$")
        .expect("PASTE_MARKER_SINGLE compiles")
});

/// 判断一个段是否是 paste marker（即被 `segmentWithMarkers` 合并过的整段）。
///
/// 先要求 UTF-16 长度至少 10：最短的合法 marker `[paste #1]` 正好 10 个码元（TS 的
/// `isPasteMarker` 同样先检查长度，见 `docs/wiki/reference/spec/tui-components.md` §2.15.2）。
pub(super) fn is_paste_marker(segment: &str) -> bool {
    utf16_len(segment) >= 10 && PASTE_MARKER_SINGLE.is_match(segment)
}

/// `segmentWithMarkers`：把落在有效 paste marker 区间内的基础段合并成一个原子段。
///
/// `base` 返回按 `index` 升序的基础段（字素或词）。marker 的 id 不在 `valid_ids` 中时
/// 按普通文本处理。`base` 的索引必须与 `text` 的 UTF-16 偏移一致；本函数不校验。
///
/// 合并用一个只前进的 marker 游标：基础段和 marker 都按起点升序，因此单次线性扫描即可
/// （`marker_index` 从不回退）。
fn merge_markers<F>(text: &str, valid_ids: &[u64], base: F) -> Vec<TextSegment>
where
    F: FnOnce() -> Vec<(String, usize)>,
{
    // 快速路径：没有有效 id 或文本里没有 marker 前缀。
    if valid_ids.is_empty() || !text.contains("[paste #") {
        return base().into_iter().map(segment_from_pair).collect();
    }

    let markers = marker_spans(text, valid_ids);
    if markers.is_empty() {
        return base().into_iter().map(segment_from_pair).collect();
    }

    let base_segments = base();
    let mut result: Vec<TextSegment> = Vec::with_capacity(base_segments.len());
    let mut marker_index = 0usize;

    for (segment, index) in base_segments {
        // 跳过已经完全位于当前基础段之前的 marker；基础段升序遍历，游标无需回退。
        while marker_index < markers.len() && markers[marker_index].1 <= index {
            marker_index += 1;
        }
        let marker = markers.get(marker_index).copied();

        if let Some((start, end)) = marker
            && index >= start
            && index < end
        {
            // 段落在 marker 内：只有 marker 的首段产出合并段，其余丢弃。
            if index == start {
                result.push(TextSegment {
                    segment: utf16_slice(text, start, end),
                    index: start,
                });
            }
        } else {
            result.push(TextSegment { segment, index });
        }
    }

    result
}

fn segment_from_pair((segment, index): (String, usize)) -> TextSegment {
    TextSegment { segment, index }
}

/// Renumber markers by the number of removed identifiers below them.
/// The removed identifiers must be sorted and unique.
pub(super) fn renumber_paste_markers(line: &str, removed_ids: &[u64]) -> String {
    PASTE_MARKER_REGEX
        .replace_all(line, |captures: &regex::Captures<'_>| {
            let Some(whole) = captures.get(0) else {
                return String::new();
            };
            let Some(id) = captures
                .get(1)
                .and_then(|id| id.as_str().parse::<u64>().ok())
            else {
                return whole.as_str().to_string();
            };
            let shift = removed_ids.partition_point(|removed| *removed < id) as u64;
            if shift == 0 {
                return whole.as_str().to_string();
            }
            let suffix = captures.get(2).map_or("", |group| group.as_str());
            format!("[paste #{}{suffix}]", id - shift)
        })
        .into_owned()
}

pub(super) fn paste_markers(text: &str) -> impl Iterator<Item = (u64, Range<usize>)> + '_ {
    PASTE_MARKER_REGEX
        .captures_iter(text)
        .filter_map(|captures| {
            let id = captures.get(1)?.as_str().parse().ok()?;
            Some((id, captures.get(0)?.range()))
        })
}

/// 找出文本里所有 id ∈ `valid_ids` 的 marker 区间（UTF-16 偏移）。
///
/// 返回按起点升序、互不重叠的 `(start, end)`（半开区间）；`end` 是 marker 最后一个码元
/// 之后。id 不在 `valid_ids` 里的匹配被跳过，因此手打的假 marker 不会变成原子段。
fn marker_spans(text: &str, valid_ids: &[u64]) -> Vec<(usize, usize)> {
    let mut markers: Vec<(usize, usize)> = Vec::new();
    for captures in PASTE_MARKER_REGEX.captures_iter(text) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        let Some(id) = captures.get(1) else {
            continue;
        };
        let Ok(id) = id.as_str().parse::<u64>() else {
            continue;
        };
        if !valid_ids.contains(&id) {
            continue;
        }
        let start = utf16_len(&text[..whole.start()]);
        let end = start + utf16_len(whole.as_str());
        markers.push((start, end));
    }
    markers
}

impl Editor {
    // ------------------------------------------------------------------
    // 分段（marker 感知）
    // ------------------------------------------------------------------

    /// `validPasteIds()`。
    fn valid_paste_ids(&self) -> Vec<u64> {
        self.pastes.keys().copied().collect()
    }

    /// `segment(text, "grapheme")`：marker 感知的字素段。
    ///
    /// 有效 marker（id 在 `pastes` 里）覆盖的区间会合并成一个原子段，供光标移动/删除/换行
    /// 使用；`index` 是 UTF-16 偏移。文本里没有有效 marker 时直接返回底层字素分段。
    pub(super) fn segment_graphemes(&self, text: &str) -> Vec<TextSegment> {
        let valid_ids = self.valid_paste_ids();
        merge_markers(text, &valid_ids, || {
            get_grapheme_segmenter()
                .segment(text)
                .map(|segment| (segment.segment.to_string(), segment.index))
                .collect()
        })
    }

    /// `segment(text, "word")`：marker 感知的词段（供
    /// [`find_word_backward`]/[`find_word_forward`] 使用）。
    ///
    /// 有效 marker 合并成 `is_word_like: false` 的单个段，`find_word_*` 通过
    /// `is_atomic_segment` 把它整体跳过；其它段保留 `get_word_segments` 的结果。
    fn segment_word_segments(&self, text: &str) -> Vec<WordSegment> {
        let valid_ids = self.valid_paste_ids();
        let base = get_word_segments(text);
        if valid_ids.is_empty() || !text.contains("[paste #") {
            return base;
        }
        let markers = marker_spans(text, &valid_ids);
        if markers.is_empty() {
            return base;
        }

        let mut result: Vec<WordSegment> = Vec::with_capacity(base.len());
        let mut marker_index = 0usize;
        for segment in base {
            while marker_index < markers.len() && markers[marker_index].1 <= segment.index {
                marker_index += 1;
            }
            let marker = markers.get(marker_index).copied();
            if let Some((start, end)) = marker
                && segment.index >= start
                && segment.index < end
            {
                if segment.index == start {
                    result.push(WordSegment {
                        segment: utf16_slice(text, start, end),
                        index: start,
                        input: text.to_string(),
                        is_word_like: false,
                    });
                }
            } else {
                result.push(segment);
            }
        }
        result
    }

    /// `deleteToStartOfLine()`。
    ///
    /// 删除光标到行首的内容；已经在行首时改为与上一行合并（kill ring 里记录 `"\n"`）。
    /// 删除内容以 `prepend: true` 加入 kill ring，若上一次动作也是 kill 则与上一条累积，
    /// 因此连续 Ctrl+U 会合成一个条目。
    pub(super) fn delete_to_start_of_line(&mut self) {
        self.exit_history_browsing();

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        if self.state.cursor_col > 0 {
            self.push_undo_snapshot();

            let deleted_text = utf16_prefix(&current_line, self.state.cursor_col);
            let killed = self.expand_paste_markers(&deleted_text);
            let accumulate = self.last_action == Some(LastAction::Kill);
            self.kill_ring.push(
                &killed,
                PushOptions {
                    prepend: true,
                    accumulate,
                },
            );
            self.last_action = Some(LastAction::Kill);

            self.state.lines[self.state.cursor_line] =
                utf16_suffix(&current_line, self.state.cursor_col);
            self.set_cursor_col(0);
            self.remove_deleted_pastes(&deleted_text);
        } else if self.state.cursor_line > 0 {
            self.push_undo_snapshot();

            let accumulate = self.last_action == Some(LastAction::Kill);
            self.kill_ring.push(
                "\n",
                PushOptions {
                    prepend: true,
                    accumulate,
                },
            );
            self.last_action = Some(LastAction::Kill);

            let previous_line = self
                .state
                .lines
                .get(self.state.cursor_line - 1)
                .cloned()
                .unwrap_or_default();
            self.state.lines[self.state.cursor_line - 1] = format!("{previous_line}{current_line}");
            self.state.lines.remove(self.state.cursor_line);
            self.state.cursor_line -= 1;
            let col = utf16_len(&previous_line);
            self.set_cursor_col(col);
        }

        self.emit_change();
    }

    /// `deleteToEndOfLine()`。
    ///
    /// 删除光标到行尾的内容；已在行尾时改为与下一行合并（记录 `"\n"`）。内容以
    /// `prepend: false` 加入 kill ring，连续 kill 时追加到上一条末尾。
    pub(super) fn delete_to_end_of_line(&mut self) {
        self.exit_history_browsing();

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        if self.state.cursor_col < utf16_len(&current_line) {
            self.push_undo_snapshot();

            let deleted_text = utf16_suffix(&current_line, self.state.cursor_col);
            let killed = self.expand_paste_markers(&deleted_text);
            let accumulate = self.last_action == Some(LastAction::Kill);
            self.kill_ring.push(
                &killed,
                PushOptions {
                    prepend: false,
                    accumulate,
                },
            );
            self.last_action = Some(LastAction::Kill);

            self.state.lines[self.state.cursor_line] =
                utf16_prefix(&current_line, self.state.cursor_col);
            self.remove_deleted_pastes(&deleted_text);
        } else if self.state.cursor_line < self.state.lines.len() - 1 {
            self.push_undo_snapshot();

            let accumulate = self.last_action == Some(LastAction::Kill);
            self.kill_ring.push(
                "\n",
                PushOptions {
                    prepend: false,
                    accumulate,
                },
            );
            self.last_action = Some(LastAction::Kill);

            let next_line = self
                .state
                .lines
                .get(self.state.cursor_line + 1)
                .cloned()
                .unwrap_or_default();
            self.state.lines[self.state.cursor_line] = format!("{current_line}{next_line}");
            self.state.lines.remove(self.state.cursor_line + 1);
        }

        self.emit_change();
    }

    /// `deleteWordBackwards()`。
    ///
    /// 用 [`find_word_backward`] 求删除起点（marker 是原子段），把区间内容以
    /// `prepend: true` 放进 kill ring；光标在行首时退化为与上一行合并。删除后光标移到
    /// 删除起点。
    pub(super) fn delete_word_backwards(&mut self) {
        self.exit_history_browsing();

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        if self.state.cursor_col == 0 {
            if self.state.cursor_line > 0 {
                self.push_undo_snapshot();

                let accumulate = self.last_action == Some(LastAction::Kill);
                self.kill_ring.push(
                    "\n",
                    PushOptions {
                        prepend: true,
                        accumulate,
                    },
                );
                self.last_action = Some(LastAction::Kill);

                let previous_line = self
                    .state
                    .lines
                    .get(self.state.cursor_line - 1)
                    .cloned()
                    .unwrap_or_default();
                self.state.lines[self.state.cursor_line - 1] =
                    format!("{previous_line}{current_line}");
                self.state.lines.remove(self.state.cursor_line);
                self.state.cursor_line -= 1;
                let col = utf16_len(&previous_line);
                self.set_cursor_col(col);
            }
        } else {
            self.push_undo_snapshot();

            let was_kill = self.last_action == Some(LastAction::Kill);

            let old_cursor_col = self.state.cursor_col;
            self.move_word_backwards();
            let delete_from = self.state.cursor_col;
            self.set_cursor_col(old_cursor_col);

            let deleted_text = utf16_slice(&current_line, delete_from, self.state.cursor_col);
            let killed = self.expand_paste_markers(&deleted_text);
            self.kill_ring.push(
                &killed,
                PushOptions {
                    prepend: true,
                    accumulate: was_kill,
                },
            );
            self.last_action = Some(LastAction::Kill);

            self.state.lines[self.state.cursor_line] = format!(
                "{}{}",
                utf16_prefix(&current_line, delete_from),
                utf16_suffix(&current_line, self.state.cursor_col)
            );
            self.set_cursor_col(delete_from);
            self.remove_deleted_pastes(&deleted_text);
        }

        self.emit_change();
    }

    /// `deleteWordForward()`。
    ///
    /// 用 [`find_word_forward`] 求删除终点，内容以 `prepend: false` 追加到 kill ring；光标
    /// 已在行尾时改为与下一行合并。与 Backspace 版不同，这里删完光标停在原处。
    pub(super) fn delete_word_forward(&mut self) {
        self.exit_history_browsing();

        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        if self.state.cursor_col >= utf16_len(&current_line) {
            if self.state.cursor_line < self.state.lines.len() - 1 {
                self.push_undo_snapshot();

                let accumulate = self.last_action == Some(LastAction::Kill);
                self.kill_ring.push(
                    "\n",
                    PushOptions {
                        prepend: false,
                        accumulate,
                    },
                );
                self.last_action = Some(LastAction::Kill);

                let next_line = self
                    .state
                    .lines
                    .get(self.state.cursor_line + 1)
                    .cloned()
                    .unwrap_or_default();
                self.state.lines[self.state.cursor_line] = format!("{current_line}{next_line}");
                self.state.lines.remove(self.state.cursor_line + 1);
            }
        } else {
            self.push_undo_snapshot();

            let was_kill = self.last_action == Some(LastAction::Kill);

            let old_cursor_col = self.state.cursor_col;
            self.move_word_forwards();
            let delete_to = self.state.cursor_col;
            self.set_cursor_col(old_cursor_col);

            let deleted_text = utf16_slice(&current_line, self.state.cursor_col, delete_to);
            let killed = self.expand_paste_markers(&deleted_text);
            self.kill_ring.push(
                &killed,
                PushOptions {
                    prepend: false,
                    accumulate: was_kill,
                },
            );
            self.last_action = Some(LastAction::Kill);

            self.state.lines[self.state.cursor_line] = format!(
                "{}{}",
                utf16_prefix(&current_line, self.state.cursor_col),
                utf16_suffix(&current_line, delete_to)
            );
            self.remove_deleted_pastes(&deleted_text);
        }

        self.emit_change();
    }

    /// `moveWordBackwards()`（编辑器版本：跨行 + paste marker 原子）。
    ///
    /// 行首时直接跳到上一行行尾；否则把 `is_paste_marker` 作为原子段交给
    /// [`find_word_backward`]，让 Ctrl+Left 把 marker 当作整体跳过，而不是停在它内部
    /// （前提是光标本身在 marker 之外）。
    pub(super) fn move_word_backwards(&mut self) {
        self.last_action = None;
        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        if self.state.cursor_col == 0 {
            if self.state.cursor_line > 0 {
                self.state.cursor_line -= 1;
                let prev_line = self
                    .state
                    .lines
                    .get(self.state.cursor_line)
                    .cloned()
                    .unwrap_or_default();
                let col = utf16_len(&prev_line);
                self.set_cursor_col(col);
            }
            return;
        }

        let new_col = {
            let segment_fn = |text: &str| self.segment_word_segments(text);
            let options = WordNavigationOptions {
                segment: Some(&segment_fn),
                is_atomic_segment: Some(&is_paste_marker),
            };
            find_word_backward(&current_line, self.state.cursor_col, Some(&options))
        };
        self.set_cursor_col(new_col);
    }

    /// `moveWordForwards()`（编辑器版本：跨行 + paste marker 原子）。
    ///
    /// 行尾时跳到下一行行首；否则用 [`find_word_forward`]，marker 作为整体跳过。
    pub(super) fn move_word_forwards(&mut self) {
        self.last_action = None;
        let current_line = self
            .state
            .lines
            .get(self.state.cursor_line)
            .cloned()
            .unwrap_or_default();

        if self.state.cursor_col >= utf16_len(&current_line) {
            if self.state.cursor_line < self.state.lines.len() - 1 {
                self.state.cursor_line += 1;
                self.set_cursor_col(0);
            }
            return;
        }

        let new_col = {
            let segment_fn = |text: &str| self.segment_word_segments(text);
            let options = WordNavigationOptions {
                segment: Some(&segment_fn),
                is_atomic_segment: Some(&is_paste_marker),
            };
            find_word_forward(&current_line, self.state.cursor_col, Some(&options))
        };
        self.set_cursor_col(new_col);
    }
}
