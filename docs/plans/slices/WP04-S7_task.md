# WP04-S7：权限文档补全与六 crate 回归

【上一切片已提交（全 hash）：ce513e03dd6885f955eb3dde5048d6790ae52659 feat(permissions): accept glob, domain and boundary keys end to end (WP04-S6)】

## 目标

实现 `docs/plans/plan/WP04-permission-rules.md` 的 WP04-AC28 与 DoD 4/5：

1. `docs/guide/permissions.md` 新增五节：**括号语法**、**路径 glob**、**域名规则**、
   **工作区边界键**、**规则诊断**；同步更新命令行规则语法表、settings 规则对象表、
   匹配顺序表、常见示例与限制排查。
2. `docs/guide/settings.md` 的 `permissions` 对象表补 `glob`/`domain` 规则对象与三个边界键，
   给一段可用的 JSON 示例。
3. `docs/guide/cli.md` 的权限 flag 表补 `--ask`，规则语法表与示例补 `glob:`/`domain:`/
   括号语法，说明非法规则的报错与退出码。
4. `docs/guide/skills-and-extensions.md` 修正 `allowed-tools` 写法表：`Bash(git status)` 已是
   **精确命令**（不再是前缀），`Read(src/**)` 已是 **glob**（不再是路径前缀）。
5. `docs/COMMON_MISTAKES.md` 新增第 17 条：`/` 与 `./` 根、以及「规则路径是否跟随进程 cwd」
   的误解。
6. 跑六 crate 的 nextest / clippy / fmt，核对 `ARCHITECTURE.md` 两处（只核对、不改）。

本切片**原则上零代码改动**。唯一允许的代码改动是：与当前行为直接矛盾的过时注释，
且必须是纯注释 diff，并在报告第 2 节逐条列出。不得重构、不得删除“重复实现”。

## 现状事实（工作区 = HEAD `ce513e03dd6885f955eb3dde5048d6790ae52659`，已逐条核实）

HEAD 为 `feat(permissions): accept glob, domain and boundary keys end to end (WP04-S6)`。
WP04-S1..S6 已全部提交；S6 之后没有待提交的代码改动。

### 文档现状（行号为改动前）

- `docs/guide/permissions.md`（417 行）结构：
  `## 快速开始` :7、`## 权限层什么时候启用` :48、`## 权限模式` :65、`## 工具如何分类` :95、
  `## 审批交互` :112、`## 规则参考` :162、`### 命令行规则语法` :164、
  `### settings 规则对象` :185、`### 精确 argv 规则` :234、`### 匹配顺序` :268、
  `## 配置与持久化` :295、`## 项目信任` :348、`## 常见规则示例` :368、`## 限制与排查` :381、
  `## 相关页面` :409。
  - `### 命令行规则语法` 首句只写 `--allow` 与 `--deny`；表里有裸工具名、`tool:`、`command:`、
    `path:`、含空白裸文本、像路径的裸文本六行，**没有括号语法、`glob:`、`domain:`、`--ask`**。
  - `### settings 规则对象` 字段表有 `tool`/`pattern`/`command`/`exact`/`wildcard`/`argv`/`path`/
    `actions`/`decision`/`reason`，**没有 `glob`/`domain`**；示例数组里没有这两种对象。
  - `### 匹配顺序` 是 11 行表，**没有边界键行**；表后 6 条安全边界 bullet 保留。
  - `## 限制与排查` 有 17 条 bullet 与 5 条排查建议；第 1 条 flag 列表是
    `--permission-mode`、`--allow`、`--deny`、`--add-dir`、`--approve`、`--no-approve`，
    **缺 `--ask`**。
- `docs/guide/settings.md`（600 行）：`### permissions 对象` 表在 :532；`rules` 行 :537 只写
  `{tool}`/`{command}`/`{path}` 与 allow/deny/ask 简写；没有 glob/domain/边界键。
