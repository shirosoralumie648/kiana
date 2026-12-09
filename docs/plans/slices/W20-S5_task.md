# Slice `W20-S5`: `kiana-memory` PRD Stage 0 中文一等公民与细节止血（`MEM-02/06/07/08`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-memory/**` 与结果报告 `docs/plans/slices/W20-S5_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续通过 `x86_64-pc-windows-msvc` 交叉编译检查**！
- **权威参考**：阅读 `reports/crate-pm-audit/kiana-memory.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §6.4 & §15.4 `kiana-memory` 行。

## 2. 核心整改清单（`MEM-02/06/07/08` 全清）
1. **`MEM-02` [Must-Have] 中文与中英混排记忆一等公民修复**：
   - 解析器兼容中文全角冒号及本土标签（如 `原因：` / `如何应用：` / `Why:` / `How to apply:`），绝不拒写中文规范记忆；
   - 修复中文标题生成 Slug 退化为 `memory-2`/`memory-3`：采用可读 Unicode/拼音或稳定短哈希后缀（如 `<readable>-<8hex>`），确保跨平台文件名安全且无碰撞；
   - 替换 `chars / 4` 粗估为精准 CJK Token 估算（CJK 字符按 ~1.5–2.0 token/字、ASCII 按词/字符分桶），防中文记忆预算失真 3–7 倍。
2. **`MEM-06` [Quick-Win] 报错与管理文案三段式人话化**：
   - 清除面向用户的 Rust Debug 痕迹与裸 13 位毫秒时间戳，改为人类可读相对/ISO 摘要与下一步可执行建议。
3. **`MEM-07` [Quick-Win] `MEMORY.md` 索引改按活跃权重与时间排序 + 类型徽标**：
   - 彻底废除 `MEMORY.md` 按字母序截断（避免把中文或最新写入记忆优先顶出 200 行 / 25 KB 索引上限），改为按近期活跃度/复验权重与时间降序保留，并附清晰类型徽标（如 `[user]`/`[project]`/`[feedback]`/`[reference]`）。
4. **`MEM-08` [Quick-Win] 取消代码片段全量 HTML 转义 + 写前脱敏显式提示**：
   - 修复召回渲染把代码块中 `<`, `>`, `&`, `"` 全量 HTML 转义破坏可读性的缺陷（仅对边界控制标签做安全防护而非损毁代码正文）；
   - 写入前触发敏感信息脱敏时返回结构化脱敏摘要/显式提示，绝不静默改坏用户内容。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖中文全角标签读写、中文 Slug 不碰撞、CJK Token 估算精度、`MEMORY.md` 活跃权重排序不顶出中文、代码块不被 HTML 转义损毁、写前脱敏显式提示。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-memory -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-memory --target x86_64-pc-windows-msvc
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-memory --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-memory --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S5_result.md`。
