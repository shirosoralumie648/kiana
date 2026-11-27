# WP03-S4b：`config schema` 输出 + `kiana packages` 改名

【上一切片已提交（d03797d）：config get/set/unset/explain/validate CLI、validate 聚合指纹、空设置文件按 {} 处理与唯一的 with_lock_atomic 写盘路径；全量门禁与沙箱外复跑均已通过】

## 目标

1. `kiana config schema [--json] [--pretty] [--out <路径>]`：输出设置 JSON Schema，默认单行、`--pretty` 两空格缩进，两次执行字节相同，`--out` 原子写文件。
2. 资源配置 TUI 正式入口改名 `kiana packages`；`kiana config`（无单键子命令）打印一行弃用提示后转发到同一入口；两者 `--help` 除 usage 行外逐字相同，golden 分别为 `config.txt`、`packages.txt`。
3. 纯函数 `classify_config_invocation` 及其单测 `legacy_config_routes_to_packages_with_deprecation`（AC26(c)(d)）；帮助 golden（AC26(e)）。
4. 顶层 `--help` 的 Commands 段同步 packages（计划 S4 “改”里的 args.rs 帮助文案同步）。

## 已定实现决策（计划与既有实现冲突时按此执行，并在报告“偏离”里说明）

- AC27 写于 WP01-S8 之前；已发布的 `schemas/settings.schema.json` 由 `kiana-config` 的元数据表生成并被 `crates/kiana-config/tests/settings_schema_publish.rs` 逐字节锁定为 draft 2020-12、根 `additionalProperties: true`、80 个顶层键、`permissions.mode/defaultMode` 用 canonical 5 值 `enum`、`transport` 4 值 `enum`。
- 因此 `config schema` **必须复用同一真源** `kiana_config::settings::schema_meta::{generate_settings_schema, settings_schema_json, settings_schema_fields}`，不得在 CLI 里另写一份 schema，也不得修改 `schemas/settings.schema.json` 的字节。由此产生的偏离（报告里逐条写明）：
  - 根 `additionalProperties` 保持 `true`，AC27 的 `false` 不执行（WP01 计划 line 251 明确要求 true）。
  - `permissions.mode`/`defaultMode` 使用 canonical 5 值 `enum`，不引入 `x-kiana-allowed` 别名表。
  - `$schema` 保持 draft 2020-12，不降为 draft-07 子集。
  - 键数以元数据表为准（80 个顶层键）；AC27 的“59+14”是 WP01 之前的旧口径。
- 输出字节：默认 `kiana_json::stringify(&kiana_json::sort_js_keys(&generate_settings_schema())) + "\n"`；`--pretty` 直接调用 `settings_schema_json()`（= 两空格缩进 + 末尾一个换行，与 `schemas/settings.schema.json` 逐字节相等）。
- 测试文件名：S4a 的 CLI 用例在 `crates/kiana-coding-agent/tests/config_settings_cli.rs`（AC27 写的 `config_cli.rs` 是计划期命名）。schema 集成测试追加到 `config_settings_cli.rs`，用例名沿用 AC 的 `schema_json_is_deterministic_and_complete`。
- golden `crates/kiana-coding-agent/tests/golden/config_schema.json` 是 `schemas/settings.schema.json` 的字节副本。

## 触点

- `crates/kiana-coding-agent/src/cli/settings_command.rs`：`Command` 枚举（:40）、`usage()`（:44）、`parse_args`（:146）、`handle_settings_subcommand`（:239）、`run_command`（:270 起）。
- `crates/kiana-coding-agent/src/package_manager_cli.rs`：`config_command_usage()`（:1094）、`render_config_command_help()`（:1103）、`handle_config_command`（:2060）、`handle_config_command_inner`（:2077）；文件内单测 `help_text_matches_typescript_goldens`（:2903）、`usage_strings_are_verbatim`（:2927）。
- `crates/kiana-coding-agent/src/app.rs`：顶部注释第 1 条（:24）、步骤 9 注释（:381）。
- `crates/kiana-coding-agent/src/cli/args.rs`：`HELP_TEMPLATE` 的 Commands 段（:799-806）。
- 测试：`tests/config_settings_cli.rs`（`usage_errors_exit_two` :664 附近、`--help` golden 断言 :703）、`tests/package_command_paths.rs`（`shows_config_subcommand_help_verbatim` :228 起）。
- golden：`tests/golden/package_help/config.txt`（保持逐字节不变）、新增 `tests/golden/package_help/packages.txt`、新增 `tests/golden/config_schema.json`、`tests/golden/help.txt`、`tests/golden/help_with_extensions.txt`。

## 实现要求

### A. `config schema`（`cli/settings_command.rs`）