- `docs/guide/cli.md`：`## 权限` :197，flag 表 :201-205（`--permission-mode`、`--allow`、
  `--deny`、`--yes`、`--add-dir`、`--approve`、`--no-approve`，**没有 `--ask`**）；
  规则语法表 :219 起只有 tool/command/path；示例 :231 起；「其他行为」:251 起第 1 条只写
  「只给 `--allow` / `--deny` 而未给 `--permission-mode`」。
- `docs/guide/skills-and-extensions.md`：`allowed-tools` 写法表 :83-89 把
  `Bash(git status)` 写成「命令前缀 Allow」、`Read(src/**)` 写成「路径前缀 Allow」。
  :72 的「无法解析的条目被忽略」与 :91「无法识别的括号语法会进入 `invalid` 列表，
  不会退化成宽泛的工具名规则」**仍然正确**（skills 只生成 Allow 规则；Allow 解析失败 →
  Dropped → `invalid` 列表；不会 tool-wide 降级），不要改成降级说法。
- `docs/COMMON_MISTAKES.md`（169 行）：16 条编号条目，格式为
  `## N. “问题？”` + 正确理解 + `证据：...`，条目间用 `---` 分隔。第 16 条在 :165。

### 行为事实（文档只能写这些，不得发明）

#### 括号语法（`rule_parse.rs`）

- 形式 `Tool(content)`。工具名字符集 `[A-Za-z0-9_.*-]`；名称位置含空白则整串退回旧命令解析。
- 内容为空或 `*` → 该工具的 **tool-wide** 规则（`Bash(*)` 等价 `bash` 工具放行）。
- 括号嵌套按计数配对；外层 `)` 必须是最后一个字符，否则诊断 `unbalanced-bracket`。
- 内容是转义 `\(`、`\)`、`\\` 后解析；其它未转义 `*` 视作通配。
- **Bash 三形态**：
  - `Bash(cmd)` → **精确命令**（`trim` 后整串逐字相等，只对简单命令生效；复合命令仍需审批）。
  - `Bash(cmd:*)` → **命令前缀**（按空白切 token；含换行拒绝）。
  - `Bash(cmd*)`（其它未转义 `*`）→ 命令通配。
  - 兼容性说明（必须写清）：S6 统一解析后 `Bash(git status)` 是精确命令；要前缀必须写
    `Bash(git status:*)`。旧 skills 解析曾把它当前缀。
- 路径类工具：`Read` / `Grep` / `Find` / `Ls` → 路径 glob，动作固定 `read`；
  `Edit` / `Write` / `ApplyPatch` → 路径 glob，动作固定 `write`。
- `WebFetch(domain:host)` → 域名规则。其它工具带内容 → 诊断 `unknown-tool-content`
  （Allow 丢弃；Ask/Deny 降级为 tool-wide）。
- 裸文本规则：以 `/`、`~`、`$`、`.`、`\` 或盘符开头 → 路径前缀；含空白 → 旧式命令前缀
  （尾 `*` → 通配）；否则工具名。工具名归一：小写；`glob`→`find`、`webfetch`→`web_fetch`、
  `websearch`→`web_search`；`mcp__` 前缀保留原大小写。
- 前缀形式（首 `:`/`=` 前，大小写不敏感）全部保留：`tool:`、`command:`、`path:`、
  `glob:actions=read,write:<pattern>`（actions 必填且非空）、`domain:<host>`、
  `exact:`（→精确命令）、`wildcard:`（→命令通配）、`argv:`（按空白切 argv）、
  `approved:`（文本不可创建，诊断 `approved-not-creatable`）。未知前缀按无前缀整串解析。
- 恢复策略（三处文档都要口径一致）：Allow 解析失败 → **Dropped**（Warning 诊断）；
  Ask/Deny 有工具名 → 同决策 **tool-wide**（`downgraded-to-tool-wide`，Error）；
  连工具名都没有 → `tool("*")`（`downgraded-to-global`）。目的是 fail-closed：合法的
  deny/ask 配置比拒绝启动更安全。

#### 路径 glob（`path_glob.rs`）

- 两种写法：`glob:actions=read,write:<pattern>` 与括号形式（动作由工具固定）。
- 根分类（这是与 Claude Code 的关键差异，DoD 5 要求写明）：
  - `//` → 主机绝对路径（Windows 写成 `//C:/...`；UNC `//server/share` 当前不支持）。
  - `~/` → home。
  - `/` → **工作区根**（不是文件系统根；Claude Code 的 `/` 按 settings 来源根，Kiana 固定
    为工作区根）。
  - `./` → 工作区根，且带锚定语义（模式含 `/` 时编译为前导 `/` 锚定到根）。
  - 裸模式（无根标记）→ 工作区根；不含 `/` 的裸模式按 gitignore 语义匹配任意深度。
