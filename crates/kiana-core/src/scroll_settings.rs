//! Shared terminal scrolling preferences.

/// 滚动条可见性策略（TS `ScrollViewScrollbar`）。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ScrollViewScrollbar {
    /// 从不显示滚动条，也不为它预留内容列（默认）。
    #[default]
    Hidden,
    /// 内容高于视口时按需显示；滚动活动期间短暂可见，随后由隐藏定时器收起。
    Auto,
    /// 始终显示（视口高度大于 0 时），并在 `get_content_width` 中为它预留 1 列。
    Always,
}

/// 每个滚轮事件移动的行数，或 `"auto"` 表示按速度加速（TS `WheelScrollLines`）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WheelScrollLines {
    /// 固定行数；非有限值或小于 1 时按 1 处理。
    ///
    /// 实际使用 `floor` 后的整数部分，所以 `Fixed(2.9)` 每个事件移动 2 行。
    Fixed(f64),
    /// 按事件间隔自动加速；`accelerate` 为假时退化为每个事件 1 行。
    Auto,
}
