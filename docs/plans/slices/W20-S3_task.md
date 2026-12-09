# Slice `W20-S3`: `kiana-env` PRD Stage 0 全部 Quick-Win（`PM-05/06/07/08`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-env/**` 与结果报告 `docs/plans/slices/W20-S3_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件（保持 `kiana-env` 零 workspace 依赖红线！）；禁止任何 `git` 写操作；**必须继续通过 `x86_64-pc-windows-msvc` 交叉编译检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-env.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-env` 行。

## 2. 核心整改清单（`PM-05..08` 全清，注：`PM-01..04` 断网保活/Spill/优雅终止/协议接入在 Wave 25，本片聚焦 Stage 0 报错/观测/CLI 体检）
1. **`PM-05` [Quick-Win] 高频报错三段式人话化与精准上下文**：
   - 审查并改进 `timeout`、`spawn_error`、`EBUSY`、误报 `bash`（实为自定义 shell/命令）、`ENOTSUP` 误报 `socket` 等高频错误文案：保留稳定机器错误码字段（不破坏既有 `kiana-env-client` 协议断言！），将人类可读 `message` 补齐具体命令/路径/超时毫秒数与下一步排查指引。
2. **`PM-06` [Quick-Win] 30s 心跳超时与终止信号向 `stderr` 输出明确归因日志**：
   - 修复守护进程在心跳超时或收到 `SIGTERM`/`SIGINT` 时静默 `exit(0)` 的黑盒行为：在优雅退出前向 `stderr` 输出清晰结构化单行退出归因（绝不污染 `stdout` 协议流！）。
3. **`PM-07` [Quick-Win] 输出窗口 `skipped` 分离 `stdout`/`stderr` 统计并校验不完整 `window`/`spill` 配置**：
   - 在输出截断元数据中区分/补充 `stdout_skipped` 与 `stderr_skipped`（保持向后兼容原有 `skipped` 总计字段），避免 stdout 刷屏淹没 stderr 报错线索；
   - 对不完整或矛盾的 `window`/`spill` 配置返回明确参数校验错误，不再静默失效。
4. **`PM-08` [Quick-Win] 远端二进制补齐 `--help`/`-h`/`-V`/`--version`/`doctor` 入口与清晰令牌错误**：
   - 为 `kiana-env` 可执行文件增加标准 `--help`/`-h`、`-V`/`--version` 与 `doctor`（输出本机 OS/arch、默认 shell、PTY/watch 能力、句柄上限、临时目录可写性自检，JSON 或清晰文本）；
   - 改进握手 token 不匹配/缺失时的报错提示，指明如何排查而非笼统拒绝。

## 3. 测试与验收（全部必须通过）
- 补充全面单测与真进程 CLI 回归覆盖 `PM-05..08`（注意测试 `the_handle_limit_is_4096_with_libuv_wording` 若遇软句柄上限 1024 可在 `ulimit -n 8192` 下验证）。
- 严格遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-env -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-env --target x86_64-pc-windows-msvc
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-env --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-env --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S3_result.md`。
