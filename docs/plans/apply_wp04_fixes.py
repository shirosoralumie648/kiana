#!/usr/bin/env python3
"""Apply the verified corrections to WP04-permission-rules.md.

Every replacement asserts its expected occurrence count before applying.
Run: python3 -I /tmp/kplan/apply_wp04_fixes.py
"""

import io
import sys

PATH = "/tmp/kplan/plan/WP04-permission-rules.md"

with io.open(PATH, "r", encoding="utf-8") as f:
    text = f.read()

failures = []
applied = []


def rep(old, new, count=1, label=""):
    global text
    n = text.count(old)
    if n != count:
        failures.append(f"{label or old[:40]!r}: expected {count}, found {n}")
        return
    text = text.replace(old, new)
    applied.append(label or old[:40])


# --- plain range corrections are applied AFTER structural edits (bottom) ---

# --- D rows -----------------------------------------------------------------

rep(
    "| D6 | glob 语义：显式根前缀（`//`、`~/`、`/`、`./`）一律锚定到对应根；只有裸模式（无根前缀）按 gitignore：无 `/` 匹配任意深度、带 `/` 锚定工作区根。末尾 `/**` 表示「目录本身 + 子树」，用 `src/` 形式锚定，不采用 Claude 的任意深度扩张。匹配前必须 `strip_prefix(root)`，只把相对路径交给 `matched_path_or_any_parents`（它遇到绝对路径会 panic，见 `ignore-0.4.33/src/gitignore.rs:208-260`） | 复用 gitignore 语义；显式根锚定让 `./package.json` / `~/notes.txt` 符合「精确路径」直觉，同时避免 Claude 的 `src/**` 匹配到任意 `src/` 目录 |",
    "| D6 | glob 语义：显式根前缀（`//`、`~/`、`/`、`./`）一律锚定到对应根；只有裸模式（无根前缀）按 gitignore：无 `/` 匹配任意深度、带 `/` 锚定工作区根。末尾 `/**` 表示「目录本身 + 子树」，用 `src/` 形式锚定，不采用 Claude 的任意深度扩张。匹配前必须 `strip_prefix(root)`，只把相对路径交给 `matched_path_or_any_parents`：它先 `strip` 再 `assert!(!path.has_root())`，路径不在 matcher root 下会 panic（`ignore-0.4.33/src/gitignore.rs:234-256`），不是「传绝对路径就 panic」。**与 Claude 的偏差**：Claude `patternWithRoot` 会剥掉显式 `./` 并返回 `root: null`（`filesystem.ts:853-935`），即 `./package.json` 与 `package.json` 同义（任意深度）；Kiana 有意让显式 `./` 锚定根，AC04 锁定该偏差 | 复用 gitignore 语义；显式根锚定让 `./package.json` / `~/notes.txt` 符合「精确路径」直觉，同时避免 Claude 的 `src/**` 匹配到任意 `src/` 目录 |",
    1,
    "D6",
)

rep(
    "| D8 | Domain：规则 host 与请求 host 都先规范化（trim、拒绝空/`://`/`/`/`?`/`#`/空白/`*`、剥离单个数字端口、IDNA 小写、IPv6 去括号）；精确相等，大小写不敏感。Allow 只对 `ActionKind::Network` 生效；Deny/Ask 对 Network 与 Execute（`ShellAnalysis` 里的 `VirtualOperation::WebFetch`）生效；请求没有 host 时不匹配 | 抄 codex `normalize_network_rule_host`；`WebFetch(domain:)` 的 Allow 不应变成对 `curl` 的放行 |",
    "| D8 | Domain：规则 host 与请求 host 都先规范化（trim、拒绝空/`://`/`/`/`?`/`#`/空白/`*`、剥离单个数字端口、IPv6 去括号）；ASCII 大小写不敏感；非 ASCII 域名两侧都经 `url::Host::parse` 转 punycode 后比较（codex `normalize_network_rule_host` 只做 `to_ascii_lowercase`、**没有** IDNA/punycode，这一步是 Kiana 的扩展，不要声称照抄了 codex）。规则解析失败（通配符、URL 片段、空 host）报 `invalid-domain`。请求侧 `web_fetch` 的 `url`/`urls` 用 `url` crate 解析取 `host_str()`；shell 的 `url_host` 保持现有手写解析。Allow 只对 `ActionKind::Network` 生效；Deny/Ask 对 Network 与 Execute（`ShellAnalysis` 里的 `VirtualOperation::WebFetch`）生效；请求没有 host 时不匹配 | 抄 codex `normalize_network_rule_host`（`rule.rs:170-222`）的校验与端口处理；`WebFetch(domain:)` 的 Allow 不应变成对 `curl` 的放行 |",
    1,
    "D8",
)

rep(
    "| D10 | 边界键只放在 `permissions` 对象内；私有字段放在 `PermissionEngine`，不扩 `PermissionPolicy` 的公开字面量；边界 Deny 插在 Deny 规则 / virtual Deny 之后、`.git`/`.kiana` Ask 之前；`denyInsteadOfPrompting` 在 `evaluate` 返回前把所有 Ask 改写成 Deny。现有 `evaluate` 在 bypass 下不是短路返回：Deny 规则与 virtual Deny 仍生效，所以边界 Deny 同样在 bypass 下生效（见开放问题 2） | 避免新增公开结构体字段导致全仓 12 处 `PermissionFlags` / 8 处 `PermissionRequest` 之外的更多改动；边界 Deny 与 Deny 规则同级，保持「显式拒绝对任何模式都有效」 |",
    "| D10 | 边界键只放在 `permissions` 对象内；私有字段放在 `PermissionEngine`，不扩 `PermissionPolicy` 的公开字面量；边界 Deny 插在 Deny 规则 / virtual Deny 之后、`.git`/`.kiana` Ask 之前，判定复用 `base_decision` 的同一谓词（Read 用 `paths_strictly_within_workspace`、Write 用 `paths_inside`、Execute 用 `paths_within_workspace`），因此 `/dev/null` 只在 Execute 上豁免；`denyInsteadOfPrompting` 在 `evaluate` 返回前把所有 Ask 改写成 Deny。`evaluate` 在 bypass 下不是短路返回：Deny 规则与 virtual operation Deny 仍生效（安全地板 `request_floor_denial` 另由调用方的 `allow_bypass` 关闭，边界键不沿用该旁路），所以边界 Deny 同样在 bypass 下生效（见开放问题 2） | 代价可控：`PermissionFlags` 加 `ask` 只影响 9 处字面量中的 2 处全字段字面量（`app.rs:2490`、`tests/permission_cli.rs:26`），其余 7 处有 `..Default::default()`；`PermissionRequest` 只有 1 处真实构造（`memory_wiring.rs:1250`）需要补 `hosts`。边界 Deny 与 Deny 规则同级，保持「显式拒绝对任何模式都有效」 |",
    1,
    "D10",
)

