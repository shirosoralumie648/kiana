//! Resolve overlay geometry against the terminal dimensions.

use super::{OverlayAnchor, OverlayMarginValue, OverlayOptions, SizeValue};

/// overlay 布局解析结果（TS `resolveOverlayLayout` 的返回值）。
///
/// TS 全是 `number`（f64），并且绝对值的 `width`/`row`/`col` 与小数 `offsetX`/`offsetY`
/// 会**保留小数**（只有百分比走 `Math.floor`）。Rust 侧同样用 f64 保存几何；调用方在把
/// 它用于 `Array.prototype.slice` 语义（`maxHeight`）或下标/列宽时再按 TS 规则取整：
/// `maxHeight` 走 `Math.trunc`（`slice` 会 ToIntegerOrInfinity），`row`/`col`/`width`
/// 在下标/列运算里同样向零取整（[`ResolvedOverlayLayout::truncated`] 提供统一入口）。
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedOverlayLayout {
    /// 列宽（单元格，可能带小数）。
    pub width: f64,
    /// 行号（已夹回上下边距内，保留小数）。
    pub row: f64,
    /// 列号（已夹回左右边距内，保留小数）。
    pub col: f64,
    /// 解析并夹取后的高度上限；`None` 表示调用方没有设置 `max_height`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_height: Option<f64>,
}

impl ResolvedOverlayLayout {
    /// 用于矩阵下标/列宽截断的几何（JS 的 `ToIntegerOrInfinity` = 向零取整）。
    pub fn truncated(&self) -> (usize, isize, usize, Option<usize>) {
        let to_index = |value: f64| -> usize {
            if !value.is_finite() || value <= 0.0 {
                0
            } else {
                value.trunc() as usize
            }
        };
        let col = if self.col.is_finite() {
            self.col.trunc() as isize
        } else {
            0
        };
        (
            to_index(self.width),
            col,
            to_index(self.row),
            self.max_height.map(to_index),
        )
    }
}

fn margin_values(options: Option<&OverlayOptions>) -> (f64, f64, f64, f64) {
    let margin = options.and_then(|options| options.margin);
    let (top, right, bottom, left) = match margin {
        Some(OverlayMarginValue::All(value)) => (value, value, value, value),
        Some(OverlayMarginValue::Sides(sides)) => (
            sides.top.unwrap_or(0.0),
            sides.right.unwrap_or(0.0),
            sides.bottom.unwrap_or(0.0),
            sides.left.unwrap_or(0.0),
        ),
        None => (0.0, 0.0, 0.0, 0.0),
    };
    (top.max(0.0), right.max(0.0), bottom.max(0.0), left.max(0.0))
}

fn resolve_anchor_row(
    anchor: OverlayAnchor,
    height: f64,
    avail_height: f64,
    margin_top: f64,
) -> f64 {
    match anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::TopCenter | OverlayAnchor::TopRight => margin_top,
        OverlayAnchor::BottomLeft | OverlayAnchor::BottomCenter | OverlayAnchor::BottomRight => {
            margin_top + avail_height - height
        }
        OverlayAnchor::LeftCenter | OverlayAnchor::Center | OverlayAnchor::RightCenter => {
            margin_top + ((avail_height - height) / 2.0).floor()
        }
    }
}

fn resolve_anchor_col(
    anchor: OverlayAnchor,
    width: f64,
    avail_width: f64,
    margin_left: f64,
) -> f64 {
    match anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::LeftCenter | OverlayAnchor::BottomLeft => {
            margin_left
        }
        OverlayAnchor::TopRight | OverlayAnchor::RightCenter | OverlayAnchor::BottomRight => {
            margin_left + avail_width - width
        }
        OverlayAnchor::TopCenter | OverlayAnchor::Center | OverlayAnchor::BottomCenter => {
            margin_left + ((avail_width - width) / 2.0).floor()
        }
    }
}

