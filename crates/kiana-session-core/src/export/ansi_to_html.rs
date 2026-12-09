//! core/export-html/ansi-to-html.ts。
//!
//! 把终端 ANSI SGR 颜色/样式转成带内联样式的 HTML。支持：
//!
//! - 标准前景色（30-37）与亮色变体（90-97）；
//! - 标准背景色（40-47）与亮色变体（100-107）；
//! - 256 色调色板（`38;5;N` / `48;5;N`）；
//! - RGB 真彩色（`38;2;R;G;B` / `48;2;R;G;B`）；
//! - 文本样式：bold（1）、dim（2）、italic（3）、underline（4）、reset（0）。
//!
//! 只识别以 `m` 结尾的 SGR 序列（`ESC [` + `[0-9;]*` + `m`）；其它 CSI/OSC 序列与
//! 普通文本一样按字面量转义。扫描按字节进行：ESC、`[`、数字与 `;` 都是 ASCII，
//! 因此切片边界总是合法的 UTF-8 边界。
//!
//! # 为什么需要这个模块
//!
//! HTML 导出里的工具区来自 TUI 组件的 ANSI 输出：组件
//! 只会产出带转义序列的文本行，浏览器不识别 ANSI。本模块把这个中间表示转成带内联
//! `style` 的 HTML，最终由 `index` 放进 `renderedTools` 载荷。
//!
//! # 一次转换的执行顺序
//!
//! 1. 按字节扫描，只有 `ESC [` 开始、由数字/`;` 组成、以 `m` 结尾的序列才被识别；
//! 2. 命中时先把上一段普通文本做 HTML 转义写出（`&`、`<`、`>`、`"`、`'`）；
//! 3. 关闭当前 `<span>`，把参数应用到 `TextStyle`，若仍有样式则开一个新 `<span>`；
//! 4. 扫描结束后写出剩余文本，并闭合仍未关闭的 span。
//!
//! 每个 SGR 序列都会“关旧 span、开新 span”，即使样式没有变化，因此
//! `ESC[31mESC[32mX` 会留下一个空的红色 span（`tests/ansi_to_html.rs` 明确断言）。
//!
//! # 导出 HTML 的稳定表示
//!
//! 颜色值的数字解析沿用既有导出规则，以保持同一 ANSI 内容的 HTML 呈现：
//! `parseInt` 只取前导十进制数字、`Number::toString`（本模块的 `js_number_to_string`）
//! 以及 `toString(16).padStart(2, "0")`（只补零、从不截断）。内联 CSS 的属性顺序
//! （color、background-color、font-weight、opacity、font-style、text-decoration）
//! 也是输出的一部分，不能按 CSS 习惯重排。
//!
//! # 边界
//!
//! 纯字符串变换，不返回 `Result` 也不会 panic：无法识别的 CSI/OSC、孤立的 `ESC`
//! 都作为普通文本保留（仅做 HTML 特殊字符转义）。写入 `style` 属性的值要么来自固定
//! 调色板，要么由数字格式化得到（不含引号、尖括号等 HTML 元字符），因此不需要再转义。

mod render;
mod style;

pub use render::{ansi_lines_to_html, ansi_to_html, strip_sgr};
pub(crate) use style::js_number_to_string;