rep(
    "| D12 | `PermissionRule` 仍可 `Clone + PartialEq + Eq`：`PathGlobPattern` 手写 `PartialEq`/`Eq` 只比较 `source`/`root`/`pattern`/`actions`，不比较 `Option<Arc<Gitignore>>` | 现有大量测试与 `remove_rule_value_in_place` 依赖 `PartialEq`；`Gitignore` 不实现 `PartialEq` |",
    "| D12 | `PermissionRule` 仍可 `Clone + PartialEq + Eq`：`PathGlobPattern` 手写 `PartialEq`/`Eq` 只比较 `source`/`root`/`pattern`/`actions`，不比较 `Option<Arc<Gitignore>>` | 现有大量测试与 `remove_rule_value_in_place`（`crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:445`）依赖 `PartialEq`；`Gitignore` 不实现 `PartialEq` |\n| D13 | `display_text()` 是规范文本，`parse_rule_spec` 必须能解析回来：既有变体保持 `tool:`/`command:`/`path:`/`exact:`/`wildcard:`/`argv:`/`approved:` 前缀（`exact:`/`wildcard:`/`argv:` 目前只有输出、没有输入，本工作包补上）；新增 `glob:actions=<a,b>:<pattern>`（actions 固定顺序 read,write,execute,network,mcp,other）与 `domain:<host>`；`PathPrefix` 的 actions 非 None 时写成 `path:actions=<a,b>:<prefix>`。`reason` 不进入文本：带 reason 的规则只保证 settings 写回保留（AC08），文本往返断言以 `reason == None` 的规则为准。`Approved` 的 `approved:` 只输出、解析返回 `None` + `approved-not-creatable` | 面板与 `remove_rule_value_in_place` 都靠文本形态；输出必须可逆，否则「删除后再添加」会得到不同规则 |",
    1,
    "D13",
)

# --- 现状 -------------------------------------------------------------------

rep(
    "- 引擎构造点在 `crates/kiana-session/src/agent_session/core_init.rs:192-202`，`permission_settings` 是 merge 后的 `permissions` 对象（`:192-196`），失败时回退 Workspace 引擎（`:203-209`）。",
    "- 引擎构造点在 `crates/kiana-session/src/agent_session/core_init.rs:199-206`，`permission_settings` 是 merge 后的 `permissions` 对象（`:192-196`），失败时回退 Workspace 引擎（`:208-212`）。",
    1,
    "core_init range",
)

rep(
    "现有近似行为只在 `base_decision`（`policy.rs:1468-1660`）：ReadOnly 模式越界读 Deny（`:1474-1490` 一带）、Workspace 模式越界读/写 Ask（`:1497-1580` 一带）、越界 shell Ask；`add_workspace_root` 在 `:1161`。没有独立开关，也不能阻止会话批准覆盖。",
    "现有近似行为只在 `base_decision`（`policy.rs:1468-1592`）：ReadOnly 模式越界读/写 Deny（`:1474-1496`）、Workspace 模式越界读 Ask（`:1498-1518`）、越界写 Ask（`:1519-1546`）、越界 shell/网络 Ask（`:1547-1577`）；非文件内建工具 Allow、扩展工具 Ask（`:1578-1592`）。安全地板 `request_floor_denial` 在 `crates/kiana-session/src/agent_session/tool_policy.rs:516` 用 `allow_bypass` 调用，bypass 下跳过。`add_workspace_root` 在 `:1161`。没有独立开关，也不能阻止会话批准覆盖。",
    1,
    "base_decision ranges",
)

rep(
    "- 写回与去重：`crates/kiana-config/src/settings/permissions.rs`（`append_rule_to_permissions`、`update_permissions_file`，symlink 拒绝、锁、`kiana-json` pretty 输出）。",
    "- 写回与去重：`crates/kiana-config/src/settings/permissions.rs`（`append_rule_to_permissions`、`update_permissions_file`，symlink 拒绝、锁、`kiana-json` pretty 输出）。\n- 写回是原子的：`write_settings_atomic`（`crates/kiana-config/src/settings/storage.rs:329-356`）用 `NamedTempFile` + `sync_all` + `persist`（rename），进程中断不会留下半截文件；`invalid_json_is_an_error_instead_of_overwriting`（`crates/kiana-config/src/settings/permissions.rs:380`）锁定解析失败不覆盖原文件。",
    1,
    "atomic write evidence",
)

# --- 明确不做: migration statement -----------------------------------------

rep(
    "- 不做旧规则 JSON 的版本迁移：旧格式继续读；新字段写入后，旧版本读未知字段会 fail-closed，这是预期。",
    "- 不做旧规则 JSON 的版本迁移：settings 是用户手写配置、当前没有格式版本字段；新键是追加的可选键，旧文件继续读；旧二进制读新文件会把新键当 `UnknownField` fail-closed，回滚方式是删除新键。这满足「旧数据可读、可回滚」，不引入迁移脚本；若 WP01 后续给 settings 加版本号，本工作包的新键随后续版本迁移处理。",
    1,
    "no-migration statement",
)

# --- 可抄来源 rows ----------------------------------------------------------

