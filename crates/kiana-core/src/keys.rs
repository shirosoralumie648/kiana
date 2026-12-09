//! keys.ts / native-modifiers.ts。
//!
//! 终端按键输入处理：同时支持 legacy 序列与 Kitty keyboard protocol
//! （<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>）。
//!
//! 符号键也受支持，但部分 ctrl+符号 与 ASCII 码重叠（例如 ctrl+[ = ESC），
//! 见 <https://sw.kovidgoyal.net/kitty/keyboard-protocol/#legacy-ctrl-mapping-of-ascii-keys>。
//! 这些组合仍可用于 ctrl+shift。
//!
//! API：
//! - [`matches_key`]：判断输入是否匹配键标识符；
//! - [`parse_key`]：解析输入并返回键标识符；
//! - [`Key`]：构造键标识符的辅助常量/函数；
//! - [`set_kitty_protocol_active`] / [`is_kitty_protocol_active`]：Kitty 协议状态（线程级）。
//!
//! `native-modifiers.ts` 的实现落在 [`crate::native`]；本文件保留其再导出面。
//!
//! # 为什么需要这个模块
//!
//! 同一次按键在不同终端、不同协商结果下会变成不同的字节序列：老式终端发 legacy 序列
//! （方向键 `\x1b[A`、Ctrl+C 的 `\x03`），Kitty keyboard protocol 或 xterm
//! modifyOtherKeys 则发带修饰符/事件类型的 CSI 序列（`\x1b[99;5u`、`\x1b[27;5;99~`）。
//! 上层只关心“这是不是绑定里写的 `ctrl+c`”，因此本模块把各种编码统一成字符串键标识符，
//! 并提供两个方向的操作：
//!
//! - [`matches_key`]：判定一条输入是否匹配某个键标识符（键位绑定分派）；
//! - [`parse_key`]：把一条输入还原成键标识符（调试展示、扩展 API）；
//! - [`decode_kitty_printable`] / [`decode_printable_key`]：只取可打印字符（文本输入），
//!   不判断绑定。
//!
//! # 被谁调用
//!
//! - TUI 在分发输入前用 [`matches_key`] 识别全局键，并用 [`is_key_release`]
//!   过滤 Kitty 的释放事件；
//! - `crate::keybindings` 的 `KeybindingsManager::matches` 对每个候选键调用
//!   [`matches_key`]；
//! - TUI 的编辑器和输入组件 用
//!   [`decode_printable_key`] / [`decode_kitty_printable`] 取要插入的字符；
//! - TUI 的终端驱动 在键盘协议协商成功、停止与 `drainInput` 时调用
//!   [`set_kitty_protocol_active`]；
//! - 下游 crate 也直接调用：[`matches_key`] / [`parse_key`] 被 `kiana-extensions` 的
//!   JS 桥接导出，`kiana-interactive` 用它识别快捷键。
//!
//! # 主要流程
//!
//! [`matches_key`] 先用 `parse_key_id` 把键标识符拆成“基键 + 修饰符位”，再按基键类型
//! 进入对应分支；各分支自行组合“显式协议序列”与“legacy 序列”的尝试顺序。
//! [`parse_key`] 则按固定顺序识别输入：CSI-u → modifyOtherKeys → legacy 表/字节。
//! 两者都依赖 [`is_kitty_protocol_active`]：只有在 Kitty 协议**未**激活时，带歧义的
//! legacy 字节（`\x1b\r`、`\x1b `、`\n` 等）才按 legacy 语义解释；显式 CSI 序列
//! 无论协议是否激活都会被识别（见单元测试
//! `matches_ctrl_alt_letter_via_csi_u_and_modify_other_keys_when_kitty_inactive`）。
//!
//! # 重要约束
//!
//! - **输入粒度**：`data` 被当作一条完整的按键序列整体比较（函数中大量 `data == "..."`），
//!   不做前缀匹配。拆包由 TUI 的 `StdinBuffer` 完成，本模块假设上游已经切好。
//! - **修饰符位**：`shift=1`、`alt=2`、`ctrl=4`、`super=8`；Kitty 与 modifyOtherKeys 的
//!   修饰数字都是“位掩码 + 1”，所以解析后统一减一。Caps Lock / Num Lock 位（64/128）
//!   只在 Kitty 匹配、Shift 身份规范化、键名格式化与 `decode_modify_other_keys_printable`
//!   中被 `LOCK_MASK` 屏蔽；`matches_modify_other_keys` 与 `matches_printable_modify_other_keys`
//!   的修饰符相等比较都保留这两位。
//!   测试固定了这几位：`\x1b[107;9u` 是 super+k（8），
//!   `\x1b[107;13u` 是 ctrl+super+k（4+8）。
//! - **Kitty 状态是线程级**：`KITTY_PROTOCOL_ACTIVE` 是 `thread_local!`，在别的线程读取
//!   会得到默认值 `false`；测试因此用互斥量把用例串行化（见 TUI 的键盘测试）。
//! - **键标识符是字符串**：修饰符顺序任意（`ctrl+shift+p` 与 `shift+ctrl+p` 等价），但
//!   [`parse_key`] 只输出一种规范顺序：shift、ctrl、alt、super。
//!
//! # 阅读顺序
//!
//! 1. 全局 Kitty 状态与 [`Key`]（键标识符词汇表）；
//! 2. 常量表与 `parse_key_id`（标识符如何拆解）；
//! 3. `parse_kitty_sequence` / `parse_modify_other_keys_sequence`（CSI 序列解析）；
//! 4. [`matches_key`]（匹配主流程）与 [`parse_key`]（反向格式化）；
//! 5. [`decode_kitty_printable`] / [`decode_printable_key`]（文本输入）。

