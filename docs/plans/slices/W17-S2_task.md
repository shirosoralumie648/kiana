# Slice `W17-S2`: `kiana-tools` P0 读态隔离/原子写/沙箱快照 + CodeComp AST 截断

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-tools/**` 与结果报告 `docs/plans/slices/W17-S2_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件（注意：`tree-sitter = "=0.26.13"`、`tree-sitter-rust = "=0.24.2"`、`tree-sitter-typescript = "=0.23.2"`、`tree-sitter-python = "=0.25.0"` 已预置在 `crates/kiana-tools/Cargo.toml` 中，直接使用即可！）；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-sandbox`（`W14-S2`）、`kiana-lsp`（`W14-S9`）、`kiana-core`（`W15-S6`）、`kiana-permissions`（`W16-S1`）、`kiana-session-core`（`W16-S2`）、`kiana-config`（`W16-S4`）均已完成；可阅读 `reports/crate-gap-audit/kiana-tools.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（CodeComp `2604.10235` 章节）。

## 2. 核心整改清单（P0 全清 + 高 ROI P1 + CodeComp 2604.10235）
1. **`TOOLS-001` [P0 Correctness] 按会话/子代理隔离 `ReadStateRegistry`**：
   - 修复 `crates/kiana-tools/src/read.rs` / `write.rs` / `edit.rs` 中父会话与子代理共享全局 `ReadStateRegistry` 导致子代理收到 `FILE_UNCHANGED_STUB` 致盲以及并发写静默覆盖的问题。
   - 在 `ReadStateRegistry` 中按会话作用域键（例如 `scope_id: String`，从执行上下文/会话 ID 提取，默认 `"default"` 保持兼容；并支持 `fork_scope(parent, child)` 显式快照克隆与 `clear_scope`）隔离 `ReadRecord` 与 `ReadSelection`。
   - `record_write` 仅更新当前 `scope_id` 自身视图，绝不刷新其他并发子代理的基线，确保其他子代理持旧基线写入时正确触发 `FileChangedSinceRead`。
   - 返回 `FILE_UNCHANGED_STUB` 前必须确认**当前 `scope_id`**确实已读过相同 digest+selection。
2. **`TOOLS-002` [P0 Correctness] 修复 `multi_edit` 模糊匹配前缀删除/缩进反转 + 统一原子写盘**：
   - 修复 `crates/kiana-tools/src/multi_edit.rs` 的 `fuzzy_matches`：严禁吞掉匹配首行前缀或尾行后缀的非空白字符（存在非空白残余时必须拒绝整行替换或回退精确定位子串）。
   - 重写 `align_fuzzy_replacement`：计算 `old_text` 与 `new_text` 非空行公共最小缩进并统一 outdent 后，按目标匹配首行基准缩进整体平移，保持块内相对缩进完全不变。
   - 抽离共享原子写原语（同目录随机临时文件 + 权限继承 + `sync_all` + 原子 `persist`/rename + 终段符号链接 `O_NOFOLLOW`/重解析点防护），替换 `read.rs::write_file_bytes`、`edit.rs`、`write.rs`、`apply_patch.rs` 的原地 `truncate(true)` / `set_len(0)` 非原子覆写。
3. **`TOOLS-003` [P0 Security] `ShellSnapshot` 沙箱化 + `bash` 进程组 RAII 回收 + 敏感环境变量加固**：
   - 当 `SandboxManager` 启用（或项目非信任）时，严禁 `LocalShellOperations::exec` 在宿主机无沙箱执行 `ShellSnapshot::prepare`（登录 Shell / `.bashrc`）：改为经由 `SandboxManager` 执行快照或自动禁用宿主机登录快照并记录诊断；禁止 `bashrc_path` 接受相对路径或非信任 `HOME`。
   - 为 `LocalShellOperations::exec` 绑定 RAII `ChildCleanupGuard`：在 Future 被提前 `Drop`（超时/取消）时自动执行 `kill_process_tree(pid)` 与 `untrack_detached_child_pid(pid)`，仅在正常 wait 回收后 disarm。
   - 扩充 `is_sensitive_subprocess_env_name` 覆盖 `PGPASSWORD`、`MYSQL_PWD`、`*_PASS`、`*_PASSWORD`、`*_AUTH`、`*_PRIVATE*`、`*_TOKEN`、`*_SECRET` 及代理凭据脱敏。
4. **`TOOLS-004` [P1 Functionality] 解除 `read` 工具 256 KiB 整文件硬拒绝 + 清理 LSP OS 线程胶水**：
   - 支持对大文件流式按行分页读取（`offset`/`limit`），避免仅仅因为整文件超过 256 KiB 便直接硬拒绝（保持单次返回字节预算上限防 OOM）；默认支持行号配置接线。
   - 利用 `W14-S9` 已改造为 `Send + Sync` 的 `kiana-lsp`，清理 `kiana-tools` 中针对 LSP 的冗余 OS 线程桥接（若仍存在）；同时将只读内置工具（`read`、`grep`、`find`、`ls`、`lsp` 等无写副作用工具）标注为 `kiana_agent_core` 的 `ConcurrencySafety::Shared`（联动 `W15-S4` `DEF-002` 并发读写屏障）。
5. **2026 前沿论文落地 — CodeComp (`2604.10235`) AST 结构化截断**：
   - 新增独立模块（如 `crates/kiana-tools/src/ast_truncate.rs`），基于预置的 `tree-sitter` + `tree-sitter-rust` / `tree-sitter-typescript` / `tree-sitter-python` 实现面向超大源码读取与工具输出的结构化 AST 摘要截断：
     - 当 `.rs` / `.ts` / `.tsx` / `.js` / `.py` 源码输出超过预算时，优先保留外层顶层签名（`fn`/`struct`/`enum`/`trait`/`impl`/`class`/`interface`/`def`/`import`/`use`）与目标行窗附近的完整代码块，折叠非目标函数体为 `/* ... N lines omitted ... */`（或 `# ... N lines omitted ...`），而非粗暴行截断；
     - 非支持语言或解析失败时优雅回退现有行截断逻辑。

## 3. 测试与验收（全部必须通过）
- 补充全面单测与安全红队测试：
  1. `TOOLS-001`：并发子代理 A/B 各自读取同一文件不触发跨作用域 `FILE_UNCHANGED_STUB`，A 写入后 B 用旧基线写入必触发 `FileChangedSinceRead`；
  2. `TOOLS-002`：`multi_edit` 同行前缀保真测试、多级缩进保持测试、原子写断电/符号链接拒绝测试；
  3. `TOOLS-003`：沙箱开启时不触发宿主无沙箱 `.bashrc` 执行；Future 中途 drop 后子进程树被回收；敏感环境变量被过滤；
  4. `TOOLS-004`：>300 KiB 文件分页读取成功；
  5. `CodeComp`：对大型 Rust / TypeScript / Python 文件执行 AST 结构化截断，验证签名保留、函数体折叠与回退路径。
- 架构与代码规范：严格遵守 `.config/arch-ratchet.json` 指标（新模块控制在合理行数，避免膨胀既有大文件）；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-tools -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-tools --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-tools --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W17-S2_result.md`。