rep(
    "| `ClaudeCode/src/utils/permissions/permissionRuleParser.ts:25-178` | 无 | `Tool(content)` 语法：`LEGACY_TOOL_NAME_ALIASES`（`:25-30`）、`normalizeLegacyToolName`（`:31`）、转义/反转义（`:55`、`:74`）、`permissionRuleValueFromString`（`:93-141`：第一个未转义 `(`、最后一个未转义 `)`、右括号必须在末尾、空内容/`*` 视为工具级）、`permissionRuleValueToString`（`:144-178`） | 语法与转义照抄；删掉 KAIROS/Brief 条件别名；别名表换成 Kiana 的 D3 映射；畸形恢复从「整串当工具名」改为 D2 的 fail-closed 降级；字符串化改成 `PermissionRule::display_text()` | `crates/kiana-permissions/src/rule_parse.rs`；`policy.rs` 的 `display_text` |",
    "| `ClaudeCode/src/utils/permissions/permissionRuleParser.ts:21-152` | 无 | `Tool(content)` 语法：`LEGACY_TOOL_NAME_ALIASES`（`:21-29`）、`normalizeLegacyToolName`（`:31-33`）、转义/反转义（`:55-60`、`:74-79`）、`permissionRuleValueFromString`（`:93-133`：第一个未转义 `(`、最后一个未转义 `)`、右括号必须在末尾、空内容/`*` 视为工具级）、`permissionRuleValueToString`（`:144-152`） | 语法与转义照抄；删掉 KAIROS/Brief 条件别名；别名表换成 Kiana 的 D3 映射；畸形恢复从「整串当工具名」改为 D2 的 fail-closed 降级；字符串化改成 `PermissionRule::display_text()`（D13 的规范文本，`exact:`/`wildcard:`/`argv:` 需同时补输入解析） | `crates/kiana-permissions/src/rule_parse.rs`；`policy.rs` 的 `display_text` |",
    1,
    "permissionRuleParser row",
)

rep(
    "| `ClaudeCode/src/utils/permissions/filesystem.ts:746-1023` | 无 | `rootPathForSource`（`:746-759`）、`patternWithRoot`（`:853-935`：`//`、`~/`、`/`、`./`、裸路径）、`matchingRuleForInput`（`:955-1023`：去掉末尾 `/**`、`ignore().add`、`relativePath(root ?? cwd)`、跳过 `..`/空、`ig.test`、回填 `/**`） | 根映射按 D5 固定为「`/`/`./`/裸路径→工作区根」，不抄 `rootPathForSource` 的 settings-source 语义；末尾 `/**` 按 D6 用 `src/` 锚定；`GitignoreBuilder` 的用法照抄，但必须传相对路径并加 `strip_prefix` 守卫；禁止任何 `cwd` 回退 | `crates/kiana-permissions/src/path_glob.rs`；`policy.rs` 的 `normalize_rule_paths` |",
    "| `ClaudeCode/src/utils/permissions/filesystem.ts:746-1023` | 无 | `rootPathForSource`（`:746-759`）、`patternWithRoot`（`:853-935`：`//`、`~/`、`/`、`./`、裸路径）、`matchingRuleForInput`（`:955-1023`：去掉末尾 `/**`、`ignore().add`、`relativePath(root ?? cwd)`、跳过 `..`/空、`ig.test`、回填 `/**`） | 根映射按 D5 固定为「`/`/`./`/裸路径→工作区根」，不抄 `rootPathForSource` 的 settings-source 语义；**不要照抄 `patternWithRoot` 里剥掉 `./` 并返回 `root: null` 的分支**——那是「`./x` 与裸 `x` 同义」的来源，Kiana 按 D6 让显式 `./` 锚定；末尾 `/**` 按 D6 用 `src/` 锚定；`GitignoreBuilder` 的用法照抄，但必须传相对路径并加 `strip_prefix` 守卫；禁止任何 `cwd` 回退 | `crates/kiana-permissions/src/path_glob.rs`；`policy.rs` 的 `normalize_rule_paths` |",
    1,
    "filesystem row",
)

rep(
    "| `ignore-0.4.33/src/gitignore.rs:31,185-260,460-520`（`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ignore-0.4.33/`） | Unlicense OR MIT | `Gitignore`/`GitignoreBuilder`（Clone+Debug）、`matched`（`:185-205`）、`matched_path_or_any_parents`（`:208-260`，文档明确「路径不在 root 下会 panic」，内部 `assert!(!path.has_root())`）、`add_line`（`:460-520`：`!` 白名单、`#` 注释、前导 `/` 锚定、尾 `/` 目录限定、无 `/` 任意深度、末尾 `/**` 改写） | 直接用 crate，不抄源码；在 `PathGlobPattern.matcher` 存 `Option<Arc<Gitignore>>`；`add_line` 前拒绝 `!`/`#`，避免权限规则被反转为放行；匹配只传 `strip_prefix(root)` 后的相对路径；末尾 `/**` 先改写成目录锚定形式 | `path_glob.rs`；`Cargo.toml` 新增 `ignore` 依赖 |",
    "| `ignore-0.4.33/src/gitignore.rs:31,202-256,460-533`（`~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ignore-0.4.33/`） | Unlicense OR MIT | `Gitignore`/`GitignoreBuilder`（Clone+Debug）、`matched`（`:202-212`）、`matched_path_or_any_parents`（`:234-256`：先 `strip` 再 `assert!(!path.has_root())`，路径不在 matcher root 下会 panic）、`add_line`（`:460-533`：`!` 白名单、`#` 注释、前导 `/` 锚定、尾 `/` 目录限定、无 `/` 加 `**/` 前缀、末尾 `/**` 改成 `/**/*` 只匹配目录内部） | 直接用 crate，不抄源码；在 `PathGlobPattern.matcher` 存 `Option<Arc<Gitignore>>`；`add_line` 前拒绝 `!`/`#`，避免权限规则被反转为放行；匹配只传 `strip_prefix(root)` 后的相对路径；末尾 `/**` 先在 Kiana 侧改写成 `src/` 目录锚定（覆盖目录本身，与 crate 的「只匹配内部」不同） | `path_glob.rs`；`Cargo.toml` 新增 `ignore` 依赖 |",
    1,
    "gitignore row",
)