- 语法限制：≤1024 字节、≤64 段、非空、不以 `!`/`#` 开头、无反斜杠、无 `..` 段。
  `**` 合法（`Read(**)` 匹配工作区内全部路径）。
- 编译：尾 `/**` 编译为子树（**包含父目录本身**）；匹配用 `matched_path_or_any_parents`
  （父目录的规则覆盖子路径）；请求路径含 `..` 或相对路径的前缀组件时拒绝。
- 匹配：Allow 要求请求动作是读/写且在 `actions` 里、模式已编译、全部分析出的路径命中、
  分析完整；Ask/Deny 任一读/写路径命中即命中，`analysis_incomplete` 视为命中，模式未编译
  （非法）也视为命中（fail-closed 收紧）。
- 相对请求路径按**第一个工作区根**解析；进程后来 chdir 不影响结果，引擎从不读取进程 cwd
  （测试 `rule_paths_do_not_follow_process_cwd`）。
- `path:` 前缀规则**不会**因为出现 `*` 自动变成 glob；glob 只能用 `glob:`/括号语法
  （避免旧配置语义突变，计划开放问题 5）。

#### 域名规则（`domain.rs` + `policy.rs`）

- 写法：`domain:<host>` 或 `WebFetch(domain:<host>)`。
- 规范化：去首尾空白；含 `://`、`/`、`?`、`#` → 拒绝（SchemeOrPath）；IPv6 方括号与端口校验；
  去端口；小写；去尾点；IDNA 转换。
- **不支持通配符**：`*` 出现在任何位置都 → `invalid-domain`（`*.example.com` 被拒，
  DoD 5 要求写明）。
- 匹配：Allow 要求动作 `network`、hosts 非空且**全部等于**规则 host；Ask/Deny：`network`
  任一 host 命中；`execute` 任一 host 命中或 `analysis_incomplete`；`read`/`write`/`mcp`/`other`
  一律不匹配。
- hosts 来源：`web_fetch` 的参数与 shell `curl` 等价操作的 virtual op。因此
  `domain:` Allow 只放行 `web_fetch` 类网络动作，不放行 bash 里的 `curl`（计划开放问题 9）。

#### 规则诊断（`rule_parse.rs`）

- 结构：`key_path`、`raw`（截断到 200 字符）、`code`、`message`、`severity`、`disposition`。
- `Display` = `"{key_path}: {message}"`；`summary()` = `"{key_path}: {code}: {message}"`
  （无 key_path 时省略前缀）。
- severity：`Warning` / `Error`；disposition 四值：`accepted`、`downgraded-to-tool-wide`、
  `downgraded-to-global`、`dropped`。
- code 全集：`approved-not-creatable`、`home-unavailable`、`invalid-boundary-value`、
  `invalid-domain`、`invalid-entry-type`、`invalid-glob`、`invalid-rule-decision`、
  `unbalanced-bracket`、`unknown-tool-content`、`workspace-root-unavailable`。
- 展示面：
  - CLI：任何 Error 诊断（含 glob 编译失败）→ `Invalid --allow rule "...": ...`（列
    各诊断 `summary()`，多条用 `; ` 连接）；`--print` 下退出码 1（测试
    `invalid_permission_rule_exits_1_in_print_mode`，样例 `Bash(git *` → `unbalanced-bracket`）。
  - 会话运行期：以 `summary()` 形式进入诊断列表，key_path 形如 `permissions.deny.3`。
  - `/permissions` 面板：错误前缀 `"{User|Project|Local|Managed} settings: {diagnostic}"`
    （label 首字母大写），同 `key_path` 只报第一层。
  - API：`PermissionEngine::rule_diagnostics()`。
  - `kiana doctor` 展示规则诊断**尚未实现**（WP19 软依赖），不要写成已支持。

