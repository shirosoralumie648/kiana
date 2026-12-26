# agent_tui 开发规则

- 这里只做交互界面，不直接跑工具或改会话存盘：业务动作走进程内 RPC（`terminal_ui::rpc`），状态以核心返回为准。
- 绘制用 `terminal_ui` 组件、`Screen` 和 `Theme` 样式，不手拼裸 ANSI；按键走 `matches_key`，鼠标命中走 `mouse::Hits`。
- 模型、工具或用户输入的文本先过滤控制字符或走 `kiana_session_core::work_protocol::sanitize::sanitize_text` 再显示，避免控制字符扰乱终端。
- 排版改动核对宽度矩阵（窄终端、宽字符、换行），不靠固定字符数硬截断多字节文本。
- 终端测试挂到已有目标 `cargo test -p kiana-coding-agent --test suite_terminal`（`autotests = false`，新建 `tests/*.rs` 要在 `tests/suite_terminal.rs` 里 `mod` 引入才会跑）。
- 等界面状态用重绘或事件信号，不用固定 `sleep` 判渲染完成。