# insert the three codex Rust sources before the gemini safe-regex row
anchor = "| `gemini-cli/packages/core/src/policy/safe-regex.ts:17-40`"
new_rows = (
    "| `codex/codex-rs/protocol/src/permissions.rs:308-441,1118-1240` | Apache-2.0 | `ReadDenyMatcher`/`PreparedReadDenyMatcher`（`:308-321`）、`InvalidDenyReadGlobBehavior::{FailClosed,ReturnError}`（`:436-440`）、`prepare_deny_read_matcher`（`:1118-1173`：一次编译 deny glob，非法模式按策略二选一）、`matches_prepared_read_deny`（`:1175-1207`：`invalid_pattern` 为真时一律命中）、`deny_read_globs`（`:1209`） | 比 TS 更贴近 Kiana 的 Rust 实现：`PathGlobPattern` 在构造时编译一次；运行期非法 glob 按 fail-closed 处理（匹配一切）；启动校验期用 `ReturnError` 让 `RuleDiagnostic` 报错。`invalid_pattern` 的「命中一切」语义直接对应 AC06/AC14 的 deny 降级 | `crates/kiana-permissions/src/path_glob.rs`；`rule_parse.rs` |\n"
    "| `codex/codex-rs/protocol/src/permissions/deny_read_validator.rs:17-102`、`enforcement.rs:36-91`、`windows_glob.rs:10-44` | Apache-2.0 | `DenyReadValidator`（`:17`）用 `ReturnError` 预编译必选 deny 规则并返回 `DenyReadViolation::{MissingRequiredDeny,ReadablePath}`（`:81-102`）；`ResolvedFileSystemPermissions { unreadable_roots, unreadable_globs, glob_scan_max_depth }`（`enforcement.rs:36-45`）；Windows deny glob 的字面前缀/最大深度计算（`windows_glob.rs:10-44`） | 借「校验期严格、运行期 fail-closed」两套入口和 `unreadable_roots/globs` 的结果结构，用于 `rule_diagnostics()` 与边界键的 Deny 展示；Windows 前缀深度用于 `//C:/` 规则的段数上限（D5 的 64 段）；不抄 sandbox profile | `path_glob.rs`；`policy.rs` 诊断 |\n"
    "| `codex/codex-rs/config/src/permissions_toml.rs:113-260` | Apache-2.0 | `PermissionProfileToml { description, extends, workspace_roots, filesystem, network, credentials }`（`:113-119`）及类型化合并/继承错误 | 只借「workspace_roots / filesystem / network.domains 的类型化 shape」作为 `permission_rule_schema` 的对照；不引入 TOML、profile、extends（Kiana 用 JSON settings + 分层 merge，WP01 已定） | `crates/kiana-config/src/settings/strict.rs` |\n"
)
rep(anchor, new_rows + anchor, 1, "insert codex Rust rows")

# --- 验收条件: 通用约定 -----------------------------------------------------

rep(
    "- 负例与兼容例同样计入；只写正例不算通过。",
    "- 负例与兼容例同样计入；只写正例不算通过。\n- 负例覆盖声明：非法输入见 AC06/AC14/AC15/AC16/AC24；权限拒绝见 AC15/AC21/AC23；崩溃/杀进程见 AC08 的原子写与 `invalid_json_is_an_error_instead_of_overwriting`；headless 无 UI 见 AC17 的 `--print` 进程测试；旧数据迁移/回滚见 AC25（本工作包不改格式版本，故无迁移脚本，回滚=删除新键）。`evaluate` 是同步纯计算、无 I/O，不存在超时路径，故不设超时 AC（外部工具超时属 WP05/WP16）。",
    1,
    "negative-case note",
)

# --- AC04 / AC05 ------------------------------------------------------------

rep(
    "而 `Edit(./package.json)` 只匹配根下 `package.json`（显式 `./` 锚定）；无 panic。",
    "而 `Edit(./package.json)` 只匹配根下 `package.json`（显式 `./` 锚定）；无 panic。该显式锚定是 Kiana 对 Claude 的有意偏差（Claude 把 `./` 归一为 root-null 的裸模式），`glob_matching_semantics` 同时锁定偏差。",
    1,
    "AC04 deviation",
)

rep(
    "- 通过：`//` 保持主机绝对（Windows 驱动器转换正确）；`~/` 展开为 home；`/`、`./`、裸路径都等于工作区根；home 不可得产生 `home-unavailable` Error 且该规则不 Allow；工作区根为空产生 `workspace-root-unavailable` Error 且该规则不 Allow；`rg current_dir` 无命中。",
    "- 通过：`//` 保持主机绝对（Windows `//C:/Windows/System32` 转 `C:/Windows/System32`）；`~/` 展开为 home；`/`、`./`、裸路径的根都等于工作区根（锚定语义不同，见 AC04）；home 不可得产生 `home-unavailable` Error 且该规则不 Allow；工作区根为空产生 `workspace-root-unavailable` Error 且该规则不 Allow；`rg -n \"current_dir\" crates/kiana-permissions/src` 只允许零命中（改动前唯一命中是 `policy.rs:790` 的 cwd 回退，S2 删除后归零）。",
    1,
    "AC05",
)

# --- AC07 -------------------------------------------------------------------

rep(
    "- 场景：`WebFetch(domain:Example.COM:443)`、`WebFetch(domain:example.com)`、`WebFetch(domain:*.example.com)`、`WebFetch(domain:https://example.com/x)`；请求 host 为 `example.com`、`EXAMPLE.com`、`sub.example.com`、`[::1]`；`web_fetch` 带 `url` / `urls` 参数；shell 里 `curl https://example.com`。",
    "- 场景：`WebFetch(domain:Example.COM:443)`、`WebFetch(domain:example.com)`、`WebFetch(domain:*.example.com)`、`WebFetch(domain:https://example.com/x)`、`WebFetch(domain:例え.jp)`；请求 host 为 `example.com`、`EXAMPLE.com`、`sub.example.com`、`[::1]`、`xn--r8jz45g.jp`；`web_fetch` 带 `url` / `urls` 参数；shell 里 `curl https://example.com`。",
    1,
    "AC07 scenario",
)

rep(
    "`example.com` 规则匹配大小写不同的同域，不匹配 `sub.example.com`；Network 请求的 Allow 生效；Deny Domain 同时拦住 `curl` 且来自 Execute 的 host；Domain Allow **不**放行 `curl`；IPv6 两侧用同一 canonical 形式比较。",
    "`example.com` 规则匹配大小写不同的同域，不匹配 `sub.example.com`；`例え.jp` 与 `xn--r8jz45g.jp` 两侧 punycode 相等而匹配；Network 请求的 Allow 生效；Deny Domain 同时拦住 `curl` 且来自 Execute 的 host；Domain Allow **不**放行 `curl`；IPv6 两侧用同一 canonical 形式比较。",
    1,
    "AC07 through",
)