use std::cell::Cell;

pub use crate::native::{ModifierKey, is_native_modifier_pressed};

// =============================================================================
// 全局 Kitty 协议状态
// =============================================================================

thread_local! {
    // 每个线程一份副本，默认 false。它不是进程级共享状态：写入线程之外调用
    // `is_kitty_protocol_active` 仍会得到 false（测试里显式串行化就是为了这点）。
    static KITTY_PROTOCOL_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// 设置 Kitty keyboard protocol 状态（`setKittyProtocolActive`）。
///
/// 由 TUI 的终端驱动 的 `ProcessTerminal` 在协商成功、停止与 `drainInput` 时设置。
///
/// 注意：状态存放在 `thread_local!` 里，**不是**跨线程共享的进程级变量；在另一个线程
/// 调用 [`is_kitty_protocol_active`] 会读到该线程的默认值 `false`。因此写入与读取应发生在
/// 同一线程（TUI 的输入分发线程）。测试用互斥量串行化正是为了避免不同测试线程互相干扰。
pub fn set_kitty_protocol_active(active: bool) {
    KITTY_PROTOCOL_ACTIVE.with(|cell| cell.set(active));
}

/// 查询当前线程的 Kitty keyboard protocol 是否激活（`isKittyProtocolActive`）。
///
/// 返回值会影响 [`matches_key`] / [`parse_key`] 对歧义 legacy 字节的解释（详见模块文档
/// 的“主要流程”）。默认 `false`，即按老式终端语义解析。
pub fn is_kitty_protocol_active() -> bool {
    KITTY_PROTOCOL_ACTIVE.with(Cell::get)
}

mod key_id;
mod kitty;
mod legacy;
mod matching;
mod parse;

pub(crate) use key_id::is_valid_key_id;
pub use key_id::{KEY, Key, KeyId, format_key_hint};
pub use kitty::{KeyEventType, is_key_release, is_key_repeat};
pub use matching::matches_key;
pub use parse::{decode_kitty_printable, decode_printable_key, parse_key};
