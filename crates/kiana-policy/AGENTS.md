# kiana-policy 开发规则

- 本 crate 回答“这次工具调用是否允许”以及生命周期 hooks；真正起进程、套隔离归 `kiana-sandbox` 和调用方，不在这里执行命令。
- 判定顺序保持单一来源（`src/lib.rs` 与 `src/policy/`）：安全地板（凭据目录等）与灾难命令 → `Deny` 规则 → 工作区边界与 `.git`/`.kiana` 保护 → `Approved` 规则 → `Ask` 规则 → `Allow` 规则 → 模式默认值；整体 `deny-overrides`，不为新规则开后门。
- Allow 前缀规则只匹配单条简单命令；含 `;`、`|`、`&`、`>`、`$(` 等组合结构或 `ShellAnalysis` 返回 `Unknown`/`Incomplete` 时不允许按 Allow 放行（落回 Ask，bypass 与 read-only 按现有规则处理）。
- 改 Cedar 策略、规则解析或路径 glob 时同步补拒绝用例；安全回归放 `tests/security_redteam.rs` / `tests/security_redteam/`，不为了少弹窗放宽默认拒绝。
- 本 crate `autotests = false`，主测试目标是 `cargo test -p kiana-policy --test suite`：新测试文件必须在 `tests/suite.rs` 里 `mod` 引入，否则 CI 不会跑。
- hooks 测试覆盖异步唤醒、超时与拒绝优先级（参考 `tests/hooks_*.rs`），不依赖真实外网。
