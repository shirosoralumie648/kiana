# WP04-S7 权限文档补全与六 crate 回归

基线为 `ce513e03dd6885f955eb3dde5048d6790ae52659`（WP04-S6）。

## 1. 目标达成

| 项目 | 验收记录 |
| --- | --- |
| WP04-AC28 文档 | 权限指南在「settings 规则对象」后依次新增「括号语法」「路径 glob」「域名规则」。在「精确 argv 规则」后新增「工作区边界键」，在 12 项「匹配顺序」后新增「规则诊断」。同步更新 CLI 及 settings 规则表、场景示例和排查条目。 |
| WP04-AC28 配套文档 | settings 的 `permissions` 对象表补齐 glob、domain、三对边界键及完整 JSON 示例。CLI 补 `--ask`、三种语法、四个命令示例及报错出口。skills 的 `allowed-tools` 区分 Bash 精确、前缀、通配和读写 glob。常见误解第 17 条说明根和 `chdir`。 |
| WP04-AC28 回归 | 全量重跑 4,307 通过、77 失败、11 跳过，权限 crate 257 项全过。clippy 退出 0，fmt 检出基线格式差异。六 crate 全绿门禁未通过，见第 3 节。 |
| DoD 4 | 核对 `settings_engine`、`apply_flags` 与 `rule_from_settings_value_with_diagnostics` 的诊断收集，CLI overrides 的运行期摘要，`/permissions` 面板的按键去重，以及 skills 的 `invalid` 列表。任务指定的旧文案搜索范围内零命中，面板测试第 1326 行的负断言保留。 |
| DoD 5 | 两份设置与权限指南已更新。`ARCHITECTURE.md:115` 仍列 `kiana-core, kiana-sandbox` 两个内部依赖，附录 A 的 `url 2.5.8` 和 `ignore 0.4.33` 均已核对。 |

DoD 5 的三项文档原文摘录均来自权限指南。

- 根与 Claude Code 差异。限制与排查写道「Kiana 的 `/` 和 `./` 都指向工作区根，主机绝对路径用 `//`。Claude Code 的 `/` 指向 settings 来源根，迁移时要核对规则依赖的根。」路径 glob 表还写明 `./` 是「第一个工作区根，模式锚定到根」。
- 域名通配。域名规则写道「域名规则不支持通配符，任意位置的 `*` 都会产生 `invalid-domain`，例如 `*.example.com`。」
- 边界键与 bypass。工作区边界键写道「当前在 `bypass` 模式下仍然拒绝，是否保留该行为待产品确认。」

## 2. 改动清单

| 文件 | 位置 | 新增 / 删除 | 改动 |
| --- | --- | ---: | --- |
| `docs/guide/permissions.md` | 权限层什么时候启用、权限模式、规则参考（五节位于 245、264、283、328、372 行）、配置与持久化、常见规则示例、限制与排查 | +143 / 33 | 补齐五节，更新现有语法、优先级、诊断说明及用法。 |
| `docs/guide/settings.md` | 「permissions 对象」 | +23 / 2 | 新规则对象、两个拼写的边界键、合法 JSON 示例及恢复说明。 |
| `docs/guide/cli.md` | 「权限」「限制与排查」 | +22 / 8 | 新增 flag、规则和示例，说明诊断及退出码，校正默认策略。 |
| `docs/guide/skills-and-extensions.md` | 「frontmatter 参考」的 `allowed-tools` 表 | +6 / 4 | 更新 Bash 三形态及路径 glob，补 WebFetch 域名写法。 |
| `docs/COMMON_MISTAKES.md` | 第 17 条 | +16 / 0 | 记录 glob 根、相对路径及进程 cwd 的关系。 |
| `docs/plans/slices/WP04-S7_result.md` | 全文 | +149 / 0 | 记录验收、验证和偏差。 |

Rust 源码与测试 diff 均为空，本切片没有纯注释修正。

## 3. 验证输出