- `Command::Schema`；`usage()` 返回 `schema [--json] [--pretty] [--out <路径>]`（`用法：kiana config schema ...`，`--help` 单行输出，退出 0）。
- 在 `handle_settings_subcommand` 的 `match` 中接入 `("config", "schema")`，命中后**不要**创建 `SettingsManager`、不读信任记录、不读设置文件；解析参数后直接输出并退出 0。`--json` 接受但不改变输出（schema 恒为 JSON）。
- 失败与用法规则：
  - 重复 `--out`、`--out` 缺值、任何位置参数 → usage 错误，退出 2（`CommandError::usage`，走现有 `report`）。
  - `--out` 写失败（父目录不存在、目标是目录、无权限等）→ 退出 1，错误码 `io`，中文消息；失败后不得留下半截文件或临时文件。
  - 成功且带 `--out` 时 stdout 为空；不带 `--out` 时 JSON 写 stdout。
- 原子写：临时文件放在目标同目录（同一文件系统），文件名含 pid 且用 `create_new(true)`；`write_all` + `sync_all` 后 `rename`；任何错误路径删除临时文件。用 std 实现，不新增依赖。
- 所有 JSON 字节只经 `kiana-json`（`stringify`/`stringify_pretty`/`sort_js_keys`）。

### B. `kiana packages` 改名（`package_manager_cli.rs`）

- 新增公开纯函数与枚举（放在 `handle_config_command` 附近；不启动 TUI、不读文件、不打印）：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigRoute {
    /// 打开资源配置 TUI；`deprecated` 表示调用名是旧的 `config`。
    Packages { local: bool, trust: Option<bool>, deprecated: bool },
    /// `--help`；`deprecated` 表示调用名是旧的 `config`。
    Help { deprecated: bool },
    /// 首个参数不是 `config`/`packages`。
    NotHandled,
}

pub fn classify_config_invocation(args: &[String]) -> ConfigRoute
```

规则：首参不是 `config`/`packages` → `NotHandled`；剩余参数中出现 `-h|--help` → `Help`（help 优先级与现状一致，允许出现在任意位置）；`-l|--local`、`-a|--approve`、`-na|--no-approve` 累积（后出现者覆盖信任值）；其余 token 不影响分类，由 handler 校验。
- `handle_config_command_inner` 的命令名判断放宽为 `config | packages`，用 `classify_config_invocation` 路由；`help` 渲染 `render_config_command_help(invoked_as)`，usage 行随调用名变化，正文逐字不变。
- `Packages` 分支沿用现有校验循环：未知开关 → `Unknown option {argument} for "{command}".` + 提示行，退出 1；位置参数 → config 下保持 `未知配置子命令 {argument:?}。`、packages 下用 `无效参数 {argument:?}。`，退出 2，两者用法行都随调用名。校验通过且 `deprecated == true` 时，在创建设置管理器/打开 TUI **之前**向 stderr 打一行（不染色、用 `APP_NAME` 拼接，kiana 下逐字为）：

```
"kiana config" is deprecated; use "kiana packages"
```

- `--help` 不打印弃用行：现有 `kiana config --help` 的 stderr 必须保持为空（`tests/config_settings_cli.rs:704` 与 `package_command_paths.rs` 已断言）。
- 新增 `packages_command_usage()` 返回 `kiana packages [-l] [--approve|--no-approve]`；`config_command_usage()` 逐字保持不变（错误提示与既有 golden 依赖它）。
- 单测：
  - 新增 `legacy_config_routes_to_packages_with_deprecation`：`["config"]` → `Packages{local:false, trust:None, deprecated:true}`；`["config","-l"]` → `local:true`；`["config","-l","--approve"]` → `trust:Some(true)`；`["packages","-l","--no-approve"]` → `deprecated:false, trust:Some(false)`；`["config","--help"]` → `Help{deprecated:true}`；`["packages","--help"]` → `Help{deprecated:false}`；`["install"]` → `NotHandled`。
  - `help_text_matches_typescript_goldens` 改为 `render_config_command_help("config")` 对 `config.txt`、`render_config_command_help("packages")` 对 `packages.txt`；并断言把 packages 文本中的 `kiana packages` 替换回 `kiana config` 后与 config 文本逐字相等。
  - `usage_strings_are_verbatim` 增补 `packages_command_usage()`。
- 新 golden `tests/golden/package_help/packages.txt`：与 `config.txt` 仅 usage 行不同（`  kiana packages [-l] [--approve|--no-approve]`），其余字节（含末尾空行）完全一致。
- 集成测试：`tests/package_command_paths.rs` 新增 `shows_packages_help_verbatim`（`handle_config_command(&["packages","--help"])` → HANDLED、stdout 等于 packages golden、stderr 为空）；现有 config 帮助用例保持通过。
- `tests/config_settings_cli.rs::usage_errors_exit_two` 的子命令帮助循环加入 `"schema"`（仍是一行、含 `用法` 与 `kiana config schema`）；不得删除或放宽既有断言。

### C. 顶层帮助（`cli/args.rs`）

`HELP_TEMPLATE` 的 Commands 段：

- 资源配置行改为 `  {app} packages [-l]             Open TUI to enable/disable package resources (Tab switches scope)`（描述文字不变，对齐列不变）。
- 紧跟一行 `  {app} config [-l]               Deprecated alias for packages`。
- `<command> --help` 行的命令列表加入 `packages`（保留 `config`）。
- 同步更新 `tests/golden/help.txt`、`tests/golden/help_with_extensions.txt`（除上述行外逐字不变）。

### D. 文档注释

- `app.rs` 顶部注释第 1 条与步骤 9 的注释改为“资源配置入口：`packages` 为正式名，`config` 为弃用别名”。
- `package_manager_cli.rs` 中 `handle_config_command`、`render_config_command_help`、`config_command_usage` 的文档注释同步新行为（保留 TS 溯源注释可有可无）。
- `cli/mod.rs` 文件数与模块列表不变（本切片不新增文件）。

## 测试要求

- `config_settings_cli.rs` 新增 `schema_json_is_deterministic_and_complete`：
  - `schema --json` 连跑两次 stdout 字节相同、单行、以 `\n` 结尾；与 `kiana_json::stringify(&sort_js_keys(&generate_settings_schema())) + "\n"` 逐字节相等；解析后根 `type == "object"`、`$schema` 含 `2020-12`、`additionalProperties == true`。
  - 顶层 `properties` 的键集合覆盖 `settings_schema_fields()` 的每个顶层键，数量与去重后的键数相等。
  - `properties.permissions` 下 `mode` 与 `defaultMode` 的 `enum` 等于 canonical 5 值（read-only/workspace/default/accept-edits/bypass）；`properties.transport.enum` 等于 4 个 kebab 值。
  - `schema --pretty` stdout 与 `include_bytes!("golden/config_schema.json")`、`settings_schema_json()` 三者逐字节相等。
  - `schema --pretty --out <新路径>` 退出 0、stdout 为空、文件字节等于 golden；重复执行两次字节不变。
  - `schema --out <缺失父目录>/schema.json` 退出 1 且文件不存在；`--out` 指向已存在目录 → 退出 1 且目录仍存在。
- 所有新断言只用既有测试辅助（`Workspace`/`assert_exit`/`json_line`），不得改动进程环境变量。

## 自检与报告

见 tail。

## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化；`--out` 的原子写用 std 实现。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p kiana-coding-agent`；不要为了通过检查而重排无关代码。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`docs/plans/`、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言；golden 只允许按本任务要求修改/新增。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`（`stringify`、`stringify_pretty`、`sort_js_keys`）。
- 单线程事件循环：保持 `spawn_local`/`Rc`/`RefCell` 现状，本切片不引入线程。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：`crates/kiana-coding-agent/src/cli/settings_command.rs`、`src/package_manager_cli.rs`、`src/app.rs`、`src/cli/args.rs`、`tests/config_settings_cli.rs`、`tests/package_command_paths.rs`、`tests/golden/package_help/packages.txt`（新增）、`tests/golden/config_schema.json`（新增）、`tests/golden/help.txt`、`tests/golden/help_with_extensions.txt`。需要改其它文件时先在报告里说明理由。

## 构建环境

- 所有 cargo 命令前加 `RUSTC_WRAPPER=`（例如 `RUSTC_WRAPPER= cargo check -p kiana-coding-agent --all-targets`）。
- 构建产物目录与 `TMPDIR` 已由环境配置，不要改 `.cargo/config.toml`。
- 沙箱内本地 TCP/网络相关用例会失败，属预期；报告里列出失败用例名并注明“沙箱拒绝本地监听”。不要为绕过沙箱改代码或用 `#[ignore]`。