# --- AC08 -------------------------------------------------------------------

rep(
    "- 通过：写出的对象只含 `glob`/`actions`/`decision`/`reason` 或 `domain`/`decision`/`reason`；`display_text` 与重新解析的规则 `PartialEq`；文件字节由 `kiana-json` 生成且键序稳定；同一规则追加两次只保留一份；旧规则（tool/command/path/argv）写回格式不变。",
    "- 通过：写出的对象只含 `glob`/`actions`/`decision`/`reason` 或 `domain`/`decision`/`reason`；`display_text` 与重新解析的规则 `PartialEq`（reason 为 None 的样本，D13）；文件字节由 `kiana-json` 生成且键序稳定；同一规则追加两次只保留一份；旧规则（tool/command/path/argv）写回格式不变；目标是只读文件时 `append_rule_to_permissions` 报错且原文件字节不变（`failed_write_leaves_original_intact`），`invalid_json_is_an_error_instead_of_overwriting` 继续通过；写回走 `NamedTempFile` + `persist`，进程在写回中被 kill 不会留下半截 settings。",
    1,
    "AC08 through",
)

# --- AC10 -------------------------------------------------------------------

ac10_old = """**WP04-AC10 display_text 与解析往返**

- 场景：对全部用户可创建变体（Tool、CommandPrefix、PathPrefix、ExactCommand、CommandWildcard、ExactArgv、PathGlob、Domain）执行 `display_text()` → `parse_rule_spec()`；对 `Approved` 执行 `display_text()` → 解析。
- 验证：`crates/kiana-permissions/tests/rule_parse.rs`，测试 `display_text_roundtrip`。
- 通过：前八种往返后与原规则 `PartialEq` 相等；`Approved` 的 `display_text()` 仍以 `approved:` 开头，但解析返回 `None` 并产生 `approved-not-creatable`（会话内部规则不可由用户文本重建）；`panel_commands.rs` 与 `permissions_dialog.rs` 的 `display_rule_text` 都委托 `PermissionRule::display_text()`（源码中不再有第二份前缀匹配）。"""

ac10_new = """**WP04-AC10 display_text 与解析往返**

- 场景：对 `reason == None` 的 Tool、CommandPrefix、PathPrefix（actions=None）、ExactCommand、CommandWildcard、ExactArgv（每个 token 不含空白）、PathGlob（read 与 write 两组 actions）、Domain 执行 `display_text()` → `parse_rule_spec()`；对 `Approved` 执行 `display_text()` → 解析；对带 reason 的规则与 actions 非 None 的 `PathPrefix` 另测「settings 写回保留、display_text 不丢关键字段」。
- 验证：`crates/kiana-permissions/tests/rule_parse.rs`，测试 `display_text_roundtrip` 与 `display_text_with_reason_and_actions`。
- 通过：前九种往返后与原规则 `PartialEq` 相等（PathGlob 文本形如 `glob:actions=read,write:src/**`，Domain 为 `domain:example.com`）；`Approved` 的 `display_text()` 仍以 `approved:` 开头，但解析返回 `None` 并产生 `approved-not-creatable`（会话内部规则不可由用户文本重建）；带 reason 的规则经 `to_settings_value()` / `rule_from_settings_value` 往返保留 reason（AC08），`display_text()` 不承诺携带 reason；`panel_commands.rs:761` 与 `permissions_dialog.rs:551` 的 `display_rule_text` 都委托 `PermissionRule::display_text()`（源码中不再有第二份前缀匹配）。"""

rep(ac10_old, ac10_new, 1, "AC10")

# --- AC14 wording -----------------------------------------------------------

rep(
    "通过：读类三条规则降级后 read/ls/grep/find 在越界/危险场景全部 Deny（不再是 Ask）；",
    "通过：读类规则降级后对 read/ls/grep/find 的越界读全部 Deny（不再是 Ask）；",
    1,
    "AC14 wording",
)

# --- AC17 -------------------------------------------------------------------

ac17_old = """- 验证：`crates/kiana-session/tests/config_layers.rs` 新增测试 `malformed_permission_rule_is_reported`；`crates/kiana-coding-agent/tests/args.rs` 扩展 `invalid_permission_rule_is_an_error`；`crates/kiana-coding-agent/tests/permission_cli.rs` 新增 CLI 退出码测试。
- 通过：`session.settings_config_diagnostics()` 含 `permissions.deny.0` 与 `unbalanced-bracket`；CLI 非法 `--deny` 在解析阶段记 Error、进程退出码 1 且 stderr 含原规则；`--ask` 被解析进 `permission_ask` 并进入引擎 flags；合法 `--ask "Read(./src/**)"` 不报错；`--allow`/`--deny` 旧测试全部通过。"""

ac17_new = """- 场景补充：headless 无 UI（`--print` / `-p`，非 TTY）下同一非法规则。
- 验证：`crates/kiana-session/tests/permissions_integration.rs` 新增测试 `malformed_permission_rule_is_reported`；`crates/kiana-coding-agent/tests/args.rs` 扩展 `invalid_permission_rule_is_an_error`；`crates/kiana-coding-agent/tests/permission_cli.rs` 新增进程级测试 `invalid_permission_rule_exits_1_in_print_mode`（用 `env!("CARGO_BIN_EXE_kiana")`，参照 `tests/cli_smoke.rs:92` 的启动方式，传 `--print` 与非法 `--deny`）。
- 通过：`session.settings_config_diagnostics()` 含 `permissions.deny.0` 与 `unbalanced-bracket`；CLI 非法 `--deny` 在解析阶段记 Error、进程退出码 1 且 stderr 含原规则；`--print` 下同样退出 1 且不进入审批等待（无 UI 不阻塞）；`--ask` 被解析进 `permission_ask` 并进入引擎 flags；合法 `--ask "Read(./src/**)"` 不报错；`--allow`/`--deny` 旧测试全部通过。"""

rep(ac17_old, ac17_new, 1, "AC17")

# --- AC19 (raw strings because of regex backslashes) ------------------------

ac19_old = r"""- 验证：`crates/kiana-permissions/tests/rule_diagnostics.rs`，测试 `every_invalid_rule_produces_a_diagnostic`；另跑 `rg -n "Ignored malformed" crates` 与 `rg -n "filter_map\\(\\|.*parse_cli_rule" crates`。"""