Rust 命令使用 `RUSTC_WRAPPER=` 和 `CARGO_TARGET_DIR=/data/cargo-target`。六 crate 的包参数均为 `-p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent`。全量 nextest 重跑沿用首轮参数，并把 `KIANA_CODING_AGENT_DIR` 指向 `/tmp/kiana-wp04-s7-agent.2l3fuf`，隔离本地会话目录。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo nextest run`（六 crate，首轮） | 100 | 300 个测试二进制，4,384 个测试执行，4,300 通过，84 失败，11 跳过。其中一个慢用例最终通过。 |
| `cargo nextest run`（同一命令，重跑） | 100 | 4,384 个测试执行，4,307 通过，77 失败，11 跳过。首轮 7 项恢复，无新增失败。 |
| `cargo clippy`（六 crate） | 0 | `Finished dev profile [unoptimized + debuginfo] target(s) in 1m 57s`。六个 crate 依次产生 8、4、7、7、11、2 条既有 warning，合计 39 条，依赖 crate 另有 warning。Rust 源码和构建清单与 HEAD 一致。 |
| `cargo fmt --check`（六 crate） | 1 | `kiana-session` 的 18 个基线文件报告 54 处格式差异，首处见 `src/agent_session/core_init.rs:126`。当前 stable rustfmt 1.10.0，两套已安装的 rustfmt 复核得到相同差异。 |
| `rg -n "^kiana-permissions\s+->" ARCHITECTURE.md` | 0 | 原始匹配见下。 |
| 附录 A 依赖版本核对（`rg -n`） | 0 | 原始命令与匹配见下。 |
| `grep -rn "Ignored malformed" crates/*/src docs/guide docs/COMMON_MISTAKES.md scripts` | 1 | 空输出，表示零命中。 |
| `rg -n -F 'Ignored malformed' crates/kiana-interactive/tests/permissions_dialog.rs` | 0 | 原始匹配见下。 |
| `git diff --stat -- Cargo.toml Cargo.lock schemas` | 0 | 空输出。 |
| `git diff --stat` | 0 | 全工作树列出 15 个已跟踪 Markdown，含开工前的 10 份规划文档。本切片已跟踪文件的限定范围统计见下。 |
| `git diff --check` | 0 | 空输出。 |
| `git status --porcelain` | 0 | 开工已有 10 项已跟踪改动与 32 项未跟踪条目，最终与开工状态比较只增加本切片六项，见下。 |
| `python3 /tmp/kiana-wp04-s7-doc-audit.py` | 0 | 校验五节标题、12 项顺序、原六条安全说明、五段块级和五段行内 JSON、四条 CLI 示例、skills 两条原说明与常见误解第 17 条。 |

nextest 汇总如下。

```text
Summary [ 205.265s] 4384 tests run: 4300 passed (1 slow), 84 failed, 11 skipped
Summary [ 193.359s] 4384 tests run: 4307 passed (1 slow), 77 failed, 11 skipped
```

两轮的权限 crate 均通过 257 个用例。`parses_all_permission_flags`、`invalid_permission_rule_exits_1_in_print_mode`、`rule_paths_do_not_follow_process_cwd`、`domain_rule_parse_match_and_shell`、`boundary_keys_parsing` 和 `permission_snapshot_dedupes_rule_diagnostics` 均通过。11 项跳过来自既有测试配置。

`kiana-config::settings_manager concurrent_setters_are_never_dropped_from_the_write_queue` 两轮均标记为慢用例，分别在 181.300 秒和 170.915 秒通过。

隔离 agent 目录后，以下七个 `kiana-session` 的 `work_context::tests` 用例由 `EROFS` 失败变为通过。

- `clearing_the_focus_marker_and_corrupt_data_fail_closed`
- `delegate_created_works_do_not_require_focus`
- `legacy_opt_in_bypasses_focus_required`
- `resolve_scope_applies_focus_and_excludes_other_work`
- `resolve_scope_survives_a_marker_that_is_pruned_from_the_projection`
- `unavailable_scope_fails_closed_unless_explicitly_degraded`
- `work_focus_required_when_a_user_work_exists_without_focus`

重跑的 77 项失败与首轮对应项一致。`kiana-coding-agent` 46 项、`kiana-config` 21 项、`kiana-resources` 2 项报告本地监听或 socket 错误。`kiana-interactive` 1 项、`kiana-session` 7 项涉及 bubblewrap、collector 监听或 shell 结果断言。部分 shell 用例只报告断言失败，`bash_command_runs_and_clears_bash_mode` 等用例直接显示 `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`。独立 socket 探针退出 0，确认 `AF_INET` 与 `AF_NETLINK/NETLINK_ROUTE` 均返回 `EPERM`，`AF_UNIX` 可创建。原始日志和逐项对比文件 `nextest.failure-diff.txt` 保存在 `/tmp/kiana-wp04-s7-regression.4zT3rU/`。

两处架构核对及面板测试的原始匹配如下。

```text
115:kiana-permissions   -> kiana-core, kiana-sandbox
```

```bash
rg -n "^\| (ignore|url) \|" ARCHITECTURE.md
```

```text
2129:| url | 2.5.8 | — |
2142:| ignore | 0.4.33 | — |
```

```text
1326:            .all(|error| !error.contains("Ignored malformed"))
```

以下是按切片文件限定的 `git diff --stat` 输出。新报告由 `git status --porcelain` 列出。

```text
 docs/COMMON_MISTAKES.md             |  16 ++++
 docs/guide/cli.md                   |  30 ++++--
 docs/guide/permissions.md           | 176 +++++++++++++++++++++++++++++-------
 docs/guide/settings.md              |  25 ++++-
 docs/guide/skills-and-extensions.md |  10 +-
 5 files changed, 210 insertions(+), 47 deletions(-)
```

与开工状态相比，`git status --porcelain` 新增以下条目。

```text
 M docs/COMMON_MISTAKES.md
 M docs/guide/cli.md
 M docs/guide/permissions.md
 M docs/guide/settings.md
 M docs/guide/skills-and-extensions.md
?? docs/plans/slices/WP04-S7_result.md
```

临时工作区中用本轮构建的 `kiana --print` 验证了 CLI 行为。`/permissions` 在四个 flag 单独使用时均输出 `mode: workspace`，显式 `--permission-mode default` 输出 `mode: default`。五次命令均退出 0。三条非法规则均退出 1，stderr 区分有无诊断 code。

```text
Error: Invalid --deny rule "Bash(git *": unbalanced-bracket: 规则的工具名或括号不完整
Error: Invalid --allow rule "Bash(git *"
Error: Invalid --allow rule "glob:actions=read:./src/[": invalid-glob: 路径 glob 编译失败：error parsing glob '/src/[': unclosed character class; missing ']'
```

把 settings 文档示例原样写入临时文件，用 `--settings` 加载后运行 `--print /permissions`，退出 0。输出包含 `mode: default`、`glob:actions=read:./src/**` 和 `domain:docs.example.com`。

## 4. 与任务书的偏差

- CLI 正常启动先创建会话，再把 `--allow`、`--deny`、`--ask` 和 `--add-dir` 叠加到会话策略。没有设置与环境变量配置时，会话使用 `workspace`。任务书的 `default` 是直接调用 `PermissionEngine::from_settings_and_flags` 构造引擎的回退。文档分别说明两种入口，避免把 `workspace` 的默认放行范围误写成 `default`。依据 `crates/kiana-session/src/agent_session/core_init.rs:207`、`crates/kiana-coding-agent/src/app.rs:2671` 与 `crates/kiana-permissions/src/policy.rs:1189`。
- CLI 诊断带 code 的条件是存在 Error 诊断或 glob 编译失败。被丢弃的规则在没有 Error 诊断时也会触发启动错误，消息只有 `Invalid --<flag> rule "..."`。`Bash(git *` 的退出码测试实际传的是 `--deny`，该路径显示 `unbalanced-bracket`。`unknown-tool-content` 在 Ask/Deny 收紧时仍是 Warning，能够保留限制规则。任务书的通用恢复描述也有例外，动作列表或非空模式缺失的 `glob:` 文本会被丢弃，保留的非法 glob 可按动作收紧。依据 `crates/kiana-coding-agent/src/cli/args.rs:336`、`crates/kiana-coding-agent/tests/permission_cli.rs:235` 与 `crates/kiana-permissions/src/rule_parse.rs:167`。
- `ApplyPatch` 在当前解析器中归一为 `applypatch`，会产生 `unknown-tool-content`。工具名 `apply_patch` 才生成写动作 glob。依据 `crates/kiana-permissions/src/rule_parse.rs:278` 与同文件的 `normalize_tool`。
- 路径 glob 在执行请求分析不完整时保守匹配 Ask/Deny。对于可分析的请求，只检查规则覆盖的动作和对应路径，模式未编译时也按这一范围收紧。Allow 至少需要一个已分析的目标路径。依据 `crates/kiana-permissions/src/policy.rs:614`。
- `Bash(cmd:*)` 的前缀含换行时不会生成前缀规则，当前解析器会走精确命令分支。裸文本路径识别接受 Windows 盘符绝对路径和双反斜杠 UNC，单反斜杠起首不触发路径分支。文档采用这两个更窄的匹配口径。依据 `crates/kiana-permissions/src/rule_parse.rs:416` 和 `:469`。
- 启动时分支、恢复处置和动作限定都按 WP04-S6 源码记录。开工时已有其它规划文件与日志改动，HEAD 与任务书一致。第 3 节的全工作区状态包含这些既有条目。

## 5. 未做/偏离

- `kiana doctor` 的规则诊断展示留给 WP19。边界键仍只读取 `permissions` 对象，Claude Code 顶层键兼容性和 bypass 口径仍待确认。
- 域名规则当前拒绝通配符。`path:` 保留路径前缀语义，显式 glob 由 `glob:`、括号语法或 settings 的 `glob` 字段表达。
- 六 crate nextest 全绿仍受本次执行环境限制。未处理 `kiana-session` 基线格式差异，修正会超出本切片的 Markdown 范围。
- 可后续同步 `crates/kiana-permissions/src/lib.rs` 的决策顺序说明与 `policy.rs` 对 bypass 的注释。`crates/kiana-interactive/src/components/permissions_dialog.rs:509` 的说明也可区分丢弃与限制规则降级后的 `Some`。
- `crates/kiana-permissions/src/policy.rs` 的 `parse_text_rule` 与 `crates/kiana-coding-agent/src/app.rs` 的 CLI overrides 独立维护空规则的诊断恢复。`crates/kiana-config/src/settings/strict.rs` 与边界键运行时解析也各自维护键名。后续可以用契约测试覆盖这些入口的差异，避免改动一处后另一处漂移。

## 6. 风险

- 旧 skills 依赖 `Bash(git status)` 前缀语义时，升级后只匹配精确命令，保留前缀匹配需改写为 `Bash(git status:*)`。Claude Code 配置迁移要核对目标工作区根与原 settings 来源根，主机绝对目标使用 `//`。
- 若调整诊断严重级、恢复处置或模式默认值，应同时核对 CLI 启动报错、会话摘要、面板按键去重与 skills 无效规则记录。glob 的根解析、shell 路径与主机分析输出改变时也要同步匹配文档。
- WP07 的项目信任复用「未受信项目规则不能自动 Allow」和「边界拒绝先于持久及会话批准」。WP08 的执行沙箱依赖同一工作区根及读写范围，需验证权限 `bypass` 与沙箱模式组合；权限层先行拒绝仍有独立语义。