#### 工作区边界键（`policy.rs`）

- 位置：`permissions` 对象内，六键等价（camel 优先）：`blockReadsOutsideWorkingDirectories` /
  `block_reads_outside_working_directories`、`blockWritesOutsideWorkingDirectories` /
  `block_writes_outside_working_directories`、`denyInsteadOfPrompting` /
  `deny_instead_of_prompting`。
- 值：布尔，或字符串 `"true"`/`"false"`（大小写不敏感）。其它值按**开启**处理并产生
  `invalid-boundary-value` 诊断（fail-closed）。
- `blockReads...`：`read` 请求分析不完整，或任一目标路径不在工作区内（**包括** `/dev/null`
  等中性路径）→ 拒绝；`execute` 请求分析不完整，或任一读路径在工作区外 → 拒绝
  （中性路径豁免）。
- `blockWrites...`：`write` 请求分析不完整，或任一目标路径在工作区外 → 拒绝；
  `execute` 请求分析不完整，或任一写路径在工作区外 → 拒绝（中性路径豁免）。
- 两键同时命中时错误消息同时列出两键，形如
  `Permission denied: permissions.blockReadsOutsideWorkingDirectories and permissions.blockWritesOutsideWorkingDirectories are enabled and ...`。
- 插入位序：灾难性命令 → deny 规则 → shell 等价 deny → **边界键 → 受保护目录 Ask →
  approved → 会话批准 → ask 规则 → 等价 ask → 分析不可信 Ask → allow 规则 → 模式默认**。
  即边界键**先于**会话批准与 `.git`/`.kiana` 的 Ask。
- `bypass` 下**仍然拒绝**（与 deny 规则同级）。这是当前实现；计划开放问题 2 标注该口径
  待产品确认，文档必须如实写成「当前行为 + 待确认」，不能说成最终语义。
- `denyInsteadOfPrompting`：在 `evaluate` 末尾把所有 `Ask` 改写为 `Deny`，消息
  `Permission denied: permissions.denyInsteadOfPrompting converts prompts into denials (the request would have asked: {reason}).`；
  同时 `approval_can_persist()` 返回 false（没有可持久化的批准入口）。
- 校验层级：只有 System/Managed/Enterprise 的 strict schema 严格校验这六个键；其它层宽松
  保留未知键；发布 schema 字节不变（`schemas/` 零改动）。

### 回归命令现状

- `rg -n "^kiana-permissions\s+->" ARCHITECTURE.md` → `115:kiana-permissions   -> kiana-core, kiana-sandbox`。
- `rg -n "^\| (ignore|url) \|" ARCHITECTURE.md` → `:2129 | url | 2.5.8 | — |`、`:2142 | ignore | 0.4.33 | — |`。
- `grep -rn "Ignored malformed" crates/*/src docs/guide docs/COMMON_MISTAKES.md scripts` 当前零命中。
  `crates/kiana-interactive/tests/permissions_dialog.rs:1326` 有一条**负断言**
  `.all(|error| !error.contains("Ignored malformed"))`，它是测试断言，不是文案；不得删除。
  docs/plans 下的历史规划/日志里仍有该字符串，不在本切片验证范围。
- 磁盘：/data 约 57G 可用，/ 约 65G 可用。

## 文档改动要求（逐文件）

### 1. `docs/guide/permissions.md`

新增五节，建议顺序（放在 `### settings 规则对象` 之后、`### 精确 argv 规则` 之前）：
`### 括号语法` → `### 路径 glob` → `### 域名规则`，然后保留 `### 精确 argv 规则`，
其后新增 `### 工作区边界键`，再是改过的 `### 匹配顺序`，最后 `### 规则诊断`。标题必须含
「括号」「glob」「域名」「边界」「诊断」五个关键词（AC28 以此检查）。