ac19_new = r"""- 验证：`crates/kiana-permissions/tests/rule_diagnostics.rs`，测试 `every_invalid_rule_produces_a_diagnostic`；另跑 `rg -n "Ignored malformed" crates`（期望零命中）与 `rg -n "parse_cli_rule\(" crates --glob '*.rs'`（期望只剩 `rule_parse.rs` 薄封装、`policy.rs` 的 `apply_flags`/`settings_engine` 调用点与测试；`apply_flags`/`settings_engine` 不得再把解析结果喂给 `filter_map` 丢弃）。"""

rep(ac19_old, ac19_new, 1, "AC19 verification")

rep(
    "- 通过：每个非法输入都得到至少 1 条诊断，且规则计数满足「Applied + Downgraded + Dropped + Global」守恒；`rg \"Ignored malformed\"` 无命中；CLI 覆盖路径不再用 `filter_map` 丢弃解析失败（改为先收集诊断再决定退出）；严重度只有 Error/Warning 两档并符合 D9。",
    "- 通过：每个非法输入都得到至少 1 条诊断，且规则计数满足「Applied + Downgraded + Dropped + Global」守恒；`rg \"Ignored malformed\"` 零命中；CLI 覆盖路径不再用 `filter_map` 丢弃解析失败（改为先收集诊断再决定退出，`app.rs:2421-2428` 的 `apply_cli_permission_overrides` 同步改造）；严重度只有 Error/Warning 两档并符合 D9。",
    1,
    "AC19 through",
)

# --- AC20 / AC21 ------------------------------------------------------------

ac20_old = """**WP04-AC20 blockReadsOutsideWorkingDirectories**

- 场景：Default 与 Workspace 模式下读工作区外 `../secret/a`、工作区内 `./src/a`；先前 session 批准覆盖越界读；`/dev/null` 等 neutral 路径；BypassPermissions 模式下的越界读。
- 验证：`crates/kiana-permissions/tests/boundaries.rs`，测试 `block_reads_outside_workspace_is_deny`。
- 通过：开启后越界读一律 Deny（不是 Ask），工作区内读保持原判定；session allow 不能把边界 Deny 改回 Allow；neutral 路径仍豁免；BypassPermissions 下边界 Deny 仍生效（与 Deny 规则同级）；关闭时行为与改动前完全一致（`read_boundary` 测试通过）。"""

ac20_new = """**WP04-AC20 blockReadsOutsideWorkingDirectories**

- 场景：Default 与 Workspace 模式下 Read 动作读工作区外 `../secret/a`、工作区内 `./src/a`；Execute 动作读工作区外（`cat ../secret/a`）与 `cat /dev/null`；先前 session 批准覆盖越界读；BypassPermissions 模式下的越界读。
- 验证：`crates/kiana-permissions/tests/boundaries.rs`，测试 `block_reads_outside_workspace_is_deny`。
- 通过：开启后 Read 越界一律 Deny（不是 Ask，谓词 `paths_strictly_within_workspace`，`/dev/null` 的 Read 不算区内）；Execute 的读路径用 `paths_within_workspace`，`/dev/null` 仍豁免；工作区内读保持原判定；session allow 不能把边界 Deny 改回 Allow；BypassPermissions 下边界 Deny 仍生效（与 Deny 规则同级，先例 `tests/permission_cli.rs::runtime_rule_decisions_still_respect_deny`）；关闭时 `security_baseline::{reads_and_writes_outside_the_workspace_are_asked, read_only_mode_denies_reads_outside_the_workspace}` 与 `read_boundary` 全部通过。"""

rep(ac20_old, ac20_new, 1, "AC20")

ac21_old = """- 通过：开启后写越界（含 Execute 的写路径）Deny；读越界不因该键变 Deny（由 blockReads 管）；`/dev/null` 仍豁免；`.git` 路径仍走既有 Ask（若在区内）；BypassPermissions 下边界 Deny 仍生效；关闭时回到原判定。"""

ac21_new = """- 通过：开启后写越界 Deny——Write 动作用 `paths_inside`（`/dev/null` 不豁免），Execute 的写路径用 `paths_within_workspace`（`> /dev/null` 豁免）；读越界不因该键变 Deny（由 blockReads 管）；`.git` 路径仍走既有 Ask（若在区内）；BypassPermissions 下边界 Deny 仍生效；关闭时 `security_baseline::reads_and_writes_outside_the_workspace_are_asked` 等原测试通过。"""

rep(ac21_old, ac21_new, 1, "AC21 through")

# --- AC22 wording -----------------------------------------------------------

rep(
    "- 通过：任一开关开启时 Deny（fail-closed）；两者关闭时保持既有 Ask；诊断/原因里说明「分析不完整，无法证明在工作区内」；不会因空 paths 而误放行。",
    "- 通过：任一开关开启时 Deny（fail-closed）；两者关闭时保持既有 Ask；`reason` 含触发键名（`blockReadsOutsideWorkingDirectories` 或 `blockWritesOutsideWorkingDirectories`）与「分析不完整」语义；不会因空 paths 而误放行。",
    1,
    "AC22 wording",
)

# --- AC25 / AC26 ------------------------------------------------------------

rep(
    "`rules` 非对象由 strict 报 InvalidType，session 按 key_path 只保留一条诊断；`cargo nextest run -p kiana-config` 0 failed。",
    "`rules` 非对象由 strict 报 InvalidType，session 按 key_path 只保留一条诊断；旧数据不需要迁移：格式版本不变，旧规则继续读；新键对旧版本是 `UnknownField`（strict fail-closed），回滚时删除新键即可；`cargo nextest run -p kiana-config` 0 failed。",
    1,
    "AC25 migration",
)

rep(
    "- 通过：只有 workspace 内的路径匹配；仓库根下的同名路径不匹配；`rg current_dir` 无命中；engine 构造不读取环境变量或 cwd。",
    "- 通过：只有 workspace 内的路径匹配；仓库根下的同名路径不匹配；`rg -n \"current_dir\" crates/kiana-permissions/src` 零命中（改动前唯一命中 `policy.rs:790`）；engine 构造不读取环境变量或 cwd。",
    1,
    "AC26",
)

