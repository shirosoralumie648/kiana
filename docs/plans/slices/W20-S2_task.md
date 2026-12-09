# Slice `W20-S2`: `kiana-sandbox` PRD Stage 0 止血与可用性清零（`PM-03/04/05/06/07/08`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-sandbox/**` 与结果报告 `docs/plans/slices/W20-S2_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续通过 `x86_64-pc-windows-msvc` 交叉编译检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-sandbox.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §8.3 & §15.4 `kiana-sandbox` 行。

## 2. 核心整改清单（`PM-03..08` 全清，注：`PM-01` 受管域名 Proxy 与 `PM-02` `classify_denial` 留待 Wave 22，本片先筑牢全部底线与 Quick-Win）
1. **`PM-03` [Must-Have] 放行容器内 root 与用户态安装的 `bwrap`，并透出探针 `stderr`**：
   - 修复 `bwrap` 可执行文件发现与可用性探针：允许常见容器 root 环境及用户态 PATH / `KIANA_BWRAP` 合法可执行路径（仍严格校验防符号链接劫持与非可写不可信目录），并在探针失败时保留结构化 `stderr` 与退出码（终结“已装仍报未装”排障黑洞）。
2. **`PM-04` [Must-Have] 修复 Linux 降级 Landlock 后“名义可用、实战频挂”**：
   - 为 Linux Landlock 策略补充安全可用的私有临时目录（`TMPDIR` 隔离读写根）、只读最小 `/proc/self`（或必要运行期元信息路径）以及 `$HOME` 下只读配置兼容（同时严格保持 `~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.kube`、`.env`、`*.pem`、`*.key`、`/var/run/docker.sock` 拒绝读取！），确保 `cargo`/`npm`/`python`/`git` 等主流开发工具在 Landlock 降级下正常执行。
3. **`PM-05` [Quick-Win] 彻底清零 L0 库内 `eprintln!` 刷屏与矛盾降级文案**：
   - 移除 `crates/kiana-sandbox/src/**` 中全部生产 `eprintln!`，改为结构化事件/诊断字段上报；修正“不支持 Landlock 却劝设 landlock”和引用废弃环境变量的矛盾文案。
4. **`PM-06` [Quick-Win] 三段式人话报错与 macOS Seatbelt 真实路径**：
   - 补齐 Seatbelt 符号链接/路径拒绝报错中的真实规范路径与下一步可复制修复建议（Reason + Context + Next Action）。
5. **`PM-07` [Quick-Win] `DEFAULT_ENV_ALLOWLIST` 补全 Windows 与企业代理/CA 变量**：
   - 补齐 Windows 核心变量（`SYSTEMROOT`、`WINDIR`、`COMSPEC`、`PATHEXT`、`PROGRAMFILES`、`LOCALAPPDATA`、`APPDATA`、`TEMP`、`TMP` 等）及企业网络/TLS 变量（`HTTP_PROXY`/`HTTPS_PROXY`/`NO_PROXY` 及小写变体、`SSL_CERT_FILE`/`SSL_CERT_DIR`/`NODE_EXTRA_CA_CERTS`/`REQUESTS_CA_BUNDLE`），同时继续严格剥离凭据/密钥环境变量。
6. **`PM-08` [Quick-Win] 人类可读沙箱摘要 `summary()` 与探针缓存主动刷新**：
   - 提供结构化人类可读 `SandboxPolicy::summary()` / 边界解释（可读/可写/禁读/网络/后端一目了然），并暴露 `invalidate_probe_cache()`（及在探针失败结果上缩短缓存或允许刷新），消除装完 `bwrap` 需干等 30s 的体验卡顿。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖 `PM-03..08`（含 `grep` 确认生产 `src/` 零 `eprintln!`、probe stderr 透出、Landlock 私有 tmpdir 读写+禁读凭据、`DEFAULT_ENV_ALLOWLIST` Windows & Proxy/CA 变量、`summary()` 输出、`invalidate_probe_cache()` 立即生效）。
- 严格遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-sandbox -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-sandbox --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-sandbox --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S2_result.md`。
