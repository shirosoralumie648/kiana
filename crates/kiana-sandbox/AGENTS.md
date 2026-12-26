# kiana-sandbox 开发规则

- 本 crate 只管进程级隔离怎么执行（bubblewrap 主后端、Landlock 回退、seccomp、网络代理、环境变量白名单）；“这次工具调用允不允许”归 `kiana-policy`，不在这里重做审批决策。
- 沙箱起不来或降级时不能静默裸跑：走 `degradation.rs` 发出降级事件和 `message()` 说明保护缺口，错误用 `error.rs` 的 `thiserror` 类型向上传。
- 子进程环境只从 `env_policy.rs` 的 `DEFAULT_ENV_ALLOWLIST` 放行，凭证类变量按 `is_sensitive_env_name` 剥掉，不图省事继承全部父进程环境。
- 改隔离策略前同时想新旧后端与平台差异（Linux bwrap/Landlock/seccomp、macOS seatbelt、Windows 路径），不假设所有平台能力一致。
- 测试目标已在 `Cargo.toml` 显式登记（`autotests = false`）：主测试跑 `cargo test -p kiana-sandbox --test suite`，新用例文件要在 `tests/suite.rs` 里 `mod` 引入，不另建未接线文件。
- 测真实沙箱能力失败先看环境是否支持（如无 user namespace），区分“策略写错”和“内核不支持”。