# --- AC28 -------------------------------------------------------------------

ac28_old = r"""  - `cargo fmt --check -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent`
  - `rg -n "kiana-permissions ->" ARCHITECTURE.md`
- 通过：测试 0 failed（已知时序 flake 按仓库惯例重试并确认非本工作包引入）；clippy 无新增 warning；fmt check 通过且未修改文件；`docs/guide/permissions.md` 含括号语法、glob、domain、诊断、三个边界键五节；`docs/guide/settings.md` 含新键与示例；`ARCHITECTURE.md:115` 的 `kiana-permissions -> ...` 含 `ignore`、`url`，附录 A（依赖清单）记录两者；工作区 `Cargo.toml` 版本未改动。"""

ac28_new = r"""  - `cargo fmt --check -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent`
  - `rg -n "^kiana-permissions\s+->" ARCHITECTURE.md`（期望命中 `:115`，内容仍是 `kiana-core, kiana-sandbox`）
  - `rg -n "^\| (ignore|url) \|" ARCHITECTURE.md`（附录 A pin 表，期望分别命中 `ignore 0.4.33` 与 `url 2.5.8`）
- 通过：测试 0 failed（已知时序 flake 按仓库惯例重试并确认非本工作包引入）；clippy 无新增 warning；fmt check 通过且未修改文件；`docs/guide/permissions.md` 含括号语法、glob、domain、诊断、三个边界键五节；`docs/guide/settings.md` 含新键与示例；`ARCHITECTURE.md` 的内部依赖图只列内部 crate，**不因新增外部依赖改变**（`:115` 保持 `kiana-core, kiana-sandbox`）；附录 A pin 表已含 `ignore 0.4.33`、`url 2.5.8`，本工作包只核对、不改表；工作区 `Cargo.toml` 版本未改动。"""

rep(ac28_old, ac28_new, 1, "AC28")

# --- DoD 5 ------------------------------------------------------------------

rep(
    "5. `docs/guide/permissions.md`、`docs/guide/settings.md`、`ARCHITECTURE.md` 的依赖图/附录 A 已更新；文档明确 `/` 根与 Claude 的差异、Domain 不支持通配符、边界键在 bypass 下的待定行为。",
    "5. `docs/guide/permissions.md`、`docs/guide/settings.md` 已更新；`ARCHITECTURE.md` 已核对（内部依赖图不变，附录 A 已 pin `ignore`/`url`）；文档明确 `/` 与 `./` 根和 Claude 的差异、Domain 不支持通配符、边界键在 bypass 下的待定行为。",
    1,
    "DoD 5",
)

rep(
    "7. **文档**：更新 `docs/guide/permissions.md`、`docs/guide/settings.md`、`ARCHITECTURE.md` 的依赖图与依赖清单。",
    "7. **文档**：更新 `docs/guide/permissions.md`、`docs/guide/settings.md`；核对 `ARCHITECTURE.md`（内部依赖图不变，附录 A pin 表已有 `ignore`/`url`）。",
    1,
    "goal 7",
)

# --- slices -----------------------------------------------------------------

rep(
    "- **抄**：`reference_project/ClaudeCode/src/utils/permissions/permissionRuleParser.ts:25-178`；`reference_project/ClaudeCode/src/utils/permissions/shellRuleMatching.ts:43-190`。",
    "- **抄**：`reference_project/ClaudeCode/src/utils/permissions/permissionRuleParser.ts:21-152`；`reference_project/ClaudeCode/src/utils/permissions/shellRuleMatching.ts:43-190`。\n- **自写**：`exact:` / `wildcard:` / `argv:` 的输入解析（当前只有输出、没有输入）与 `glob:actions=<a,b>:<pattern>` / `domain:<host>` 文本形态（D13）；CLI 旧前缀继续走 `parse_cli_rule` 薄封装。",
    1,
    "S1 copy/self",
)

rep(
    "- **抄**：`reference_project/ClaudeCode/src/utils/permissions/filesystem.ts:746-1023`；`ignore-0.4.33/src/gitignore.rs:31,185-260,460-520`。",
    "- **抄**：`reference_project/ClaudeCode/src/utils/permissions/filesystem.ts:746-1023`（不抄 `./` 归一）；`ignore-0.4.33/src/gitignore.rs:31,202-256,460-533`；`reference_project/codex/codex-rs/protocol/src/permissions.rs:1118-1207`（编译一次 + `invalid_pattern` 命中一切）。",
    1,
    "S2 copy",
)

rep(
    "- **抄**：`reference_project/ClaudeCode/src/tools/WebFetchTool/WebFetchTool.ts:50-180`；`reference_project/codex/codex-rs/execpolicy-rules/src/rule.rs:170-225`。",
    "- **抄**：`reference_project/ClaudeCode/src/tools/WebFetchTool/WebFetchTool.ts:50-180`；`reference_project/codex/codex-rs/execpolicy-rules/src/rule.rs:170-222`。",
    1,
    "S3 copy",
)

rep(
    "- **改**：`crates/kiana-permissions/src/rule_parse.rs`（domain 解析）；`crates/kiana-permissions/src/request.rs:44-90`（hosts 字段）与 `:101-230`（填充）；`crates/kiana-permissions/src/policy.rs`（Domain 分支）；`crates/kiana-permissions/src/shell.rs`（host 导出）；`crates/kiana-permissions/Cargo.toml`（`url`）。",
    "- **改**：`crates/kiana-permissions/src/rule_parse.rs`（domain 解析）；`crates/kiana-permissions/src/request.rs:44-90`（hosts 字段）与 `:101-200`（填充）；`crates/kiana-permissions/src/policy.rs`（Domain 分支）；`crates/kiana-permissions/src/shell.rs`（host 导出）；`crates/kiana-session/src/memory_wiring.rs:1250`（唯一的 `PermissionRequest` 字面量补 `hosts`）；`crates/kiana-permissions/Cargo.toml`（`url`）。",
    1,
    "S3 modify",
)

