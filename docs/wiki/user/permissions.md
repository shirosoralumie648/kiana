# 权限与审批

本页讲 kiana 如何决定一次工具调用是放行、询问还是拒绝，以及你如何用模式、规则、审批和项目信任来控制它。权限层回答「这次调用允不允许」，[沙箱与执行隔离](sandbox.md) 回答「允许之后在什么环境里执行」；两者相互独立，可以只开其中一个，推荐同时开启。

> 版本说明：`kiana --version` 输出 workspace 包版本，该值在编译期取自 `CARGO_PKG_VERSION`。

## 内置只读工具

内置 `internal-docs` 扩展注册的 `internal_docs` 工具在权限层按只读（`Read`）分类，不读写任何文件路径，因此在 `default`、`workspace`、`read-only` 和 `accept-edits` 模式下都直接放行（显式的 Deny/Ask 规则仍然优先）。该豁免只认经校验的内置扩展来源；SDK 或其它扩展注册的同名 `internal_docs` 工具按普通 `Other` 工具处理，不会自动放行。

## 快速开始

不写任何权限配置时，会话默认使用 `workspace` 模式：工作区内读/写/可分析执行
放行，工作区外与 MCP 询问，凭据路径拒绝；print/json 无交互 UI 时询问一律按非交互
拒绝处理（RPC 通过自己的审批通道处理）。需要更保守或更宽松时显式选择：

```bash
# 默认安全工作区：区内读写/可分析执行放行，区外询问
kiana --permission-mode workspace

# 读放行；写、执行 shell、MCP 工具逐次询问
kiana --permission-mode default

# 只读：工作区内读放行，其余默认拒绝
kiana --permission-mode read-only
```

用规则放行或拒绝具体操作：

```bash
# 放行 git status，拒绝 rm；其余仍按 default 模式询问
kiana --permission-mode default \
  --allow "command:git status" \
  --deny "command:rm"
```

把同样的配置写进全局 settings（`~/.kiana/agent/settings.json`）：

```json
{
  "permissions": {
    "mode": "default",
    "allow": ["command:git status"],
    "deny": ["command:rm"],
    "addDirs": ["../shared"]
  }
}
```

项目级配置写在 `<项目>/.kiana/settings.json`，但只有项目受信任时才会加载；项目本地配置写在 `<项目>/.kiana/settings.local.json`。详见下文「配置与持久化」与「项目信任」。

## 在终端批准和重跑

Agent 实时工具审批中的普通命令默认选中「仅允许这一次」。高风险命令、文件或其他非命令许可，以及沙箱拦截后的重跑默认选中拒绝。审批卡本身不会一键放行：按 `1`、`y` 或 `Y`（以及第 2 项存在时的 `2`）只会把选项切过去，核对选中项后按 `Enter` 才提交；不在打字时批准一次只需「选中键 + `Enter`」两步。按方向键或 `Shift+Tab` 也可以移动选中项，`3` / `n` / `N` 或 `Tab` 进入填写拒绝理由（填写时 `Tab` 返回选择），`Esc` 随时立即拒绝。

防误触规则：

- **正在打字时不抢键盘**：如果弹卡前 700ms 内你还在往主输入框打字，卡片上方会提示「有一条等你批准」。此后打出的字（包括中文输入法上屏和 `y` 字母）继续记入原输入框草稿，一个字符都不丢；打字途中的 `Enter` 和方向键会被拦下，不会发送或覆盖草稿，等处理完审批草稿仍在输入框里。
- **切换回审批卡**：停手约 700ms 后按键恢复对卡片生效；按 `Tab` 或鼠标点一下选项会立即切到卡片，且 `Tab` 不会误开拒绝理由输入框。切回卡片后核对选中项，直接按 `Enter` 确认即可。
- **刚出现的冷却期**：每张审批卡首次显示后的 400ms 内，`1` / `2` / `y` / `Y`、按网站放行卡上的 `3` 和 `Enter` 都不生效，连续弹出的下一张卡同样重新计时。粘贴后的 150ms 内紧跟着的回车也不算确认。
- **粘贴永不批准**：括号粘贴的内容不会触发选中或放行。填写拒绝理由的输入框内可以正常粘贴文字并按 `Enter` 提交拒绝。
- **其他界面**：VS Code 集成终端审批卡同样先按 `Y` 选中、再按 `Enter` 确认，出现后 400ms 冷却且多字符粘贴忽略；IDE 侧边面板、Desk 网页和手机页只提供显式按钮点击，不监听全局单键；Work 工单审批卡同样先选中再按 `Enter` 确认。

- 「仅允许这一次」只批准屏幕上这次工具调用。可安全记住的操作还会出现第 2 项，授权范围以卡片显示为准。文件操作按工具和目标区分，命令授权可按前缀或完整命令与工作目录区分。
- 打开 `/permissions` 可以查看会话授权数量、是否包含联网，以及已放行的网站、范围和放行时间。切换权限档位、换会话或退出会清除临时授权（包括本会话放行的网站）。受保护目录的写入和高风险操作仍要单独确认。
- 区外读取（`read`、`grep`、`find`、`ls`）在 `workspace` 模式下会弹出原生审批卡，默认选中「拒绝」。卡片提供三个选项：
  - 「只读这个文件」：只放行本次调用（按 `1` 选中，再按 `Enter` 确认）。
  - 「本会话可以读这个文件夹」：在选项描述里给出实际授权的目录完整路径；按 `2` 选中，再按 `Enter` 批准。`read` 授权目标所在的目录；`grep`、`find`、`ls` 在目标是目录时授权该目录本身，目标是文件时授权其父目录。之后同一会话里内建只读工具读取该目录（含子目录）下的文件不再询问，读其他目录仍会询问。目录授权只在内存中生效，不写配置文件，只对这四种内建只读工具生效；同名扩展工具、写操作、执行操作、显式 Deny 规则和安全地板都不受此放行影响。`/permissions` 可以查看和撤销这条授权，切换权限档位、换会话或退出也会清除。远端工作区会话不提供「本会话可以读这个文件夹」：客户端拿不到远端文件系统信息，无法判断远端目标是文件还是目录。
  - 用户最近一条输入里出现了目标路径字符串时，卡片标题会标注「你提到的文件」；否则显示「读取工作区外路径」。扩展或宿主覆盖同名 `read`/`grep`/`find`/`ls` 工具时，审批卡按工具名和完整参数展示，不套用内建只读工具的路径预览与目录授权。
- 已批准的本地命令仍受系统沙箱限制，文件隔离不会因为联网批准而取消。
- 未走按站卡的简单联网命令若先遇到断网拦截，仍可能显示「在沙箱外重跑这一次」重试卡：选「在沙箱外重跑这一次」只给这次命令放开网络，保留文件隔离；选「本会话允许联网」可让当前工作区内可完整分析、不读写文件的简单联网命令复用网络权限。显式询问与拒绝规则仍生效。
- 写入被拦时，只有命令分析和失败路径一致，且后端能保留受保护子目录，才可单次放开显示的目录。不能用该卡绕过托管代理或只读模式。重跑可能重复之前的操作，无法确定是否安全时请选「不用了」。

### codemode 脚本里的步骤

codemode 脚本里的嵌套工具调用仍逐个经过权限审批：脚本里删除文件、运行联网命令等会在具体步骤弹出审批卡，TUI 的工具列表、审批卡标题和历史回放会把该步骤标为「脚本第 N 步」。脚本中途失败时，结果会列出之前已执行的步骤且不会撤销已发生的写操作。每步独立撤销和每步独立会话记录尚未支持（检查点仍按 turn/工作目录，会话记录只保存父工具结果）；非 TUI/RPC 客户端的审批卡暂不显示步骤号。

### 按网站放行联网

Linux bubblewrap 沙箱支持托管网络代理，可以把联网限制在明确放行的网站，而不是一次放开全部网络。