- `### 命令行规则语法`：首句改为 `--allow` / `--deny` / `--ask`；表内补
  `glob:actions=read,write:<pattern>`、`domain:<host>`、`Tool(content)` 三行（括号形式详见
  「括号语法」）；补充 bullet：`Bash(cmd)` 精确 / `Bash(cmd:*)` 前缀 / 其它 `*` 通配；
  `path:` 不隐式转 glob。
- `### settings 规则对象`：字段表补 `glob`（string，需配 `actions`）与 `domain`（string，
  不支持通配）；`path` 行补一句「不会自动按 glob 解释」；示例数组加两条：
  `{"glob": "./src/**", "actions": ["read"], "decision": "allow"}` 与
  `{"domain": "docs.example.com", "decision": "allow"}`。
- `### 匹配顺序`：改为 12 行表，在现有第 3 行后插入边界键行（拒绝；bypass 下仍生效），
  其后行号顺延；表后补一段：`denyInsteadOfPrompting` 会把所有「询问」改写为「拒绝」。
- `### 规则诊断`：字段/严重级/disposition/十个 code/三个展示面/doctor 未实现；说明
  Allow 失败丢弃、Ask/Deny 降级的 fail-closed 口径；`raw` 截断 200 字符。
- `## 常见规则示例`：至少补三行：放行某域名 `web_fetch`、只读 glob、
  开启 `blockReadsOutsideWorkingDirectories` 的 JSON 示例。
- `## 限制与排查`：flag 列表补 `--ask`；补 bullet：`/` 是工作区根、主机绝对用 `//`、
  与 Claude Code 的差异、Domain 不支持通配、边界键在 bypass 下当前仍拒绝（待产品确认）、
  `Bash(git status)` 是精确命令（要前缀写 `:*`）。
- 五节都必须与「行为事实」一致；DoD 5 的三个点（`/` 与 `./` 根与 Claude 的差异、Domain
  不支持通配、边界键 bypass 待定）必须有明确文字。

### 2. `docs/guide/settings.md`

- `### permissions 对象` 表：`rules` 行补 `{glob, actions, decision}` 与 `{domain, decision}`；
  新增三行边界键（camel + snake 都写进「字段」列，类型 `bool` 或字符串 `"true"`/`"false"`，
  说明当前语义一句话，并标注「仅 strict 层严格校验」）。
- 表后给一段 JSON 示例，含 glob 规则、domain 规则与三个边界键（值用布尔）。
- 不要改动该文件其它章节。

### 3. `docs/guide/cli.md`

- 权限 flag 表补 `--ask <rule>` 行（说明：追加询问规则；可重复；`deny` 永远优先）。
- 规则语法表补 `glob:actions=read,write:<pattern>`、`domain:<host>`、`Tool(content)` 三行。
- 示例补 3~4 条：`--allow 'Read(./src/**)'`、`--allow 'domain:api.example.com'`、
  `--ask 'WebFetch(domain:docs.example.com)'`、`--deny 'glob:actions=write:./secrets/**'`。
- 「其他行为」第 1 条改为「只给 `--allow` / `--deny` / `--ask` / `--add-dir` 而未给
  `--permission-mode` 时，会以 `default` 模式创建权限引擎」。
- 补一条：非法规则会打印 `Invalid --allow rule "...": ...`（含诊断 code），
  `--print`/headless 下退出码 1。
- 「CLI 的 `--allow` / `--deny` 只影响当前进程」补 `--ask`；排错章节的 flag 列表同步。

### 4. `docs/guide/skills-and-extensions.md`

- `allowed-tools` 写法表：`Bash(git status)` → 「精确命令 Allow（整串逐字匹配）」；
  `Bash(git status:*)` → 「命令前缀 Allow」；`Bash(git status*)` → 「命令通配 Allow」；
  `Read(src/**)` / `Edit(src/**)` → 「路径 glob Allow（读/写动作）」；可补一行
  `WebFetch(domain:example.com)` → 「域名 Allow」。`Bash(*)` 保持「tool-wide Allow」。
- 保留 :72 与 :91 的「invalid 列表、不退化成宽泛规则」表述（对 Allow 仍成立），
  但可补一句：统一解析器对 Allow 的失败是丢弃并记诊断。

