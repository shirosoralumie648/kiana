# ADR-022：移除旧界面组件兼容层

状态：已接受，2026-12-21。

## 背景与决定

旧交互界面拆除后，`kiana-coding-agent::sdk_widgets` 仍公开一组消息、选择器和面板组件。原生 Agent、Work 和共享 `terminal_ui` 不调用它们。它们曾被公开导出，但不再作为 Kiana 承诺维护的 SDK 接口。本次删除该模块、组件根级再导出和针对这些组件的测试。原生终端界面及独立的 `kiana-tui` 基础控件保持原有实现，后者的既有根级再导出保留。

仓库内检查 `sdks/`、扩展示例和应用代码，未发现这些组件的使用者。原有调用来自组件专用测试。仓库搜索不能证明不存在未知的外部 Rust 使用者，这是一项源码兼容性破坏，已在更新日志说明。实际支持的 headless SDK 契约见 [ADR-018](ADR-018-HEADLESS-CONTRACT.md)。

独立 crate 的方案仍要求维护第二套与原生界面重叠的组件和兼容边界，现有证据不足以支持该成本。未来如有真实嵌入需求，应重新设计有使用者和测试的独立接口。

## 验证边界

嵌入方可用 `kiana-sdk` 驱动无头会话。需要渲染差异或快捷键时，继续从 `kiana_tui::ui_kit` 或 `kiana_coding_agent` 导入 `render_diff` 和 `key_hint`。旧的整体面板已无对应导出。

模块已从 `lib.rs` 移除。在 Linux x86_64 以 `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked --bin kiana` 重建后，`nm --demangle` 查不到 `kiana_coding_agent::sdk_widgets` 符号。对比本轮修改前的同配置产物，主程序从 437,672,856 字节变为 437,615,464 字节，`kiana-coding-agent` 的 rlib 从 103,306,460 字节变为 90,045,344 字节。本次重建也含同期界面改动，数字仅作记录。
