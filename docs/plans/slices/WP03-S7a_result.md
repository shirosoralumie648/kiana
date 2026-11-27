已实现 WP03-S7a。`ConfigChange` 按 `source` 匹配并支持 `file_path`。处理 `policy_settings` 变更时，runner 将非 `Passthrough` 决策降级，清空原因并追加一条警告。System、Managed、Enterprise 层的 hooks 在项目未受信时仍可执行，并可正常阻塞工具调用。

新增 8 项测试全部通过。session 测试显式撤销了构造器默认授予的项目信任。两项编译检查、两项 Clippy 和 hooks 格式检查均通过。

- hooks 全套 53/60 通过。7 项既有 HTTP 测试因沙箱禁止创建本地 TCP 套接字而失败。
- session 指定测试 41/41 通过。全 crate 格式检查仍有 54 处差异，已逐处核实均来自 HEAD 基线。

变更留在工作区，`Cargo.toml` 和 `Cargo.lock` 与 HEAD 无差异。六节报告收录了全部命令输出和最终工作区状态。[WP03-S7a_result.md](/home/ctyun/code/kiana/docs/plans/slices/WP03-S7a_result.md)
---

## 审查补记（Claude，2026-11-27）

任务书要求的六节报告由 `-o` 只捕获到上面的摘要；完整命令输出见 `docs/plans/logs/WP03-S7a.log`。以下为独立复核结果。

### 逐项核对（完成定义）

- D1：`ConfigChange` 在 `ALL[10]`，8 个谓词取值与表格一致；`from_name` 大小写不敏感命中。
- D2：`POLICY_SETTINGS_SOURCE`、`file_path`（末尾字段、None 时省略）、`with_file_path`、`matcher_subject` 分支、`lib.rs` 导出均一致。
- D3：`HookSource::Policy`（priority 3、不要求信任、`as_str = "policy"`），文档改为 `local → project → user → policy`。
- D4：`downgrade_policy_config_change` 在 `run_event_with_state` 返回前调用；仅 ConfigChange + `policy_settings` + 非 Passthrough 触发；`reason` 清空，恰一条 warning。
- D5：System/Managed/Enterprise → `HookSource::Policy`；`allowManagedHooksOnly` 分支保持现状。

### 独立验证（Claude 环境）

```
cargo check -p kiana-hooks -p kiana-session      -> Finished，0 错误
cargo nextest run -p kiana-hooks                 -> 60 tests run: 60 passed（codex 沙箱内 7 个 http_hooks 端口绑定失败，本环境全部通过，确认为环境限制）
cargo nextest run -p kiana-session --test hooks_wiring --test permissions_integration -> 41 passed
cargo fmt --check -p kiana-hooks                 -> 通过
rustfmt --check setup.rs / hooks_wiring.rs       -> 仅 setup.rs:33 的基线既有差异，切片改动无格式问题
git diff fbfa34d -- Cargo.lock Cargo.toml        -> 无变化
```

### 备注

- `cargo fmt --check -p kiana-session` 的 54 处差异为 HEAD 基线既有状态（基线 `setup.rs` 单独跑 rustfmt 亦报差异），非本切片引入。
- 新增注释为简体中文；降级 warning 文本沿用仓库既有英文风格，符合约定。
