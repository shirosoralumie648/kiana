# Slice `W20-S7`: `kiana-lsp` PRD Stage 0 排障可见性与配置暗坑修复（`GAP-05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-lsp/**` 与结果报告 `docs/plans/slices/W20-S7_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：阅读 `reports/crate-pm-audit/kiana-lsp.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §6.5 & §15.4 `kiana-lsp` 行。

## 2. 核心整改清单（`GAP-05/06/07` 全清）
1. **`GAP-05` [Quick-Win] 保留并透出语言服务器 `stderr` 尾部与进程退出码**：
   - 修复启动或运行期静默丢弃语言服务器 `stderr` 与退出码的排障黑洞：建立有界环形 `stderr` 缓冲区（如最近 4 KiB / 32 行），在启动失败、超时或异常退出时连同进程退出码/信号一起透出到结构化错误与状态信息中。
2. **`GAP-06` [Quick-Win] 报错与空态三段式人话化 + 消除重启文案矛盾**：
   - 改进缺少二进制/初始化失败/无可用服务器等文案，附带对应语言的可复制安装指引（如 `rustup component add rust-analyzer`、`npm i -g typescript-language-server`、`pip install pyright`、`go install golang.org/x/tools/gopls@latest`）；
   - 排查并修复重启/重连提示中的逻辑自相矛盾文案。
3. **`GAP-07` [Quick-Win] 修复显式 `env` 丢失 + 补全常见语言 ID/无扩展名映射 + `disabled` 开关**：
   - 修复用户在 LSP 配置中显式声明的 `env` 键值对被环境清洗误丢弃的暗坑（在保留安全黑名单剔除 `LD_PRELOAD`/`DYLD_*` 等注入变量的前提下完整保留用户合法显式 `env`）；
   - 补齐常见语言 ID 与无扩展名文件名映射（`Dockerfile`/`Makefile`/`Cargo.toml`/`CMakeLists.txt`/`.toml`/`.yaml`/`.sql`/`.sh`/`.tsx`/`.jsx` 等）；
   - 为服务器配置支持向后兼容的 `#[serde(default)] pub disabled: bool` 开关，禁用项不拉起子进程。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖 `stderr` 尾部与退出码捕获、可复制安装建议、显式 `env` 保留同时拒绝 `LD_PRELOAD`、无扩展名语言识别、`disabled: true` 跳过启动。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-lsp -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-lsp --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-lsp --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S7_result.md`。
