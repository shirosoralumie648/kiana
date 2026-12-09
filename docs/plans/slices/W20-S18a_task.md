# Slice `W20-S18a`: `kiana-compaction` PRD Stage 0 信任边界修复与 Quick-Win 清零（`PM-02/05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-compaction/**` 与结果报告 `docs/plans/slices/W20-S18a_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**严禁破坏 7/7 WASM 严格可移植环**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-compaction.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.3 Pack 0.3 & §15.4 `kiana-compaction` 行。

## 2. 核心整改清单（`PM-02/05/06/07`）
1. **`PM-02` [Must-Have] 修复压缩后恢复机制信任边界倒置与预算缩水 4 倍 Bug**：
   - 将压缩后恢复的活跃 **Plan** 与 **已激活 Skills** 移出 `<untrusted-context>` / 禁止遵循区，放入清晰标识的受信任恢复区（确保模型压缩后仍继续忠实执行已批准计划与技能），仅将普通文件原文/外部搜索结果留在非信任数据引用区；
   - 修复恢复预算误把 tokens 当 chars 计算导致可用额度缩水 4 倍的缺陷，按真实 Token 估算（支持 5,000 tokens 预算并复用准确 CJK Token 估算规则）计算恢复上限。
2. **`PM-05` [Quick-Win] 压缩与溢出报错改为三段式人话与可复制自救命令**：
   - 清除面向用户的 `UUID`、`migration`、`tool pairing` 等底层研发黑话，输出人话说明 + 建议操作（如 `/compact`、`/handoff` 或缩小单次上下文）。
3. **`PM-06` [Quick-Win] 摘要 Prompt 补齐首尾「严禁调工具」强护栏并激活 `max_user_lines`**：
   - 在压缩摘要系统/用户提示词首尾明确强调禁止调用任何工具、仅输出结构化摘要；修复 Fallback 摘要逻辑真正读取并尊重 `max_user_lines` 配置（不再只截最后一句导致配置沦为死代码）。
4. **`PM-07` [Quick-Win] 补全文件追踪工具字段识别与去重精简**：
   - 扩展文件操作提取器识别 `file_path`、`path`、`paths` 及 `apply_patch`/`multi_edit` 类补丁路径；压缩摘要末尾的文件列表优先展示相对路径、去重、控制上限，避免与恢复注入区重复刷屏。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-compaction -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-compaction --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-compaction --test-threads 4
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