## 自检（必须实际运行，报告附退出码与关键输出）

| 命令 | 期望 |
|---|---|
| `RUSTC_WRAPPER= cargo check -p kiana-coding-agent --all-targets` | 0 |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test config_settings_cli` | 0（新用例全过） |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test package_command_paths` | 0（沙箱 TCP 用例除外，逐条列出） |
| `RUSTC_WRAPPER= cargo nextest run -p kiana-coding-agent --test args --test cli_smoke --test config_cli` | 0（顶层帮助 golden 断言） |
| `RUSTC_WRAPPER= cargo clippy -p kiana-coding-agent --all-targets` | 0，新代码无告警 |
| `RUSTC_WRAPPER= cargo fmt --check -p kiana-coding-agent` | 0 |
| `git diff --stat -- Cargo.lock` | 空 |
| `find crates -name '*.snap.new'` | 空 |
| `git status --porcelain`（自查：只出现允许的文件） | 见上 |

## 报告格式

把最终报告写进 `-o` 指定的路径（中文），按以下六节：

1. **变更文件**：逐个文件一句话，附可点击路径。
2. **实现要点**：schema 输出字节规则、`--out` 原子写失败清理、`classify_config_invocation` 分类表、弃用行打印时机、帮助文本参数化方式。
3. **测试与 golden**：新增/修改的用例名与断言；两份 help golden 与 `config_schema.json` 的来源与逐字节关系。
4. **自检结果**：上表逐行退出码 + 关键输出；沙箱预期失败清单。
5. **Cargo.lock**：`git diff --stat -- Cargo.lock` 为空。
6. **偏离与风险**：与计划/AC 的偏离（至少写 AC27 的 additionalProperties/enum/draft/键数四项）、未覆盖项、遗留风险。

完成后不要提交；在报告末尾用一行列出工作区 `git status --porcelain` 的实际输出。