/// `resolveOverlayLayout(options, overlayHeight, termWidth, termHeight)`。
///
/// 语义（全部用 f64 保留 TS 的小数）：
/// - 可用区域 = 终端尺寸减去四边 margin，宽高各自至少为 1；
/// - 宽度：`width` 解析（百分比按终端宽）→ `min_width` 下限 → 夹到 `[1, 可用宽度]`；
///   未指定时取 `min(80, 可用宽度)`；
/// - 高度：`max_height` 解析后夹到 `[1, 可用高度]`；实际渲染高度取
///   `min(overlayHeight, max_height)`；
/// - 位置：显式 `row`/`col` 优先（百分比相对"可用空间减去 overlay 尺寸"后的余量，向下
///   取整），否则用锚点；之后叠加 offset，最后夹回边距内；
/// - 返回值保留小数，取整由调用方按使用场景完成（[`ResolvedOverlayLayout::truncated`]
///   提供统一入口）。
pub fn resolve_overlay_layout(
    options: Option<&OverlayOptions>,
    overlay_height: usize,
    term_width: usize,
    term_height: usize,
) -> ResolvedOverlayLayout {
    let (margin_top, margin_right, margin_bottom, margin_left) = margin_values(options);
    let term_width = term_width as f64;
    let term_height = term_height as f64;
    let avail_width = (term_width - margin_left - margin_right).max(1.0);
    let avail_height = (term_height - margin_top - margin_bottom).max(1.0);

    let width = options
        .and_then(|options| options.width)
        .map(|value| value.resolve(term_width))
        .unwrap_or_else(|| 80.0f64.min(avail_width));
    let width = match options.and_then(|options| options.min_width) {
        Some(min_width) => width.max(min_width),
        None => width,
    };
    let width = width.max(1.0).min(avail_width);

    let max_height = options
        .and_then(|options| options.max_height)
        .map(|value| value.resolve(term_height))
        .map(|value| value.max(1.0).min(avail_height));

    let effective_height = match max_height {
        Some(max_height) => (overlay_height as f64).min(max_height),
        None => overlay_height as f64,
    };

    let anchor = options
        .and_then(|options| options.anchor)
        .unwrap_or(OverlayAnchor::Center);

    let mut row = match options.and_then(|options| options.row) {
        // 百分比：0% = 顶部，100% = 底部（overlay 保持在界内）。
        //
        // 运算顺序固定（`tui.ts:1272-1275`）：先 `parseFloat(p) / 100` 再乘，最后
        // `Math.floor`。写成 `maxRow * percent / 100.0` 会在浮点上多舍入一次——例如
        // `50 * 0.58` 在 JS 里是 28.999999999999996（floor 28），而 `50 * 58 / 100` 恰好是 29。
        Some(SizeValue::Percent(percent)) => {
            let max_row = (avail_height - effective_height).max(0.0);
            margin_top + (max_row * (percent / 100.0)).floor()
        }
        Some(SizeValue::Absolute(value)) => value,
        None => resolve_anchor_row(anchor, effective_height, avail_height, margin_top),
    };
    let mut col = match options.and_then(|options| options.col) {
        Some(SizeValue::Percent(percent)) => {
            let max_col = (avail_width - width).max(0.0);
            margin_left + (max_col * (percent / 100.0)).floor()
        }
        Some(SizeValue::Absolute(value)) => value,
        None => resolve_anchor_col(anchor, width, avail_width, margin_left),
    };

    if let Some(offset_y) = options.and_then(|options| options.offset_y) {
        row += offset_y;
    }
    if let Some(offset_x) = options.and_then(|options| options.offset_x) {
        col += offset_x;
    }

    row = margin_top.max(row.min(term_height - margin_bottom - effective_height));
    col = margin_left.max(col.min(term_width - margin_right - width));

    ResolvedOverlayLayout {
        width,
        row,
        col,
        max_height,
    }
}