- 一条联网命令需要确认时（例如 `curl https://example.com/...`、`curl 地址 | head`、`npm install left-pad`），确认框会写明要访问的网站：放行的精确域名列表、默认只允许 HTTPS（443 端口）、只有命令明确使用 `http://` 时才对该命令中写出的域名放行 80 端口明文 HTTP、未列出的网站会被代理拒绝、记录保存在哪里、以及可在 `/permissions` 撤销。
- 三种放行范围和拒绝选项（确认框下方展示完整规则）：
  - `仅这一次`：只给这次工具调用发放一次性放行凭证。命令首次执行就在允许访问这些网站的代理环境里运行，不再先断网失败再重跑，也不会再问第二次。
  - `本会话允许 <网站>`：把这条规则记入本会话（`/permissions` 里可见、可撤销，切换权限档位或退出时清除），同时本次调用立即在放行环境里运行。
  - `这个项目一直允许 <网站>`：把展开后的精确域名（只存精确域名，不存通配）追加写入 `<项目>/.kiana/settings.local.json` 的 `permissions.rules`，带 `kiana-domain-grant:v1:<时间戳>` 原因标记，并立即在本次调用生效。只有项目受信任、能正常写入该文件时才提供并生效；写盘失败则本次也不放行。项目不受信任时即使磁盘上留有记录也不会加载。
  - `拒绝并说明原因`：拒绝这次调用，可以填写拒绝理由；不会放行任何网站。
- 常用包源从命令推导：`npm` / `pnpm` / `yarn` / `bun` 安装对应 `registry.npmjs.org`；`pip` 对应 `pypi.org` 与 `files.pythonhosted.org`；`cargo` 对应 `crates.io`、`static.crates.io`、`index.crates.io`；`git` / `gh` 对应 `github.com`、`api.github.com`、`objects.githubusercontent.com`。推不出明确网站、或命令含危险/不可完整分析内容时不提供持久按站档。
- 只放行了 `registry.npmjs.org` 时，`npm install` 可以完成；同一条或后续命令尝试访问其他网站会被代理拒绝，管道命令在 bash/zsh 下带 `pipefail` 会非零退出并标记为失败（不显示为「完成」）。如果命令里还能静态识别出尚未放行的网站（例如再执行 `curl https://other.example`），失败后会弹出重跑卡，写明「重跑将按网站放行：<列表>」，重跑时同时放行已开启规则和这次识别出的网站；如果识别不出新网站（例如已放行 npm 源，但安装脚本访问了别的域名），不会重复弹卡，命令按失败返回，可用 `/permissions allow-domain <域名>` 放行后重试。
- 无法静态解析出网站或已批准规则之外的联网失败（例如换 IP、跳转其他域名、脚本内访问别的域名被拦下），命令非零退出，不会显示为「完成」。

#### `/permissions` 查看、预设与撤销

在终端里按 `2` 或 `3` 选中放行范围，核对 `›` 所在行的范围和域名后再按 `Enter`。撤销时，如果面板里看不到目标网站，可以输入域名筛选，再选择「撤销 · 本会话允许网站」或「撤销 · 本项目允许网站」。撤销一个网站不影响另一个网站的授权。

终端里可以直接用 `/permissions` 或带参数的子命令（headless 文本命令 `kiana -p '/permissions …'` 同样支持）：

- 原生 TUI 不带参数执行 `/permissions` 打开权限面板：除了切换权限档位，还会把本会话授权和本项目放行过的网站作为「撤销 · …」选项列出（显示范围和时间，Enter 直接撤销）；按 `Ctrl+O` 或执行 `/permissions report` 打印完整报告，报告末尾列出已放行网站、范围、放行时间和撤销命令。
- headless 文本模式不带参数执行 `/permissions` 直接打印完整报告（含网站列表、范围、时间）。

```text
/permissions                                  报告末尾列出已放行网站、范围、放行时间
/permissions allow npm [--project]            放行 npm 源（registry.npmjs.org）
/permissions allow pypi [--project]           放行 PyPI 源（pypi.org、files.pythonhosted.org）
/permissions allow crates [--project]         放行 crates.io 源（crates.io、static.crates.io、index.crates.io）
/permissions allow github [--project]         放行 GitHub（github.com、api.github.com、objects.githubusercontent.com）
/permissions allow-domain <域名> [--project]  放行一个精确域名（默认本会话；--project 写入项目本地设置）
/permissions revoke-domain <域名>             撤销本项目的这个域名放行记录
/permissions revoke-session <id>              按 /permissions 列表中的 id 撤销一条会话放行
```

不加 `--project` 的包源放行只记入本会话；四个包源**默认都不开启**，需要用户显式执行上面的命令或在确认框批准。`--project` 的包源放行展开成精确域名写入 `.kiana/settings.local.json`（要求项目受信任）。会话授权（含 `Grant::Domains` 域名规则）和本项目放行记录都会在原生 TUI `/permissions` 面板里作为「撤销 · …」选项出现，并显示范围和时间。

#### Landlock 与 macOS Seatbelt

托管代理按站隔离只在 Linux bubblewrap 后端生效。Landlock 和 macOS Seatbelt 不支持按网站代理，界面和报告会明确写出这一点，不假装按站隔离：批准后提供的是整次允许联网（`FullAccess` 直连，文件系统隔离继续生效），初始确认卡只提供「仅这一次」，断网失败后的重跑卡按命令类型提供「仅这一次」和「本会话允许联网」（只对可完整分析的简单命令），不提供按网站放行。如果在非 bubblewrap 后端执行 `/permissions allow <包源>` 或 `allow-domain` 持久按站规则，会明确返回“当前沙箱后端不支持按网站隔离”，不会写入看似按站的规则。

## 权限层什么时候启用

权限层**默认启用**（S0-A / I-03 Stage 2）：没有任何 `permissions` 配置时，会话
安装 `workspace` 模式的引擎，并同时安装 `workspace-write` 沙箱。只有显式关闭才
会回到“没有权限层”的行为：