rep(
    "- **改**：`crates/kiana-permissions/src/rule_parse.rs`（Diagnostic/Disposition）；`crates/kiana-permissions/src/policy.rs:752-763`（`PermissionFlags.ask`，全仓 12 处字面量机械更新）、`:912-1050`、`:1811-1935`；`crates/kiana-session/src/agent_session/setup.rs:128-136`、`core_init.rs:192-209`、`permissions_api.rs:305`；`crates/kiana-coding-agent/src/cli/args.rs:192-194,501-531`、`app.rs:2421-2428`；`crates/kiana-coding-agent/tests/{args,permission_cli}.rs`。",
    "- **改**：`crates/kiana-permissions/src/rule_parse.rs`（Diagnostic/Disposition）；`crates/kiana-permissions/src/policy.rs:752-761`（`PermissionFlags.ask`；全仓 9 处字面量，只有 `app.rs:2490` 与 `tests/permission_cli.rs:26` 是全字段字面量需要补 `ask`，其余 7 处用 `..Default::default()`）、`:912-1042`、`:1811-1931`；`crates/kiana-session/src/agent_session/setup.rs:128-136`、`core_init.rs:199-212`、`permissions_api.rs:305`；`crates/kiana-coding-agent/src/cli/args.rs:192-194,501-531`、`app.rs:2421-2428`；`crates/kiana-coding-agent/tests/{args,permission_cli}.rs`。",
    1,
    "S4 modify",
)

rep(
    "- **抄**：无可抄源，自写；行为只按 `22-addendum.md:61` 的描述与 `policy.rs:1468-1660` 的现状。",
    "- **抄**：无可抄源，自写；行为只按 `/tmp/kplan/feature-gap/22-addendum.md:61`（「权限边界细粒度设置」行）的描述与 `policy.rs:1468-1592` 的现状（ReadOnly/Workspace 的读/写/execute 分支）。",
    1,
    "S5 copy",
)

rep(
    "- **改**：`crates/kiana-permissions/src/policy.rs:765-783`（私有字段）、`:1186-1355`（evaluate）、`:1468-1660`（base_decision 调用点/插入点）、`:912-1011`（settings 解析）；`crates/kiana-permissions/src/request.rs` 不新增公开字段。",
    "- **改**：`crates/kiana-permissions/src/policy.rs:765-773`（私有字段）、`:1186-1355`（evaluate）、`:1468-1592`（base_decision 复用谓词/插入点）、`:912-1005`（settings 解析）；`crates/kiana-permissions/src/request.rs` 不新增公开字段。",
    1,
    "S5 modify",
)

rep(
    "- **抄**：`reference_project/ClaudeCode/src/utils/permissions/permissionsLoader.ts:91-290`；`reference_project/codex/codex-rs/execpolicy/src/amend.rs:65-115`；本仓库 `crates/kiana-resources/src/skills/activation.rs:31-128`。",
    "- **抄**：`reference_project/ClaudeCode/src/utils/permissions/permissionsLoader.ts:91-296`；`reference_project/codex/codex-rs/execpolicy/src/amend.rs:66-115`；`reference_project/codex/codex-rs/config/src/permissions_toml.rs:113-260`（类型化 shape 对照）；本仓库 `crates/kiana-resources/src/skills/activation.rs:31-133`。",
    1,
    "S6 copy",
)

rep(
    "- **改**：`crates/kiana-config/src/settings/strict.rs:240-343`；",
    "- **改**：`crates/kiana-config/src/settings/strict.rs:239-343`；",
    1,
    "S6 strict",
)

rep(
    "- **改**：`docs/guide/permissions.md`（新增括号/glob/domain/诊断/边界五节）；`docs/guide/settings.md`（新键示例）；`ARCHITECTURE.md:115` 与附录 A；必要时 `docs/COMMON_MISTAKES.md` 补「`/` 根与 cwd」误解。",
    "- **改**：`docs/guide/permissions.md`（新增括号/glob/domain/诊断/边界五节）；`docs/guide/settings.md`（新键示例）；核对 `ARCHITECTURE.md`（`:115` 内部依赖图不变、附录 A 已 pin `ignore`/`url`）；必要时 `docs/COMMON_MISTAKES.md` 补「`/` 与 `./` 根、cwd」误解。",
    1,
    "S7 docs",
)

# --- AC03 scenario add Task(**) --------------------------------------------

rep(
    "`Task(*)` 解析为 `Tool { pattern: \"task\" }` 且不产生 Error。",
    "`Task(*)`、`Task(**)` 解析为 `Tool { pattern: \"task\" }` 且不产生 Error（纯 Tool 名）。",
    1,
    "AC03 scenario",
)

# --- plain range corrections (after structural edits) ----------------------

rep("activation.rs:31-128", "activation.rs:31-133", 2, "activation range")
rep("1811-1935", "1811-1931", 2, "rule_from_settings range")
rep(":101-230", ":101-200", 1, "from_tool_call_with range")
rep("785-810", "785-796", 3, "normalize_rule_paths range")
rep("912-1011", "912-1005", 1, "settings_engine range")
rep("1013-1050", "1013-1042", 1, "apply_flags range")
rep("strict.rs:240-315", "strict.rs:239-287", 1, "strict permissions range")
rep("layers.rs:212-238", "layers.rs:212-241", 1, "array_merge_mode range")
rep("`:708-726`", "`:708-735`", 1, "record_tree_origins range")
rep("key_path.rs:30-34", "key_path.rs:30-36", 1, "index_key_path range")
rep("permissionsLoader.ts:91-290", "permissionsLoader.ts:91-296", 1, "loader header range")
rep("`:229-290`", "`:229-296`", 1, "loader append range")
rep("src/rule.rs:17-225", "src/rule.rs:17-222", 1, "codex rule header range")
rep("`:170-225`", "`:170-222`", 1, "normalize_network_rule_host range")
rep("decision.rs:9-26", "decision.rs:9-29", 2, "decision.rs range")
rep("amend.rs:65-115", "amend.rs:66-115", 2, "amend.rs range")
rep("safe-regex.ts:17-40", "safe-regex.ts:18-64", 2, "safe-regex range")
rep("config.ts:60-80", "config.ts:65-82", 2, "gemini config range")

# ---------------------------------------------------------------------------

if failures:
    print("FAILED EDITS:")
    for f in failures:
        print("  -", f)
    sys.exit(1)

with io.open(PATH, "w", encoding="utf-8") as f:
    f.write(text)

print(f"applied {len(applied)} edits")
for a in applied:
    print("  ok:", a)
