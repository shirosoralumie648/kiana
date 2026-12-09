# W20-S18a 结果报告

## 实现

| 条目 | 实现与回归覆盖 |
| --- | --- |
| `PM-02` | 恢复附件将 Plan、已激活技能和会话状态置于 `trust="session"` 区，将普通文件摘录和未激活技能文档留在 `trust="untrusted"` 区。批准状态仍决定计划能否执行，正文会转义恢复标签。文件摘录和技能正文共用 `kiana-ai` 的 Unicode 加权 token 估算，单项默认 5,000 tokens，并独立限制总量。截断时附带重读提示。`RecoveryBudget` 的公开预算字段改用 `_tokens` 后缀，工作区内的调用方均使用默认值。 |
| `PM-05` | 压缩与溢出提示说明历史状态、失败原因和下一步，并提供 `/compact`、`/model`、`/export`、`/new` 或 `/tree` 等具体操作。底层诊断保留在错误类型中。 |
| `PM-06` | 实际发给模型的系统与用户摘要提示均在首尾要求仅输出结构化摘要并禁止工具调用，窗口估算包含新增提示。窗口截断与预算共用 Unicode 加权估算，以限制混合中文和表情的长消息。确定性回退优先保留首个有效用户目标，并在 `max_user_lines` 内按时间顺序保留近期请求，另外记录最近三次失败工具的错误首行。 |
| `PM-07` | 文件跟踪识别 `path`、`file_path`、`paths` 以及补丁和多文件编辑路径。结构化摘要和确定性回退共用一个文件清单，修改项优先，每组优先显示相对路径，去重后最多展示 20 个文件并标明省略数量。完整跟踪记录继续保存在 `details`。恢复附件仅列出实际选中的文件摘录。 |

## 验收

所有 Cargo 命令均使用 `CARGO_INCREMENTAL=0 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2`。Clippy 和 nextest 使用 `--locked`。

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-compaction -- --check` | 0 | 通过。 |
| `cargo clippy --locked -p kiana-compaction --all-targets -- -D warnings` | 0 | 全部目标通过。 |
| `cargo nextest run --locked -p kiana-compaction --test-threads 4 --status-level fail` | 0 | 208 项通过，0 项失败。两项需要 Anthropic 实时凭据的测试按原标记跳过。 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7/7，全部无阻塞项。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 工作区两项检查均通过。使用同一检查器对 `kiana-compaction` 单独核查，ratchet 与 serde 均为 0 项违规。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 工作区新增违规 0 项。按严格扫描结果统计，`crates/kiana-compaction/` 下总违规 0 项。 |

修改限于 `crates/kiana-compaction/` 源码与测试以及本报告。根目录 `Cargo.toml`、`Cargo.lock`、`.config/arch-ratchet.json` 和本 crate 的 `Cargo.toml` 在验收前后的 SHA-256 一致。Git 仅用于只读核查。

## 切片边界

- 恢复渲染器按 5,000 tokens 处理收到的摘录。上游文件读取缓存仍只传入每文件最多 5,000 字符。摘要和附件由不同调用生成，渲染器收不到保留消息或摘要文件列表，因此个别已恢复路径仍可能出现在两个位置。
- 技能恢复根据历史中的成功技能调用、用户命令的展开格式和显式停用记录判断。调用方没有提供实时激活台账，历史记录无法验证技能是否已按时限失效。
- 路径展示使用进程工作目录识别可安全缩短的绝对路径。会话工作目录未传入压缩器时，进程工作目录外的路径保留绝对形式。
- `kiana-session` 另有一条第二次溢出时直接返回的旧提示。另有一项下游回归测试仍断言旧的 `generation hit the token cap` 文案。两处均在本切片之外。
