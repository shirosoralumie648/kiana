//! 根据终端显示宽度和词边界将逻辑行切成显示块。
//! 保留每个文本块在原逻辑行中的 UTF-16 偏移。

use crate::text::{cjk_break_matches, get_grapheme_segmenter, is_whitespace_char, visible_width};

use super::segments::is_paste_marker;
use super::utf16::{utf16_len, utf16_slice, utf16_suffix};
use super::{TextChunk, TextSegment};

// ============================================================================
// wordWrapLine
// ============================================================================

/// 把一行按词边界切成若干块（`wordWrapLine`）。
///
/// - `line` 为空或 `max_width == 0` → 单个空块（`start_index = end_index = 0`）。
/// - 整行可见宽度不超过 `max_width` → 原样一块（`end_index` 是 UTF-16 长度）。
/// - `pre_segmented` 提供时使用调用方的字素段（可含 paste marker 合并段），否则用
///   `Intl.Segmenter` 等价物。
///
/// 宽度按 [`visible_width`]（终端列数）计算，偏移一律是 UTF-16。断行优先在“换行机会”
/// 处（空白之后，或相邻字符一侧是 CJK），没有机会时才在当前位置强制断开；连续空白只在
/// 最后一个空白之后断开。返回值满足 [`TextChunk`] 的“首尾相接”不变量。
///
/// `pre_segmented` 必须是 `line` 的字素分段（`index` 为 UTF-16、升序）；本函数不校验，
/// 分段与文本不一致时切出的块会和原文对不上。
/// 如果单个字素宽于 `max_width`，该字素会作为一个超宽块保留。终端渲染层负责按视口宽度裁切。
/// `max_width == 0` 返回一个空块。
pub fn word_wrap_line(
    line: &str,
    max_width: usize,
    pre_segmented: Option<&[TextSegment]>,
) -> Vec<TextChunk> {
    if line.is_empty() || max_width == 0 {
        return vec![TextChunk::new(String::new(), 0, 0)];
    }

    let line_width = visible_width(line);
    if line_width <= max_width {
        return vec![TextChunk::new(line.to_string(), 0, utf16_len(line))];
    }

    let owned_segments: Vec<TextSegment>;
    let segments: &[TextSegment] = match pre_segmented {
        Some(segments) => segments,
        None => {
            owned_segments = get_grapheme_segmenter()
                .segment(line)
                .map(|segment| TextSegment {
                    segment: segment.segment.to_string(),
                    index: segment.index,
                })
                .collect();
            &owned_segments
        }
    };

    let mut chunks: Vec<TextChunk> = Vec::new();
    // `chunk_start` 是当前未完成块在原行中的起点，`current_width` 是
    // `chunk_start..当前段起点` 的可见宽度（不包含正在处理的段）。
    let mut current_width = 0usize;
    let mut chunk_start = 0usize;
    let mut wrap_opp_index: Option<usize> = None;
    let mut wrap_opp_width = 0usize;

    for (i, seg) in segments.iter().enumerate() {
        let grapheme = seg.segment.as_str();
        let g_width = visible_width(grapheme);
        let char_index = seg.index;
        let is_ws = !is_paste_marker(grapheme) && is_whitespace_char(grapheme);

        // 前进之前的溢出检查：current_width 尚未计入当前段，所以回退判定用
        // `current_width - wrap_opp_width + g_width` 表示“从最后换行机会起能否放下当前段”。
        if current_width + g_width > max_width {
            if let Some(opp_index) = wrap_opp_index
                && current_width.saturating_sub(wrap_opp_width) + g_width <= max_width
            {
                // 回退到最后一个换行机会。
                chunks.push(TextChunk::new(
                    utf16_slice(line, chunk_start, opp_index),
                    chunk_start,
                    opp_index,
                ));
                chunk_start = opp_index;
                current_width -= wrap_opp_width;
            } else if chunk_start < char_index {
                // 没有可用换行机会：强制在当前位置断行。
                chunks.push(TextChunk::new(
                    utf16_slice(line, chunk_start, char_index),
                    chunk_start,
                    char_index,
                ));
                chunk_start = char_index;
                current_width = 0;
            }
            wrap_opp_index = None;
        }

        if g_width > max_width {
            // 单个原子段比整行还宽（例如窄终端里的 paste marker）：递归按字素切分。
            let mut sub_segments = get_grapheme_segmenter().segment(grapheme);
            let is_single_grapheme = sub_segments.next().is_some() && sub_segments.next().is_none();
            if is_single_grapheme {
                // 宽字符和 emoji 无法拆成可显示的单列片段。保留原文，避免终端缩窄时崩溃。
                current_width += g_width;
                continue;
            }
            let sub_chunks = word_wrap_line(grapheme, max_width, None);
            for sub in &sub_chunks[..sub_chunks.len() - 1] {
                chunks.push(TextChunk::new(
                    sub.text.clone(),
                    char_index + sub.start_index,
                    char_index + sub.end_index,
                ));
            }
            let last = sub_chunks.last().expect("non-empty");
            chunk_start = char_index + last.start_index;
            current_width = visible_width(&last.text);
            wrap_opp_index = None;
            continue;
        }

        current_width += g_width;

        // 记录换行机会：空白后接非空白（连续空白合并，断点在最后一个空白之后），
        // 或任一侧是 CJK（CJK 允许任意相邻字符间断行）。断点记在 `next.index`，即在
        // 下一个段之前切开，当前空白留在上一块里。
        let next = segments.get(i + 1);
        if is_ws
            && let Some(next) = next
            && (is_paste_marker(&next.segment) || !is_whitespace_char(&next.segment))
        {
            wrap_opp_index = Some(next.index);
            wrap_opp_width = current_width;
        } else if !is_ws
            && let Some(next) = next
            && !is_whitespace_char(&next.segment)
        {
            let is_cjk = !is_paste_marker(grapheme) && cjk_break_matches(grapheme);
            let next_is_cjk = !is_paste_marker(&next.segment) && cjk_break_matches(&next.segment);
            if is_cjk || next_is_cjk {
                wrap_opp_index = Some(next.index);
                wrap_opp_width = current_width;
            }
        }
    }

    // 收尾块覆盖到行尾；在 `pre_segmented` 与文本一致的前提下，原行非空时它一定非空
    // （每次切分都把 chunk_start 推进到下一个段的起点，而末尾段不会再产生换行机会）。
    chunks.push(TextChunk::new(
        utf16_suffix(line, chunk_start),
        chunk_start,
        utf16_len(line),
    ));

    chunks
}