### 5. `docs/COMMON_MISTAKES.md`

新增第 17 条，标题形式 `## 17. “规则里的 `/` 和 `./` 都是相对进程当前目录吧？”`，内容：
- `glob:`/括号规则里 `/x` 以**工作区根**为根；主机绝对路径用 `//x`（Windows `//C:/...`）；
  `./x` 与裸模式也按工作区根，含 `/` 的模式锚定、裸模式按 gitignore 任意深度。
- 匹配从不读取进程 cwd：引擎创建时给定工作区根，之后 chdir 不改变结果。
- Claude Code 的 `/` 按 settings 来源根，Kiana 固定工作区根，迁移配置时要改写。
- 证据：`crates/kiana-permissions/src/path_glob.rs`、`crates/kiana-permissions/tests/path_glob.rs`
  的 `rule_paths_do_not_follow_process_cwd`、`docs/guide/permissions.md`。
- 保持该文件既有格式（`## N.`、`证据：`、`---` 分隔）。

## 验证命令（全部在报告第 3 节给退出码）

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

cargo nextest run -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent
cargo clippy -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent
cargo fmt --check -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent

rg -n "^kiana-permissions\s+->" ARCHITECTURE.md
rg -n "^\| (ignore|url) \|" ARCHITECTURE.md
grep -rn "Ignored malformed" crates/*/src docs/guide docs/COMMON_MISTAKES.md scripts

git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --check
```

已知环境限制：全量 `nextest` 的 daemon/时序 flake 与本切片无关；若个别既有测试偶发失败，
重跑一次并在报告里记录测试名与结果，不得修改或跳过测试。

## 不得触碰

- 代码行为：除「与当前行为直接矛盾的纯注释修正」外零代码改动；不得重构、不得删除
  “重复实现”、不得改测试。
- `ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`schemas/`、`reference_project/`、
  `Cargo.toml`、`Cargo.lock` 零改动。
- `docs/plans/` 下除本切片的 `_result.md` 外零改动（不要改计划文件、ROADMAP、README）。
- 不改 `docs/guide/` 里除上述四份之外的页面；不改 `docs/START_HERE.md`、
  `docs/EXECUTION_FLOW.md`、`docs/GLOSSARY.md`、`docs/COMMENT_STYLE.md`。

## 硬性约束（本切片）

1. **禁止一切 git 写操作**：不得 `git commit` / `git push` / `git stash` / `git reset` /
   `git checkout` / `git restore` / `git add`。只允许只读的 `git status`、`git diff`。
2. **依赖零变化**：不得新增或升级依赖，根与各 crate 的 `Cargo.toml`、`Cargo.lock` 必须零改动。
3. **禁止用 `cargo fmt` 修改文件**：只能 `cargo fmt --check`；若报告差异，手动按风格修正
   （本切片原则上只改 Markdown，理论上不应触发 fmt 差异）。
4. **不得删除、弱化、`#[ignore]` 化任何既有测试或断言**；不得改测试文件。特别是
   `crates/kiana-interactive/tests/permissions_dialog.rs` 中 `Ignored malformed` 的
   **负断言**必须保留（它断言该文案不再出现），不得为了让 grep 清零而删除。
5. **`schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、
   `reference_project/` 零改动**；`ARCHITECTURE.md` 只核对不修改。
6. **代码改动只允许纯注释修正**：仅当注释与 S1–S6 的已落地行为直接矛盾时可改，且必须
   逐条写进报告第 2 节，附文件:行与前后文；不得改任何代码 token、文档注释以外的字符串、
   文案、测试。不得借机重构或“清理重复实现”，发现重复只在报告第 5 节记录建议。
7. **只改下列文件**：
   - `docs/guide/permissions.md`
   - `docs/guide/settings.md`
   - `docs/guide/cli.md`
   - `docs/guide/skills-and-extensions.md`
   - `docs/COMMON_MISTAKES.md`
   - `docs/plans/slices/WP04-S7_result.md`（新建，结果报告）
   - 如确有必要，`crates/*/src` 中与行为矛盾的过时注释（纯注释 diff，报告逐条列出）。
   `git diff --stat` 应只出现上述文件；不得顺手格式化或改无关内容。
8. **文档语言与风格**：简体中文；字段名、错误码、命令、路径保持英文原样；示例 JSON 必须
   可解析且符合当前实现；沿用各页面既有的表格/列表风格，不新增大段重复内容。
9. **事实口径**：只写任务书「行为事实」里的内容，不发明功能（例如不要写 doctor 已展示诊断、
   不要写 Domain 支持通配、不要写可以按顶层 settings 键配置边界键）。开放问题要如实标注
   「当前行为 / 待确认」。
10. **`kiana-json` 与单线程约束**：本切片不写运行时代码；若涉及注释提到 JSON 序列化，
    保持「磁盘/模型/协议 JSON 走 `kiana-json`」的正确口径。
11. **测试门禁**：六 crate nextest 必须全绿（既有测试零失败）；clippy 无新增 warning；
    fmt check 通过且未修改文件。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

环境：`export RUSTC_WRAPPER=`、`export CARGO_TARGET_DIR=/data/cargo-target`。

```bash
cargo nextest run -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent
cargo clippy -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent
cargo fmt --check -p kiana-permissions -p kiana-config -p kiana-session -p kiana-interactive -p kiana-resources -p kiana-coding-agent
rg -n "^kiana-permissions\s+->" ARCHITECTURE.md
rg -n "^\| (ignore|url) \|" ARCHITECTURE.md
grep -rn "Ignored malformed" crates/*/src docs/guide docs/COMMON_MISTAKES.md scripts
git diff --stat -- Cargo.toml Cargo.lock schemas
git diff --check
git status --porcelain
```

期望：

- nextest 六 crate 全绿（记录 `Summary ... N tests run: N passed`）。
- clippy 无新增 warning（与改动前基线一致）。
- fmt check 退出 0。
- `rg "^kiana-permissions\s+->" ARCHITECTURE.md` 命中 `:115` 且内容为
  `kiana-permissions   -> kiana-core, kiana-sandbox`。
- `rg "^\| (ignore|url) \|"` 分别命中 `ignore 0.4.33` 与 `url 2.5.8`。
- `grep -rn "Ignored malformed" crates/*/src docs/guide docs/COMMON_MISTAKES.md scripts`
  零命中（测试里的负断言不在该范围）。
- `git diff --stat -- Cargo.toml Cargo.lock schemas` 无输出。
- `git diff --check` 退出 0（无空白错误）。

已知环境限制：全量 nextest 的 daemon/时序 flake 不在本切片范围内；若个别既有测试偶发
失败，重跑一次确认，并在报告中如实记录测试名与最终结果。

## 报告要求（写入 `docs/plans/slices/WP04-S7_result.md`）

六节，简体中文：

1. **目标达成**：AC28 与 DoD 4/5 逐条对照——五节位置与标题、settings/cli/skills/COMMON_MISTAKES
   的改动点、DoD 5 三个必写点的原文摘录；六 crate 测试结果。
2. **改动清单**：逐文件给出位置（标题或行号区间）、增删行数、改动摘要；若做了纯注释修正，
   逐条列出文件:行、原文与改后。
3. **验证输出**：上面每条命令的退出码与关键输出（nextest Summary、clippy 结论、fmt 退出码、
   四条 grep 的原始命中/空输出、`git diff --stat` 范围）。
4. **与任务书的偏差**：实际文档与任务书要求不同的地方（措辞、位置、示例）及原因；没有则写
   「无」。
5. **未做/偏离**：明确列出未覆盖内容（例如 doctor 集成、Claude 顶层边界键兼容、
   Domain 通配、`path:` 隐式 glob）与发现的重复实现/过时注释建议（只记录，不改）。
6. **风险**：文档与实现可能再次漂移的点、兼容性口径（`Bash(cmd)` 精确化、`/` 根与 Claude
   不同）、后续 WP07/08 需要复用的规则语义。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更 fail-closed、
更少承诺）的写法并在报告第 4 节记录。
