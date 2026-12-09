# REL-S2-doctor 交付与验收

## 交付

- CLI 和桌面共用 [脱敏实现](../../../crates/kiana-desktop-core/src/redact.rs)。脱敏报告按类别统计凭据和主目录替换次数。同一处重叠匹配计一次。CLI 直接复用源文件与工作区的 ZIP 写入器。
- `kiana doctor --bundle-preview` 输出条目清单和替换次数。即使同时给出路径，预览也只输出 JSON。`kiana doctor --bundle <path>` 将完成的 ZIP 发布到新路径。归档包括 `manifest.json`、`doctor_checks.json`、`logs/recent.log`、`redaction_report.json`。
- 归档只收集滚动日志中最近 200 条完整日志。配置以层级元数据和状态摘要呈现。LSP 检查已启用的服务器命令，Sidecar 检查可执行文件。两个检查均探测本机安装，历史协议故障来自日志中的已知错误码。
- [故障排查指南](../../guide/troubleshooting.md) 为 87 个不同的 Doctor、IDE Local Daemon 和 Work RPC 稳定错误码提供现象、根因、验证操作和修复步骤。

## 验收环境

Linux x86_64。所有 Cargo 命令均使用以下环境。

```bash
COLORTERM=truecolor TERM=xterm-256color CARGO_INCREMENTAL=0 RUSTC_WRAPPER= \
  CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4
```

## 结构约束

架构 ratchet 统计 `doctor.rs` 为 1,765 生产行，最长函数 100 行，内联测试 639 行，对应上限 1,858、100 和 639。新的 `doctor/` 模块最长 303 生产行，最长函数 93 行，最多 17 行内联测试。脱敏模块为 560 行（含原有单元测试），最长函数 52 行。生产改动没有 `serde_json::to_string` 调用。依赖和架构基线沿用工作树中的现有文件。

## 验收结果

| 检查 | 退出码 | 实测结果 |
| --- | --- | --- |
| `cargo fmt --all --check` | `0` | 工作区格式检查通过。 |
| `cargo clippy --locked -p kiana-desktop-core -p kiana-coding-agent --all-targets -- -D warnings` | `0` | 两个 crate 的全目标检查通过。 |
| `cargo nextest run --locked -p kiana-desktop-core` | `0`（复跑） | 65 项通过。首轮 64 项通过，Sidecar 退出测试在 Linux `/proc` 读取到了短暂的 `X` 状态，退出码 100。该测试随后连续五次独立执行通过，完整套件复跑通过。 |
| `cargo nextest run --locked -p kiana-coding-agent --lib --test doctor --test doctor_bundle --test doctor_json --test doctor_sandbox_parity --test doctor_updates -E 'test(doctor) \| binary(doctor)'` | `0` | 53 项通过，含 5 个真实 CLI 归档测试。按过滤条件跳过 249 项。 |
| `cargo nextest run --locked -p kiana-desktop-core -p kiana-coding-agent --no-fail-fast` | `100` | 1,027 项通过、4 项失败、7 项跳过。Doctor 和 Desktop 检查均通过。 |
| `python3 scripts/check_architecture.py` | `0` | ratchet、DAG、serde、文档和 hygiene 全部通过。 |
| `python3 scripts/check_architecture.py --check-docs` | `0` | 文档检查通过。 |
| `python3 scripts/check_cpo_redlines.py --check` | `0` | 新增违规为 0。 |

## 真实 CLI 验证

`/data/cargo-target/debug/kiana doctor --bundle /tmp/kiana-doctor-verify.zip` 退出 0。独立 ZIP 读取器验证了全部 4 个条目的 CRC、JSON 结构与文本内容。使用隔离的配置目录写入 14 个合成凭据和主目录样本，归档统计记录 6 个类别的 14 次替换，逐条解压扫描发现 0 处样本明文。预览与归档统计一致，预览未创建文件。ZIP 在 Linux 上的权限为 `0600`。

[反泄漏集成测试](../../../crates/kiana-coding-agent/tests/doctor_bundle.rs) 同时验证截断日志、标准错误码和拒绝覆盖目标文件，并扫描每个 ZIP 条目的名称与解压内容。

## 合并套件中的其他失败

- `headless_permission` 的 `permission_mcp_startup_discovers_fixture_tools` 和 `permission_mcp_allow_deny_hidden_and_invalid_results` 在合并套件和串行复跑中均未发现测试工具 `mcp__perm__decide`。用同一 fixture 直接运行二进制也得到该错误。
- `u3_cjk_diff::highlights_only_changed_chinese_tokens_and_aligns_numbered_rows` 在继承的 `NO_COLOR=1` 下没有输出预期的 ANSI 样式，移除该环境变量后单独复跑通过。
- `product_e2e::resume_after_kill_during_plan_approval` 在合并套件和串行复跑中均等待 `/quit` 退出超时。
