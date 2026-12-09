# Slice `W17-S5`: `kiana-resources` P0 供应链安全/`@import` 隔离/软链防环 + System Prompt 动静分层

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-resources/**` 与结果报告 `docs/plans/slices/W17-S5_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-extensions`（`W17-S3`）、`kiana-config`（`W16-S4`）、`kiana-theme`（`W16-S7`）、`kiana-core`（`W15-S6`）均已完成；可阅读 `reports/crate-gap-audit/kiana-resources.md`。

## 2. 核心整改清单（P0 全清 + 高 ROI P1）
1. **`RES-01` [P0 Security] 包管理器供应链安全全面加固**：
   - `package/npm.rs`：npm/pnpm/bun 安装参数默认全部追加 `--ignore-scripts`，立即移除 pnpm 的 `--config.strict-dep-builds=false`（仅在显式受控选项 `allow_lifecycle_scripts == true` 时放行）。
   - `package/parse.rs` & `package/paths.rs`：严格校验 npm 包名（符合 npm naming rules，禁止 `..`、反斜杠、控制字符、`-` 前缀与越界路径），并在 `get_managed_npm_install_path` 补齐 `resolve_managed_path` 根包含校验。
   - `package/git.rs` & `package/exec.rs`：拒绝以 `-` 开头或含控制字符的 `git ref`；所有 `git clone`/`fetch`/`checkout` 均插入 `--` 参数分隔符，强制设置 `GIT_TERMINAL_PROMPT=0`，附加 `-c core.hooksPath=/dev/null -c core.fsmonitor=false`；为子进程执行增加可配置超时与 `kill_on_drop(true)`。
   - `package/resolve.rs` & `package/discover.rs`：`collect_files_from_manifest_entries` 与 `resolve_extension_entries` 对解析后的 `canonicalize` 路径执行 `starts_with(canonical_root)` 边界校验，拒绝 Manifest 路径逃逸出包根目录。
   - 增加托管包目录 SHA-256 完整性校验工具（可选/记录与验证），检测托管包被外部篡改并记录诊断。
2. **`RES-02` [P0 Security] `@import` 凭据边界收敛、排除规则强制与 XML 防逃逸**：
   - `loader/instruction_imports.rs`：按来源（Origin）严格分域 `allowed_roots`：
     - `Project` 来源指令的 `@import` 仅允许访问 `[project_root, cwd, additional_dirs]`，**严禁**访问 `agent_dir` 及 `managed_file.parent()`；
     - 无论何种来源，对敏感凭据路径（`auth.json`、`mcp-auth.json`、`*.key`、`*.pem`、`.env`、`.env.*`、`sessions/`）实施显式 deny-list 拦截！
   - `loader/instructions.rs`：将 `excludes` 递归传入 `expand_imports`/`resolve_import`，每个展开目标都必须通过 `excludes` 检查；在 `read_file` 中使用 `File::take(max_read_bytes)` 封顶单文件读取字节数，并拒绝含 NUL 字节的二进制文件或非法非文本扩展名。
   - `InstructionEscape::escape_content`：对 `</project_instructions`、`</project_context` 及 `<project_instructions` / `<project_context` 执行大小写不敏感转义，彻底阻断 XML 区块逃逸。
3. **`RES-03` [P0 Correctness] Skill 与 Package 递归扫描符号链接环检测与深度上限**：
   - 在 `skills/discover.rs::load_skills_from_dir_internal`、`package/discover.rs::collect_files_inner` 与 `collect_skill_entries_inner` 引入统一递归遍历上下文：维护 `visited_dirs: HashSet<PathBuf>`（存 `canonicalize` 后规范路径，Unix 可辅以 `(dev, ino)`）与 `MAX_SCAN_DEPTH = 32`。
   - 遇到自环/互环软链或超深目录时记录 `Warning` 级 `ResourceDiagnostic` 并安全跳过，绝不栈溢出。
4. **`RES-05` & `RES-06` [P1 Correctness & Performance] Skill 参数单遍替换 + System Prompt 动静分层边界**：
   - `RES-05`：修复 SkillTool 参数替换（单遍扫描支持 `$1`/`${1}`/`$name`/`${name}`/`$ARGUMENTS`，杜绝二次替换与引号参数断裂）。
   - `RES-06`：在 `crates/kiana-resources/src/system_prompt.rs` 中为 `SystemPromptSections` 增加稳定分级元数据（`CacheTier::{GlobalStatic, SessionStatic, Dynamic}`）与显式静态/动态边界标记（`DYNAMIC_BOUNDARY`），规范段序为「全局静态段（`preamble`/`docs`，剥离机器绝对路径至动态段）→ 稳定段（`tools`/`rules`）→ `DYNAMIC_BOUNDARY` → 动态段（`project_context`/`skills`/`cwd`/`git_status`/`memory`/`planning`）」，保持既有公开 API 向后兼容。

## 3. 测试与验收（全部必须通过）
- 补充全面单测与安全红队测试：
  1. `RES-01`：npm 参数含 `--ignore-scripts` 且不含 `--config.strict-dep-builds=false`；非法 npm 包名（`../evil`、`--flag`）与 `-` 前缀 git ref 被拒；Manifest `../../etc/passwd` 逃逸被拒；
  2. `RES-02`：Project 指令 `@import` 指向 `agent_dir/auth.json`、`mcp-auth.json`、`.env` 或被 `excludes` 命中文件全部拦截；含 NUL 二进制文件与超大文件被截断/拒绝；大小写变体 `</PrOjEcT_CoNtExT>` 被转义；
  3. `RES-03`：构造自环软链（`ln -s . loop`）与互环软链（`a -> b -> a`），验证 `load_skills_from_dir` 与 package 扫描不崩溃且产出循环诊断；
  4. `RES-05/06`：验证 Skill 参数单遍替换无二次替换、System Prompt 静态段排在动态段及 `DYNAMIC_BOUNDARY` 之前。
- 架构与代码规范：遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-resources -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-resources --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-resources --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W17-S5_result.md`。