| 配置来源 | 说明 |
| --- | --- |
| 无 `permissions` 配置或仅有空对象 `{}` | 未提供有效策略，可继续读取环境变量。没有其他覆盖时使用 `workspace` |
| `permissions.mode` 显式为 `default` | 使用 `default`，读操作默认放行，其余操作按规则询问 |
| `permissions` 对象中的 `mode`/`rules`/`allow`/`deny`/`ask`/`addDirs`/`workspaceRoots`/`additionalDirectories` 或[工作区边界键](#工作区边界键) | 按配置构造。省略权限模式时使用 `workspace` |
| `--permission-mode <mode>` | 覆盖 settings 的模式 |
| `--allow <rule>` / `--deny <rule>` / `--ask <rule>` / `--add-dir <dir>` | 追加规则/可写根；不会关闭引擎 |
| `KIANA_PERMISSIONS` 或 `KIANA_PERMISSION_MODE` | settings 没有有效 `permissions` 配置时作为回退 |
| `permissions.mode: "off"` 或环境变量 `off` | **显式关闭**权限检查（唯一关闭方式，需用户明确配置） |

显式关闭后不会安装默认引擎；沙箱是否启用见 [沙箱与执行隔离](sandbox.md)。

## 在 Agent 会话中切换权限

在主输入框按 `Shift+Tab`，底栏会按 **工作区内自动 → 改文件不问 → 只读 → 改文件先问 → 工作区内自动** 循环。每档使用固定符号和颜色：`+` 工作区内自动、`~` 改文件不问、`-` 只读、`?` 改文件先问、`!` 跳过权限检查，无色终端也能按符号区分；主输入框边框跟随当前权限色，切换后底栏短暂显示新档位说明。输入框中的草稿会保留。任务运行中也可以切换，下一次工具调用使用新档位，已经开始的操作会继续。切换会清空本会话的「总是允许」记录，保留配置文件里的规则。

点击底栏档位或输入 `/permissions` 查看五档的说明。用 `↑↓` 选择，`Enter` 应用，`Esc` 取消。选中「仅本会话」时不写设置。要给新会话使用，按 `Tab` 或点击「设为默认」再确认。Kiana 只修改用户设置里的 `permissions.mode`。项目策略、管理员策略和启动参数仍按各自优先级生效。用 `/new` 或 `Ctrl+N` 新建会话时会沿用当前档位（「跳过权限检查」除外），并在新会话第一行说明沿用了哪一档；「跳过权限检查」不会自动沿用，需要在新会话中通过 `/permissions` 重新确认开启。

- 「跳过权限检查」只在选择器里提供。它会放行所有工具调用，显式拒绝规则和沙箱限制仍生效。核对警告后按 `Y` 确认，`Esc` 或 `N` 取消。启用 `disableBypassPermissionsMode` 后该档置灰。
- 计划模式下保持只读。如需切换，先用 `/plan approve` 审批计划，或用 `/plan off` 退出。
- 在面板按 `Ctrl+O` 或输入 `/permissions report`，分别查看权限规则、请求的沙箱模式与实际生效的沙箱。切换权限档位不会改写沙箱设置。

## 权限模式

`--permission-mode` 与 settings 的 `permissions.mode` 接受五个规范值：

| 模式 | 读 | 写 | 执行 shell | MCP / 其它工具 |
| --- | --- | --- | --- | --- |
| `workspace`（默认） | 工作区内允许；区外询问 | 工作区内允许；区外/`.git`/`.kiana` 询问 | 区内且可静态分析时允许；区外/网络/危险命令/解释器脚本询问 | MCP 询问；内建非文件工具允许；扩展工具与网络工具（`web_fetch`/`web_search`）询问 |
| `read-only` | 工作区内允许，区外拒绝 | 拒绝 | 内建 Bash 通过只读分类后允许 | MCP 拒绝。网络查询的例外及其它工具的规则见下文 |
| `default` | 允许 | 询问 | 询问 | 询问 |
| `accept-edits` | 允许 | 工作区内允许；区外与 `.git`/`.kiana` 询问 | 询问 | 询问 |
| `bypass` | 允许 | 允许 | 允许 | 允许 |

`workspace` 是产品默认：它把“允许”限制在可静态证明位于工作区内的操作，并把
不可分析的命令（未闭合引号、变量重定向、`python -c` 等内联脚本）降级为询问。
`workspace-write` 沙箱限制写入与网络，并保护默认凭据和守护进程套接字等读取路径。工作区外的其他读取由权限层的静态分析判断。解释器/包装器漏报与 TOCTOU 需要按当前安全实现和目标平台重新核验；V1.1 时期的威胁分析见[历史实现记录](../reference/implementation/README.md)。

表中的「允许/询问/拒绝」是模式给出的默认结论，不是最终结论：

- 显式 `allow` 规则优先于模式。shell 中的网络访问、危险命令与不可信分析仍会按相应检查询问或拒绝，即使已有 `Tool{bash,Allow}` 或宽松的「总是允许」记忆。变量展开（例如 `$SCRIPT`）等动态内容也始终询问；只有精确 argv 规则（`argv`，见后文）可以覆盖明确的内联解释器脚本（例如 `python3 -c ...`）。只读权限门控先于已有批准与 Allow，详见[计划模式与只读命令](#计划模式与只读命令)。
- 显式 `deny` 规则优先于批准记录及 `ask` / `allow` 规则。`--permission-mode bypass --deny bash` 仍然拒绝 `bash`。
- 灾难性命令检查先于一切规则；只有 `bypass` 会跳过它。
- 写入 `.git` / `.kiana` 是安全确认：在 `default` / `accept-edits` 下即使有 `allow` 规则也会每次询问；`read-only` 直接拒绝；`bypass` 跳过确认。
- `bypass` 可以被 `disableBypassPermissionsMode` 强制降级为 `default`（管理员层常用它做强制限制）。

`workspace` / `accept-edits` 的「工作区内」按会话工作目录与 `addDirs` 计算。符号链接会先解析真实路径再判断。两种模式默认使用 `workspace-write` 沙箱。

命令行仍接受 `workspace-write` 和 `danger-full-access` / `bypass-permissions` 作为兼容别名，分别对应 `accept-edits` 和 `bypass`。`--permission-mode plan` 已弃用，现等同于 `--plan`。

## 计划模式与只读命令

进入计划模式会保存进入前的权限，并启用 `read-only`。批准后恢复进入前的权限。`approval` 中选择自动接受编辑（切到「改文件不问」）则切换到 `accept-edits`，原权限已是 `read-only` 时继续保持只读。继续规划及审批超时均保留只读权限。

只读门控在显式 Deny 和工作区边界之后、已有批准与 Allow 之前检查。工作区外的 `Read` 以及被门控拒绝的 `Write`、`Execute`、`Network` 和 `MCP` 无法通过 Allow 或已有批准解禁。内建 Bash 需通过只读分类。内建 `web_fetch` 和 `web_search` 可用，同名扩展走普通网络审批。内建规划与提问工具仍可用。被门控默认拒绝的 `Other` 可继续匹配显式规则或批准。

`planning.readOnlyShell.enabled` 默认为 `true`。设为 `false` 后，只读权限中的内建 Bash 全部被分类器拒绝。`planning.readOnlyShell.allow` 与 `planning.readOnlyShell.deny` 按字面 argv 前缀逐段匹配。每段都要命中 allow 且避开 deny。动态展开、命令替换、写重定向与写入型参数会被额外拒绝，执行时仍受沙箱约束。

- 默认 allow 包括 `git status`、`git diff`、`git log`、`git show`、`git branch`、`git rev-parse`、`ls`、`pwd`、`cat`、`head`、`tail`、`rg`、`grep`、`find`、`sed -n`、`wc`、`file`、`stat`、`date`。
- 默认 deny 包括 `rm`、`rmdir`、`mv`、`cp`、`dd`、`tee`、`truncate`、`chmod`、`chown`、`kill`、`pkill`、`git push`、`git checkout`、`git reset`、`git clean`、`git stash`、`npm`、`pnpm`、`yarn`、`cargo build`、`cargo run`、`cargo install`。其余未命中 allow 的命令也会被拒绝。
- 显式配置的前缀列表替换对应的分类器默认列表，多个显式配置层的列表会累加去重。

## 工具如何分类

权限引擎会先给工具调用归类，再套用模式与规则：

| 工具名 | 动作类别 | 说明 |
| --- | --- | --- |
| `read`、`ls`、`grep`、`find` | 读 | 模式默认放行 |
| `edit`、`write`、`apply_patch` | 写 | `workspace` / `accept-edits` 可在工作区内自动放行 |
| `bash`、`powershell` | 执行 | 会做命令与写入路径分析 |
| `mcp__<server>__<tool>` | MCP | 按 MCP 规则与 annotations 处理 |
| 内建 `task`/`skill`/记忆工具 | 其它 | `workspace`：非文件系统**内建**工具允许（仍受显式 deny 规则约束）；`default`：询问；`read-only`：拒绝 |
| 扩展/SDK 工具（裸名或 `plugin:`） | 其它 | `workspace`：**询问**；扩展可以执行部署、远程 API 等宿主副作用，不能仅凭模式免审 |
| `web_fetch` / `web_search` | 网络 | `workspace` 和 `default` 询问，`read-only` 允许内建 Web 查询，`bypass` 允许 |

`apply_patch` 从补丁解析出的目标路径与会话注入的路径取并集；客户端自报的
`kiana_permission_paths` 会被删除，不能用来隐藏真实目标。

## 审批交互

Work 审批到期后，记录 policy 的过期决定并让同一 Run 失败；过期批准不能生效，变更过的审批实例不能落决定。

工单因审批过期而失败时，Work 交接卡、本地老板台和账号管家（含手机网页）收到回执后显示“审批过期，未及时处理”。请核对工单后重新派工。审批已在别处处理时，旧卡片不能覆盖已有决定。 同一 Run 并行等待多项审批时，以真正让执行停止的决定为准。

默认 Agent 终端逐条展示请求。多条请求同时到达时，标题旁会显示“等待处理 N 项”。先核对工作目录、完整命令或文件变更，再选择操作。普通命令默认选中「仅允许这一次」，高风险命令、非命令许可和沙箱拦截后的重跑默认选中拒绝。高风险请求和 Worker 请求没有会话授权选项。

模型会在系统提示词的 `<environment>` 段看到当前权限模式、工作区根、已批准的网络域名、当前谁能审批以及 `AskUserQuestion` 是否可用，并被要求在被拒绝后不换路径、工具或参数重试，也不绕过审批。实际授权仍由权限引擎和你的选择决定。

**复合命令按一次调用审批。** 例如，允许 `git status && git diff` 会覆盖其中两个子命令。若只想执行其中一个，按 `Tab` 写明需要拆分的部分，再按 `Enter` 拒绝本次请求。

### 实时工具审批的按键

通过 `/approvals` 打开的项目派工审批使用[卡片自己的按键和授权范围](keybindings.md)。

| 按键 | Agent 实时工具审批的行为 |
| --- | --- |
| `PgUp` / `PgDn` | 滚动查看命令、理由和变更。窗口过小时先放大 |
| `↑` / `↓` 或点击选项 | 更改选中项。仍需确认 |
| `1` / `y` / `Y` | 选中「仅允许这一次」，包括卡片显示的沙箱重跑；仍需按 `Enter` 确认 |
| `2` | 卡片提供第 2 项时，选中按显示范围的本会话许可；仍需按 `Enter` 确认 |
| `Enter` 或点击确认 | 提交当前选项。高风险操作也会执行已选中的单次许可，请先核对 |
| `3`（只在按网站放行的卡上） | 选中「这个项目一直允许」；仍需按 `Enter` 确认。这张卡用 `4` 填拒绝理由 |
| `3` / `n` / `N` / `Tab` | 打开拒绝理由输入框。`Enter` 拒绝并发送理由，再按 `Tab` 返回选择 |
| `Esc` | 直接拒绝本次请求（不写理由），本轮停下，把输入框还给用户 |
| `Ctrl+C` | 取消请求，本次操作不会执行 |

**拒绝后本轮怎么走。** 直接拒绝（`Esc` 或未写理由的拒绝）会让本轮停下：同一批里排在后面、还没开始且会改东西的调用不再执行，标成“因为前一步被拒绝，没有执行”；只读调用照常执行；已经在跑的命令不受影响，历史里每个调用都有对应的结果。本轮停下后光标回到输入框，用户可以直接说下一步。

在拒绝理由输入框里写明理由再拒绝时，本轮不停止：理由会交给模型，模型按理由调整后继续；同一批里排在后面的非只读调用仍然跳过。给模型的话会写清用户拒绝了什么、不要换一个工具做同一件事、不确定就问。会话设置里可以改成「拒绝后继续」：开启后拒绝不跳过同批调用也不停本轮，只把拒绝和理由交回模型（没有理由时让模型停下或询问）。这个开关只在当前会话生效，不写入设置文件。`-p` / `--mode json` 无头模式按非交互规则 fail-closed 处理，不当作有人点击拒绝：给模型的说明会写清没人能批准、不要重试同一条调用，并给出可照抄的 `--allow` 参数（规则本身不够时指向 `--yes`）。

见[终端审批处理](../../../crates/kiana-coding-agent/src/agent_tui/dialog.rs)和[操作图示](interactive-mode.md#审批卡与模态)。RPC 宿主没有接入进程内审批卡时，[适配器](../../../crates/kiana-server/src/rpc_mode/ui/permission.rs)使用选择列表，遵循宿主实际提供的选项。

### 「总是允许」写到哪里

默认 Agent 终端在请求适用时提供第 2 项，按卡片显示的范围记住会话授权。[会话批准](../../../crates/kiana-session/src/agent_session/approval.rs)只在内存里记住当前请求的授权键。切换权限或会话后应重新核对。它不会向项目文件写入规则。

支持持久批准的其他宿主可提供项目或本机作用域。项目授权写入 `<cwd>/.kiana/settings.json`，项目本地授权写入 `<cwd>/.kiana/settings.local.json`。两者都要求项目受信任。保存的规则无法覆盖显式拒绝或安全确认。

[持久授权规则](../../../crates/kiana-policy/src/approval.rs)按调用类型生成。简单命令可能按程序和子命令前缀匹配，文件工具按目标路径匹配，其他工具可能按名称匹配。需要明确限定命令参数时，参见[精确 argv 规则](#精确-argv-规则)。

以下情况不提供「总是允许」，只能逐次批准：

- 写入 `.git` / `.kiana`（安全确认每次重新询问）。
- 声明 `destructiveHint: true` 或 `openWorldHint: true` 的 MCP 工具。

没有交互式 UI（`--print`、`--mode json`；RPC 通过 `extension_ui_request` 有审批通道）时，「询问」默认按拒绝处理，不会静默放行。被拒时交给模型的是非交互说明（`Permission required for this action:`、`Reason:`、没人能批准、不要重试同一条调用，以及可照抄的 `--allow` 参数；规则本身不够时指向 `--yes`），不是审批卡文案。print/json 路径可以用 `--yes` / `-y` 把这种无 UI 的 `Ask` 当作 Allow once（等效于有人点击「本次允许」，并留下 `permission_decided` 事件）；它不是 bypass，`Deny` 规则、灾难性命令检查与权限模式仍然优先。详见[无头模式](headless.md#自动批准--yes)。

## 规则参考

### 命令行规则语法

`--allow`、`--deny` 与 `--ask` 接受同一种规则文本。

| 写法 | 示例 | 匹配对象 |
| --- | --- | --- |
| 裸工具名或以 `*` 结尾/开头的模式 | `bash`、`mcp__docs__*`、`*__read` | 工具名 |
| `tool:<pattern>` / `tool=<pattern>` | `tool:mcp__*` | 工具名 |
| `command:<words>` / `command=<words>` | `command:git status` | 命令前缀（Allow 只对简单命令生效） |
| `command:<words>*` | `command:git status*` | 显式通配的命令 |
| `path:<prefix>` / `path=<prefix>` | `path:/tmp/shared` | 路径前缀 |
| `glob:actions=read,write:<pattern>` | `glob:actions=read:./src/**` | 指定动作的路径 glob，动作列表必填且非空 |
| `domain:<host>` | `domain:docs.example.com` | 规范化后的域名 |
| `Tool(content)` | `Bash(git status)`、`Read(./src/**)` | 随工具解释内容，详见[括号语法](#括号语法) |
| 裸文本含空白 | `git status` | 命令前缀 |
| 裸文本以 `/`、`~`、`$`、`.` 开头，或为 Windows 盘符绝对路径或 UNC 路径 | `/tmp/shared`、`~/.ssh`、`C:/shared` | 路径前缀 |

补充规则：

- 工具名模式只支持开头或结尾的 `*`，不支持中间通配。
- `exact:` 表示精确命令，`wildcard:` 表示命令通配，`argv:` 按空白切分出精确 argv。`approved:` 仅供内部审批使用，文本创建会触发 `approved-not-creatable`。
- 前缀在首个 `:` 或 `=` 之前，大小写不敏感。遇到未知前缀时，按无前缀的整串文本解析。裸路径按路径前缀处理，含空白的裸命令按旧式命令前缀处理，尾随 `*` 时按命令通配处理，其余裸文本按工具名处理。
- `Bash(cmd)` 表示精确命令，`Bash(cmd:*)` 表示命令前缀，其它未转义的 `*` 用于命令通配。
- 路径前缀支持 `~`、`$HOME` 与相对路径；相对路径按第一个工作区根（通常是会话 cwd）解析。
- `path:` 始终是路径前缀，出现 `*` 时也按前缀解析。路径 glob 用 `glob:` 或路径类工具的括号语法。
- `--allow` / `--deny` / `--ask` 只影响当前进程，不会写回 settings。
- `--allow` / `--deny` / `--ask` 的规则值不能以 `-` 开头（会被当成下一个选项）；遇到这种规则时改用 settings。

### settings 规则对象

`permissions.rules` 是对象数组：

```json
{
  "permissions": {
    "mode": "default",
    "rules": [
      { "tool": "read", "decision": "allow" },
      { "command": ["git", "status"], "decision": "allow" },
      { "command": "git diff --stat", "exact": true, "decision": "ask" },
      { "argv": ["python3", "script.py"], "decision": "allow", "reason": "reviewed script" },
      { "path": "/workspace", "decision": "allow", "actions": ["read"] },
      { "glob": "./src/**", "actions": ["read"], "decision": "allow" },
      { "domain": "docs.example.com", "decision": "allow" },
      { "pattern": "mcp__docs__*", "decision": "allow", "reason": "docs server is read-only" }
    ]
  }
}
```

字段：

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `tool` / `pattern` | string | 工具名模式，支持开头/结尾 `*` |
| `command` | string 或 string[] | 默认是命令前缀；数组逐项作为前缀词 |
| `exact` | bool | 配合 `command`，按完整命令精确匹配 |
| `wildcard` | bool | 配合 `command`，把 `*` 当作通配符 |
| `argv` | string[] | 完整 argv（可执行文件 + 全部参数）精确匹配；见「精确 argv 规则」 |
| `path` | string | 路径前缀，支持 `~`、`$HOME`、相对路径，不会自动按 glob 解释 |
| `glob` | string | 路径 glob，需配 `actions` |
| `domain` | string | 主机名，不支持通配符 |
| `actions` | string[] | 指定规则作用的动作。路径前缀可指定 `read`、`write`、`execute`、`network`、`mcp`、`other`，路径 glob 匹配读写动作 |
| `decision` | `allow` / `ask` / `deny` | `rules` 中的对象必须提供有效决策；`allow`、`ask`、`deny` 数组中的对象按数组决策处理 |
| `reason` | string | 展示在审批卡或拒绝信息中的原因 |

也可以在 `permissions.allow`、`permissions.deny`、`permissions.ask` 中用字符串简写，写法与命令行规则相同。

```json
{
  "permissions": {
    "allow": ["tool:read", "command:git status"],
    "deny": ["command:rm", "path:~/.ssh"],
    "ask": ["command:git push"],
    "addDirs": ["../shared"]
  }
}
```

`permissions.addDirs`、`permissions.workspaceRoots`、`permissions.additionalDirectories` 都表示额外可写工作区根；`--add-dir` 是它们的命令行等价物。相对路径按会话 cwd 解析。

### 括号语法

`Tool(content)` 的工具名只接受 `[A-Za-z0-9_.*-]`。工具名位置含空白时，整串按旧式命令规则解析。工具名通常转为小写，`glob`、`webfetch`、`websearch` 分别归一为 `find`、`web_fetch`、`web_search`，`mcp__` 前缀的工具名保留原大小写。

括号按嵌套层数配对，外层 `)` 必须是去掉规则首尾空白后的最后一个字符，否则产生 `unbalanced-bracket`。`\(`、`\)`、`\\` 可用于转义，Bash 内容解析时会还原这三个字符。内容为空或恰好为 `*` 时，规则作用于整个工具（tool-wide），例如 Allow `Bash(*)` 等价于 Allow `bash`。

| 写法 | 匹配方式 |
| --- | --- |
| `Bash(cmd)` | 精确命令。`allow` 比较去掉首尾空白后的完整原文。`ask` 和 `deny` 也检查复合脚本中参数相同的调用 |
| `Bash(cmd:*)` | 命令前缀，按空白切分单词；前缀含换行时不采用前缀匹配 |
| `Bash(cmd*)` | 命令通配，适用于其它未转义的 `*` |
| `Read(pattern)` / `Grep(pattern)` / `Find(pattern)` / `Ls(pattern)` | 路径 glob，动作固定为 `read` |
| `Edit(pattern)` / `Write(pattern)` / `apply_patch(pattern)` | 路径 glob，动作固定为 `write` |
| `WebFetch(domain:host)` | 域名规则 |

S6 统一解析后，`Bash(git status)` 是精确命令。旧版 skills 曾把它解析成命令前缀，要保留前缀匹配请写 `Bash(git status:*)`。

其它工具的非空内容（`*` 除外）会产生 `unknown-tool-content`。Allow 规则丢弃，Ask 或 Deny 收紧为整工具规则。

### 路径 glob

文本规则可写成 `glob:actions=read,write:<pattern>`，其中动作列表必填且非空，也可用 `Read(./src/**)` 等括号写法，由工具决定动作。设置对象用 `glob` 和 `actions`。

| 模式开头 | 解析根与匹配 |
| --- | --- |
| `//` | 主机绝对路径，Windows 用 `//C:/...`，当前不支持 UNC `//server/share` |
| `~/` | 用户主目录 |
| `/` | 第一个工作区根。Claude Code 的 `/` 按 settings 来源根解析，Kiana 的 `/` 固定按工作区根解析 |
| `./` | 第一个工作区根，模式锚定到根 |
| 无根标记 | 第一个工作区根。含 `/` 的模式锚定到根，不含 `/` 的模式按 gitignore 语义匹配任意深度 |

模式必须非空，最多 1024 字节、64 段，去掉根标记后不能以 `!` 或 `#` 开头，也不能包含反斜杠或 `..` 段。`**` 合法，例如 `Read(**)` 匹配工作区内任意深度的路径。尾部 `/**` 匹配整个子树，包括父目录本身。匹配会检查目标路径及其父目录，拒绝含 `..` 或在相对形式中含路径前缀组件的目标。

相对请求路径按第一个工作区根解析。引擎取创建时提供的工作区根，匹配时不读取进程 cwd，后续 `chdir` 不改变结果。

- Allow 要求请求为 `actions` 中列出的读或写动作，模式已编译，分析完整，且至少有一条分析出的路径，所有路径均命中。
- Ask / Deny 检查规则动作覆盖的读写路径，任一路径命中即可。执行请求的 `analysis_incomplete` 按命中处理。规则保留但模式未编译时，请求符合动作限制或包含相关路径即可触发限制。

### 域名规则

域名规则写成 `domain:<host>`、`WebFetch(domain:<host>)` 或带 `domain` 字段的设置规则对象。主机名会去掉首尾空白，校验 IPv6 方括号和端口，再去掉端口、转小写、去掉尾点并做 IDNA 转换。含 `://`、`/`、`?` 或 `#` 的输入会被拒绝。域名规则不支持通配符，任意位置的 `*` 都会产生 `invalid-domain`，例如 `*.example.com`。

| 决策 | 匹配条件 |
| --- | --- |
| Allow | 动作为 `network`，目标主机非空且全部等于规则主机 |
| Ask / Deny | `network` 任一主机命中，或 `execute` 任一主机命中或分析不完整 |

`read`、`write`、`mcp`、`other` 动作均不匹配。主机来自 `web_fetch` 参数，也可来自 shell 中 `curl` 等命令的等价操作。`domain:` Allow 只放行匹配的网络工具调用（如 `web_fetch`），Bash 中的 `curl` 仍按执行动作处理。

### 精确 argv 规则

`argv` 规则把授权收窄到**一条命令的完整 argv**：第一个元素是可执行文件，其余是参数。
它对应「总是允许这条精确命令」，既不按前缀匹配，也不支持通配：

```json
{ "argv": ["python3", "script.py"], "decision": "allow", "reason": "reviewed script" }
```

匹配规则：

- `allow` 只对单一简单命令生效。复合命令、重定向、命令替换与未闭合引号都无法借用其中一条命令的授权。
- 对于 `allow`，argv 按 shell 词法归一化后**逐项完全相等**才算命中。`python3 'script.py'` 与
  `python3 script.py` 相同；`python3 other.py`、`python3 script.py --verbose` 与
  `./python3 script.py` 都不命中。
- `ask` 和 `deny` 会检查每段命令、可识别的包装器及嵌套脚本，按命令名和完整参数序列匹配。例如，`cd src && python3 script.py` 会触发针对 `python3 script.py` 的询问。仅打印这条命令不会触发这项规则。
- argv 数组为空、含非字符串项或空字符串时产生 `invalid-entry-type`，按
  [规则诊断](#规则诊断)处置。

覆盖边界（重要）：

- `allow` 型 `argv` 规则**只能**覆盖明确的内联解释器脚本（例如
  `python3 -c 'print(1)'`）：用户批准的是这段字面代码。变量展开（例如
  `python3 $SCRIPT`）仍须询问，不能把词法相同误当作运行时行为相同。
- `allow` 型 `argv` 规则**不能**覆盖网络访问（`curl ...`）、危险命令（`rm -rf /`、
  `git push --force` 等）与不可信 shell 分析（解析失败、超限、未闭合引号）。这些情况
  仍然按询问或拒绝处理，写这样的规则没有效果。

兼容与回滚：`argv` 规则只写 `argv`/`decision`/`reason` 三个键。旧版本解析器不认识
`argv`，会把整条规则丢弃（fail-closed），不会误读成前缀规则；因此回滚到旧版本后，
这些命令会重新询问，而不是被放宽。旧格式规则（`tool`/`command`/`path` 等）的解析与
写回不受影响。

### 工作区边界键

三个键都写在 `permissions` 对象内。同一键的两种拼写同时存在时，camelCase 优先。值可用布尔值，或大小写不敏感的字符串 `"true"` / `"false"`。非法值产生 `invalid-boundary-value` 诊断，并按开启处理。仅 System、Managed、Enterprise 层的 strict schema 严格校验这六种拼写，其它层保留未知键。

| 键 | 开启后的行为 |
| --- | --- |
| `blockReadsOutsideWorkingDirectories` / `block_reads_outside_working_directories` | `read` 请求分析不完整或任一目标在工作区外时拒绝，包含 `/dev/null` 等中性路径。`execute` 请求分析不完整或任一读取路径在工作区外时也拒绝，执行请求的中性路径豁免 |
| `blockWritesOutsideWorkingDirectories` / `block_writes_outside_working_directories` | `write` 请求分析不完整或任一目标在工作区外时拒绝。`execute` 请求分析不完整或任一写入路径在工作区外时也拒绝，执行请求的中性路径豁免 |
| `denyInsteadOfPrompting` / `deny_instead_of_prompting` | 将所有「询问」改为「拒绝」，`approval_can_persist()` 返回 `false` |

读写边界同时命中时，拒绝消息以 `Permission denied: permissions.blockReadsOutsideWorkingDirectories and permissions.blockWritesOutsideWorkingDirectories are enabled and` 开头。这两项边界拒绝先于 `.git` / `.kiana` 写入确认、持久批准和会话批准。当前在 `bypass` 模式下仍然拒绝，是否保留该行为待产品确认。

`denyInsteadOfPrompting` 改写后的消息为 `Permission denied: permissions.denyInsteadOfPrompting converts prompts into denials (the request would have asked: {reason}).`。

### 匹配顺序

权限引擎按下面的顺序给出结论，先命中先返回：

| 顺序 | 检查 | 结论 |
| --- | --- | --- |
| 1 | 灾难性命令（`rm -rf /`、`mkfs`、`dd of=/dev/...`、fork bomb、把远程脚本通过管道交给 shell 等） | 拒绝；`bypass` 跳过 |
| 2 | `deny` 规则 | 拒绝 |
| 3 | shell 等价操作的 `deny` 规则（`cat`、`ls`、`curl`、重定向等） | 拒绝 |
| 4 | 工作区读写边界键 | 拒绝；当前在 `bypass` 下仍生效，待产品确认 |
| 4a | 只读门控 | 在 `read-only` 模式检查读、写、执行、网络及 MCP，门控拒绝优先于批准和 Allow。`Other` 保留匹配规则与审批的机会 |
| 5 | 写入受保护目录 `.git` / `.kiana` | 询问；`read-only` 与 `bypass` 不走此分支 |
| 6 | 「总是允许」生成的 `approved` 规则 | 允许 |
| 7 | 本会话的批准记录 | 允许 |
| 8 | `ask` 规则 | 询问 |
| 9 | shell 等价操作的 `ask` 规则 | 询问 |
| 10 | 命令分析不可信（未知语法、嵌套超过 50 段等） | 询问；`read-only` 与 `bypass` 不走此分支 |
| 11 | `allow` 规则 | 允许 |
| 12 | 模式默认 | 按模式表得出允许/询问/拒绝 |

得到结论后，若启用了 `denyInsteadOfPrompting`，所有「询问」都会改写为「拒绝」。

规则匹配的几个安全边界：

- `allow` 型命令规则只对单一简单命令生效。含 `;`、`|`、`&`、`>`、`<`、反引号、`$(`、换行或未闭合引号的命令不会被前缀放行。
- `allow` 型 `argv` 规则是唯一能覆盖「内联解释器脚本」拦截的 Allow 规则；变量展开、网络访问、危险命令与不可信 shell 分析仍然不可覆盖（见「精确 argv 规则」）。
- `ask` / `deny` 型命令规则会扫描复合命令的每一段，包括 `bash -c` 内层与命令替换，因此 `echo hi; rm -rf ~` 也会命中 `command:rm`。
- `allow` 型路径规则要求命令的所有写入路径都在前缀内，且分析完整；`ask` / `deny` 型路径规则会同时检查读取路径。
- `allow` 型命令规则不会因为相对路径或不可信目录里的同名程序而命中，例如 `./git status`、`sub/git status`、`/tmp/evil/git status` 都不匹配 `git status` 规则。
- 被 `sudo`、`env`、`timeout` 等包装的提权变体不会命中 `allow` 型前缀规则，但会命中 `ask` / `deny` 型规则。

### 规则诊断

诊断包含 `key_path`（配置键路径）、`raw`（原始输入，截断到 200 字符）、`code`（错误码）、`message`（说明）、`severity`（`Warning` 或 `Error`）和 `disposition`（`accepted`、`downgraded-to-tool-wide`、`downgraded-to-global` 或 `dropped`）。

解析失败的 Allow 文本规则会丢弃（`dropped`，通常为 `Warning`）。可恢复的 Ask / Deny 解析失败时保留原决策。能确定工具时收紧到整个工具（`downgraded-to-tool-wide`），无法确定工具时收紧到 `tool("*")`（`downgraded-to-global`）。收紧一般记作 `Error`，`unknown-tool-content` 记作 `Warning`。保留的非法路径 glob 可按动作收紧，动作列表本身无效的 `glob:` 文本会丢弃。配置中的恢复遵循 fail-closed 策略，保留可恢复的限制。

| 诊断 code | 原因 |
| --- | --- |
| `approved-not-creatable` | 尝试用文本创建审批规则 |
| `home-unavailable` | 无可用主目录编译 glob |
| `invalid-boundary-value` | 边界键取值无效 |
| `invalid-domain` | 域名无效 |
| `invalid-entry-type` | 规则条目或字段形状无效 |
| `invalid-glob` | glob 模式或其动作配置无效 |
| `invalid-rule-decision` | 规则决策缺失、无效或与所在数组冲突 |
| `unbalanced-bracket` | 工具名或括号不完整 |
| `unknown-tool-content` | 工具不支持括号内的内容 |
| `workspace-root-unavailable` | 无可用工作区根编译 glob |

`Display` 格式为 `{key_path}: {message}`。`summary()` 格式为 `{key_path}: {code}: {message}`，`key_path` 为空时省略路径前缀。

- CLI 规则出现 `Error` 诊断或 glob 编译失败时，打印形如 `Invalid --allow rule "...": ...` 的错误，诊断用 `summary()` 格式，多条用 `; ` 连接。规则被丢弃且只有 `Warning` 时，CLI 仍会报 `Invalid --allow rule "..."`，消息没有诊断摘要。`--print` 下退出码为 1，例如 `--deny 'Bash(git *'` 报 `unbalanced-bracket`。
- 会话运行期按 `summary()` 格式记录诊断，键路径形如 `permissions.deny.3`。
- Agent 的 `/permissions report` 展示当前模式、工作区、已加载的规则、会话批准数和沙箱状态。被丢弃的规则请查会话初始化诊断。

API 可通过 `PermissionEngine::rule_diagnostics()` 读取[规则诊断](../../../crates/kiana-session/src/agent_session/setup.rs)。`kiana doctor` 尚未直接列出逐条规则诊断。

## 配置与持久化

### 文件位置

| 作用域 | 路径 | 是否受项目信任限制 |
| --- | --- | --- |
| 用户（全局） | `<agentDir>/settings.json`，默认 `~/.kiana/agent/settings.json` | 否 |
| 项目 | `<cwd>/.kiana/settings.json` | 是 |
| 项目本地 | `<cwd>/.kiana/settings.local.json` | 是 |
| 系统 / 管理员 | `/etc/kiana/settings.json`、`/etc/kiana/managed-settings.json`、`/etc/kiana/enterprise-settings.json` | 否；作为策略层 |

`<agentDir>` 可用 `KIANA_CODING_AGENT_DIR` 覆盖。Windows 上系统策略目录是 `%ProgramData%\kiana`。

`settings.local.json` 会作为 `local` 配置层参与 `permissions` 与 hooks 等分层合并，但类型化的 `Settings` 键（例如主题、模型默认值）不从该文件读取；这些键请写进 `settings.json`。项目未受信任时，项目与本地两层都会被跳过。

### 分层与合并

配置层从低到高为：`Builtin` → `System` → `Managed` → `Enterprise` → `User` → `Project` → `Local` → `CliFlag` → `Session`。

- `permissions` 下的 `rules`、`allow`、`deny`、`ask`、`addDirs`、`workspaceRoots`、`additionalDirectories` 跨层取并集并去重。
- `mode` 由更高层覆盖：`local` 覆盖 `project`，`project` 覆盖 `user`，命令行覆盖所有文件层。
- 显式 `null` 不覆盖低层配置（例如 `{"mode": null}` 不会关掉项目里的 `read-only`）。
- 单条规则的格式或 `decision` 有误时，按[规则诊断](#规则诊断)中的策略报告和处置。

### 管理员策略

系统/管理员层（`/etc/kiana/...`）可以强制以下键；它们也可以写在 `permissions` 内，camelCase 与 snake_case 两种拼写都接受：

| 键 | 作用 |
| --- | --- |
| `disableBypassPermissionsMode` | 禁止进入 `bypass`；settings、`--permission-mode` 与运行期切换都会被降级为 `default` |
| `allowManagedPermissionRulesOnly` | `allow` / `ask` 规则只采信管理员层；其它层的 `deny` 仍然合并 |
| `allowedMcpServers` / `deniedMcpServers` | 在连接和工具调用时过滤 MCP 服务器，拒绝规则优先。 [MCP 管理员策略](mcp.md#管理员策略) |

### settings、环境变量与命令行的优先级

1. 命令行 `--permission-mode` / `--allow` / `--deny` / `--ask` / `--add-dir`。
2. settings 中的有效 `permissions` 配置。
3. 环境变量 `KIANA_PERMISSIONS` / `KIANA_PERMISSION_MODE`。

环境变量只在 settings 没有有效 `permissions` 配置时作为回退：

| 变量 | 取值 | 说明 |
| --- | --- | --- |
| `KIANA_PERMISSIONS` | `read-only` / `workspace` / `default` / `accept-edits` / `bypass` / `off` | 主变量；空值按未设置处理 |
| `KIANA_PERMISSION_MODE` | 同上 | 别名；两个都设置时按顺序先命中的非空值优先 |

未知值按 `default` 处理；`off`、`disabled`、`none`、`false`、`0` 表示关闭权限检查。这两个变量未出现在 `kiana --help` 的 Environment Variables 段，但由权限层直接读取。

settings 的 `permissions.mode` 与 `permissions.defaultMode` 同时存在时，`mode` 优先。未知的模式值同样按 `default` 处理。

如果配置把权限层显式设为 `off`，必须给 `--permission-mode` 才能重新创建权限引擎。`--allow` / `--deny` / `--ask` / `--add-dir` 单独使用时保留关闭状态。

## 项目信任

项目信任决定是否加载项目本地资源。需要触发信任判断的项目资源是 `<cwd>/.kiana` 下的 `settings.json`、`mcp.json`、`extensions`、`skills`、`prompts`、`themes`、`SYSTEM.md`、`APPEND_SYSTEM.md`，以及 cwd 或祖先目录中的 `.agents/skills`（`$HOME/.agents/skills` 除外）。Kiana 自己建在 `$HOME/.kiana/memory` 的个人记忆不算项目资源，在主目录里打开不会因此询问。`settings.local.json` 本身不在触发列表中，但项目一旦需要信任，它也会随项目层一起被加载或跳过。

| 入口 | 行为 |
| --- | --- |
| `--approve` / `-a` | 本次运行信任项目本地文件；不写 `trust.json` |
| `--no-approve` / `-na` | 本次运行忽略项目本地文件 |
| `defaultProjectTrust` setting | `ask`（默认）/ `always` / `never`，在没有其它决定时生效 |

在本地 Agent 会话中可用 `/trust` 更改信任范围并重载项目资源。普通交互启动时，Kiana 的项目信任选择器可保存决定到 `trust.json`；`--approve` 和 `--no-approve` 只覆盖本次运行。`defaultProjectTrust` 可设定未保存决定时的默认策略。

没有 UI 且需要询问时按不信任处理（`false`）。项目里没有需要信任的资源时，项目会被视为受信任，不会弹选择器。

项目未受信任时：

- 项目与项目本地的 `permissions` 配置不加载，仓库不能通过 `settings.json` 给自己授予 `bypass` 或放行规则。
- 其他宿主若尝试保存项目或项目本地授权，写入会被拒绝。默认终端只提供适用的会话选项。

## 常见规则示例

| 目标 | 配置 |
| --- | --- |
| 在只读模式下将 Bash 的允许前缀限定为 `git status` | `{"permissions":{"mode":"read-only"},"planning":{"readOnlyShell":{"allow":["git status"]}}}` |
| 默认询问，但完全禁止 `rm` | `--permission-mode default --deny "command:rm"` |
| 允许读，禁止读取 `~/.ssh` | `{"permissions": {"mode": "default", "deny": ["path:~/.ssh"]}}` |
| 接受工作区内编辑，并额外允许 `../shared` | `{"permissions": {"mode": "accept-edits", "addDirs": ["../shared"]}}` |
| 只允许一个 MCP server 免询问 | `{"permissions": {"mode": "default", "allow": ["tool:mcp__docs__*"]}}` |
| 只放行 `git status` 精确命令 | `--permission-mode default --allow 'Bash(git status)'` |
| 只放行一条审查过的命令，其它同程序调用仍询问 | `{"permissions": {"mode": "default", "rules": [{"argv": ["python3", "script.py"], "decision": "allow"}]}}` |
| 禁止 MCP 工具，但保留内建工具 | `--deny "tool:mcp__*"` |
| 放行 `web_fetch` 访问 `docs.example.com` | `--allow 'domain:docs.example.com'` |
| 把共享目录加入只读会话的读取范围 | `--permission-mode read-only --add-dir /path/to/shared` |
| 拒绝读取工作区外的路径 | `{"permissions": {"blockReadsOutsideWorkingDirectories": true}}` |

## 限制与排查

- **默认启用**：没有 `permissions`、权限 flag 或环境变量时使用 `workspace` 模式，并安装 `workspace-write` 沙箱；工作区外与不可分析的调用会询问（无 UI 时拒绝）。只有显式 `mode: "off"` / `KIANA_PERMISSIONS=off` 才关闭权限层。
- **`read-only` 优先执行类别门控**。门控对读取、写入、执行、网络和 MCP 的拒绝先于 `allow` 和已有批准。内建 Bash 的允许前缀由 `planning.readOnlyShell.allow` 配置。只有 `Other` 类工具可借助规则或已有批准覆盖默认只读拒绝。 [计划模式与只读命令](#计划模式与只读命令)
- **`bypass` 下的拒绝**：显式 `deny` 规则仍然生效。当前读写边界键在 `bypass` 下仍会拒绝，是否保留该行为待产品确认。`disableBypassPermissionsMode` 为真时，`bypass` 会被降级为 `default`。
- **非交互模式默认不自动批准**：`--print`、`--mode json` 没有审批通道时，「询问」一律转为拒绝。拒绝时模型收到的说明会列出操作摘要与原因、要求不要重试同一条调用，并给出可照抄的 `--allow` 参数；`curl` 等网络命令、显式 Ask 规则或非简单命令只靠 `--allow` 放行不了时，说明会指向 `--yes` 或交互审批。可以显式加 `--yes` / `-y` 把这种 `Ask` 当作 Allow once（每次都有 `permission_decided` 审计事件），或用 `--allow` / `--permission-mode` 预先放行。`--yes` 不是 bypass，`Deny` 仍然优先；RPC 有自己的审批通道，不受影响。
- **无人值守不提供 `AskUserQuestion`**：`--print`、`--mode json` 运行会把它从工具表、工具定义和 active 工具列表移除；系统提示会说明本次非交互、信息不全时按最合理默认继续，并在最终回复末尾用 `我替你决定了什么` 小节逐条列出（决定/默认、影响、用户若不同意怎么改），删数据、花钱、不可逆等危险操作不得自行执行。有交互 UI 或 ACP 时照常提供；旧版 RPC 客户端须先[协商普通问答](../11-extensions-and-sdk.md#rpc-普通问答)。
- **「总是允许」有边界**：`.git` / `.kiana` 写入、`destructiveHint` / `openWorldHint` 的 MCP 工具只能逐次批准；`Project` / `Local` 作用域要求项目受信任。
- **动态展开按不可静态判定处理**：`$VAR` / `${VAR}` / `$(...)` / 反引号、`xargs` / `eval` / `exec`，以及命令位置上的解释器脚本（`python3 script.py`、`bash run.sh`、`node -e '…'`、`find -exec`）会让 `analysis_incomplete` 为真：Allow 规则（含「总是允许」）不能放行，只能询问或拒绝。这是保守判定，真正的隔离仍由沙箱负责。
- **IDE Space 中的不可静态判定命令**：在 IDE Host 调用 `confine_tools_to_root` 绑定的 Space 内，cwd 仍在项目内且 `analysis_incomplete` 的 shell 命令不再被 Space 层一律硬拒。本机沙箱可用时在仅限 Space 根可写的项目沙箱里执行（普通 Ask 自动转为沙箱内放行，显式 Ask 规则与 `.git`/`.kiana` 保护写仍会询问，Deny 保持拒绝）；沙箱不可用时转为只允许「允许一次」的高风险审批（`--yes` 不自动放行，也不能持久化记住）。只读模式、`Deny` 规则、`denyInsteadOfPrompting` 拒绝这类命令时会在原因后追加策略说明与处理方法。终端版 CLI 不调用 `confine_tools_to_root`，权限规则不变。
- **解释器只在命令位置识别**：分析先按 `;` / `|` / `&&` 与换行切段，再剥掉 `sudo` / `env` / `xargs` 等包装器，因此参数位置的同名词（`git commit -m "fix python script"`、`grep -rn node src/`）与引号内的词不会触发；`python3 -m pytest` 的 `-m` 会加载可执行模块，仍按不可分析处理。`python3 script.py`、`bash run.sh`、`cat f | python3 -` 这类在命令位置执行脚本的命令仍按不可分析处理。
- **精确 argv 规则**可写入设置，也可由 SDK 通过 `PermissionRule::exact_argv_for` 生成。默认终端的会话批准不会自动生成持久规则。
- **持久授权的作用范围**可能大于一次调用。保存前核对具体工具、命令和匹配条件。其他宿主写入项目授权后也可能需要重新确认先前的会话操作。
- **手工编辑不会热加载**：`settings.local.json` 的修改需要新会话或重启；运行期通过审批写入的规则会立即加入当前引擎。
- **损坏的本地文件会被跳过**：`settings.local.json` 解析失败时该层不生效，其中的 `deny` 规则可能暂时失效；写回路径会报错且不会覆盖坏文件。
- **并发审批不去重**：同时发起的两个相同调用会各自询问一次。
- **CLI 规则不持久化**：`--allow` / `--deny` / `--ask` / `--add-dir` 只影响当前进程。
- **路径 glob 的根**。Kiana 的 `/` 和 `./` 都指向工作区根，主机绝对路径用 `//`。Claude Code 的 `/` 指向 settings 来源根，迁移时要核对规则依赖的根。
- **域名规则使用完整主机名**。域名不支持通配符，`*.example.com` 会产生 `invalid-domain`。
- **Bash 括号语法区分精确和前缀**。`Bash(git status)` 是精确命令，需要前缀时用 `Bash(git status:*)`。
- **其他入口**　Work 项目会话和打印模式的 `/permissions` 保留只读报告。可以运行 `kiana -p '/permissions'` 或使用 JSON 输出。编辑规则请使用 `kiana config` 或直接修改设置文件。项目和本地配置仅在项目受信任时加载。
- **`apply_patch` 的权限分类**：与 `edit`/`write` 同为「写」，`workspace` / `accept-edits` 对工作区内目标自动放行；目标路径来自补丁解析，客户端自报的路径会被忽略。
- **MCP 服务器过滤**。`permissions.enabledMcpjsonServers` 和 `disabledMcpjsonServers` 管理共享项目服务器的批准。`allowedMcpServers` 和 `deniedMcpServers` 限制可连接和调用的服务器。 [MCP 项目服务器批准](mcp.md#项目服务器批准) · [MCP 管理员策略](mcp.md#管理员策略)

排查建议：

1. 用 `kiana --help` 确认启动参数拼写，包括 `--permission-mode`、`--allow`、`--deny`、`--ask`、`--add-dir`、`--approve`、`--no-approve`。
2. 检查 `settings.json` 里是否有合法的 `permissions` 对象。JSON 错误会让该层被跳过，单条规则的 `decision` 有误时查看[规则诊断](#规则诊断)。
3. 确认项目是否受信任：未受信任时项目与本地配置完全不加载。
4. 被拒绝或无法执行时先看模型收到的说明来区分来源：
   - `Permission denied by rule...`：命中了拒绝规则（`Deny`），不会弹出审批卡。
   - `Permission denied by the user.` 或 `Permission denied by the user: 理由`：用户在审批卡上显式选了拒绝，可以带拒绝理由。
   - `Permission prompt could not be shown...`：审批界面没能显示或没能给出有效审批决定（例如卡片无法与当前工具调用对应、界面关闭或超时）。模型会被告知这不是用户拒绝。
   - `Permission required for this action:` / `This run is non-interactive: no one can approve this action.`（print/json 无人值守）：非交互运行遇到 `Ask`，没人能批准。说明里有 `Reason:`、不要重试的提示、跳过并写进最终回复的要求，以及可照抄的 `--allow` 参数；规则本身不够时指向 `--yes`。`permission_denied` 事件的 `reason` 仍以 `No interactive UI is available to approve this action.` 结尾。这也不是用户拒绝。
   - `No interactive UI is available to approve this action.`：当前运行根本没有交互式界面（例如无审批通道的 print/RPC headless）。这也不是用户拒绝。
   - `Permission check was cancelled...`：审批在作出决定前被取消（例如用户按 `Esc` 关闭审批框、会话中止）。模型同样会被告知这不是用户拒绝。
   - `Project is not trusted...`：写回项目作用域时项目未受信任。
5. 权限放行后仍失败时，检查 [沙箱与执行隔离](sandbox.md) 的策略与错误码；两层是独立检查。

## 相关页面

- [沙箱与执行隔离](sandbox.md)
- [设置（settings）](settings.md)
- [CLI 参考](cli.md)
- [导入其他工具的配置](cli.md#kiana-import)：`kiana import` 可导入 Claude 的权限规则与权限模式。
- [内置工具](tools.md)
- [MCP 服务器](mcp.md)
- [交互模式（TUI）](interactive-mode.md)
- [故障排查](troubleshooting.md)
