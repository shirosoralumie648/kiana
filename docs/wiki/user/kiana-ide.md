# Kiana IDE

Kiana IDE 内置 Agent、Work、项目审批和 Git 差异审查。已有 VS Code 的用户也可以继续使用[集成终端扩展](ide.md)。版本升级、包管理器与数据兼容策略见[发布与数据兼容说明](../13-release-and-compatibility.md)。

## 安装和第一次使用

Kiana IDE 是一个独立的桌面编辑器，不是 VS Code 扩展（VS Code 扩展见[扩展文档](ide.md)），安装包里自带 CLI 与 Host，不会替换系统上已有的 kiana 命令。Kiana IDE 与终端 CLI 的安装方式不同，下载和本地打开离线引导说明见[下载引导页](../../download.html)（文件 `docs/download.html`，需先保存到本地再双击用浏览器打开：在 GitHub 网页点链接只看得到源码；仓库未开 GitHub Pages，Raw 地址 `https://raw.githubusercontent.com/shirosoralumie648/kiana/dev/docs/download.html` 也因 `text/plain` 与 `nosniff` 响应头只显示纯文本源码。请在 Raw 页按 `Ctrl+S`（macOS `Cmd+S`）另存为 `kiana-download.html` 后本地双击，或用仓库主页 `Code → Download ZIP` 下载解压后打开）。

截至当前最新正式版 `v0.1.0`，Release 附件里只有 CLI 压缩包、VSIX、安装脚本和 SBOM，**没有附带 Kiana IDE 安装包**（历史 `v0.1.0` 附件不会补发）。获取 Kiana IDE 有三条途径：

### 方式一：从 Release 下载（仅当该版本的发布页附带了 IDE 时）

打开发布工作流实际公开产出的最新正式版页面 [Releases](https://github.com/shirosoralumie648/kiana/releases/latest)。若该版本附件里有 `kiana-ide-<版本>-<平台>`（例如 `kiana-ide-0.2.0-linux-x86_64.deb`，其中 `<版本>` 不带 `v`）以及同名 `.sha256`，下载适合你机器平台的文件和对应 `.sha256`。正式 Release 的发布流水线（`release.yml` 的 `ide` 调用与 `verify` 打包）在生成发布清单前会下载 `kiana-ide-package-*` 构建产物并纳入校验。如果页面上找不到 `kiana-ide-` 开头的文件，说明该版本没有附带 IDE，请用方式二或方式三。

### 方式二：从分支构建的 Actions artifacts 下载（当前主要获取途径）

[Kiana IDE 构建工作流](https://github.com/shirosoralumie648/kiana/actions/workflows/ide.yml)（`ide.yml`）在 `dev`、`release/**` 分支推送、对应 Pull Request 以及被 `release.yml` 调用时运行。**注意：`ide.yml` 自身没有 `workflow_dispatch` 手动触发入口**；手动触发（带 `workflow_dispatch` 和 `publish` 输入项）的是发布工作流 `release.yml`，而 `release.yml` 的 `ide` 调用只在非候选空跑（`needs.prepare.outputs.candidate == ''`）时执行。另外，`ide.yml` 只在变更范围检测 `needs.changes.outputs.full == 'true'` 时构建安装包，相关代码改动后的 `dev` 构建通常会产出。

产物有两类，保留时间不同：

| 产物名 | 内容 | 保留期 |
| --- | --- | --- |
| `kiana-ide-package-<平台>` | 四个平台目录分别是 `linux-x86_64`、`macos-aarch64`、`macos-x86_64`、`windows-x86_64`；压缩包里是 `.deb` / `.dmg` / `.exe` 与同名 `.sha256` | 未单独指定 `retention-days`，走 GitHub 默认保留期（一般为 90 天；若仓库/组织管理员改过仓库级默认保留期设置，以设置值为准）。精确到期时间以下方命令输出的「到期」字段 `expires_at` 为准 |
| `kiana-ide-ui-<平台>` | `ide/test-results/*.png` 界面测试截图（真实 IDE 界面截图，本页不伪造截图） | 工作流设了 `retention-days: 7`，只保留 **7 天** |

GitHub 规定下载 Actions artifacts 必须登录 GitHub 账号（匿名浏览器直接下载会跳到登录页），已过期（`expired` 为 `true`）的产物也不能下载。用 GitHub CLI 查询当前所有未过期的 IDE 安装包产物及其到期时间（只读命令；用仓库级 `actions/artifacts` 端点加 `--paginate` 拉取全部分页，再按产物名前缀筛选，避免其他 CI/PR 工作流最近产生大量 artifact 把没过期的 IDE 安装包挤出前面几页而误判为没有构建）：

```bash
gh api --paginate 'repos/shirosoralumie648/kiana/actions/artifacts?per_page=100' --jq '.artifacts[] | select((.name | startswith("kiana-ide-package-")) and (.expired | not)) | "\(.name)\t到期 \(.expires_at)\t分支 \(.workflow_run.head_branch)\t提交 \(.workflow_run.head_sha[0:8])\thttps://github.com/shirosoralumie648/kiana/actions/runs/\(.workflow_run.id)"'
```

`ide.yml` 里安装包上传步骤在 `package` 任务中，受 `needs.changes.outputs.full == 'true'` 门控（见上段），所以并不是每次 `dev` 推送都会生成新的 `kiana-ide-package-*`；而 `kiana-ide-ui-*` 截图上传步骤写了 `if: always()`，即使某些构建/测试步骤未产出安装包也可能上传截图。GitHub REST API 只提供仓库级 artifacts 列表接口和单次运行（run）级 artifacts 列表接口，没有按工作流文件直接列产物的接口。上面命令用的是受支持的仓库级 `actions/artifacts` 接口（按创建时间倒序），带 `--paginate`（未加 `--slurp`），`gh api` 会对每一页 JSON 分别执行 `--jq` 过滤再合并打印行，因此分页不会漏掉第 2 页以后的未过期安装包；每行末尾同时打印 `workflow_run` 里的分支名、前 8 位提交 SHA 和 run ID，方便你确认是哪次构建（比如找 `dev` 分支、对应提交或某次 PR 构建的产物）。如果只想查某一次运行的产物（例如已知 run ID 的那次 `ide.yml` 构建），可以直接查该 run 的 artifacts 端点（也可用 `actions/workflows/ide.yml/runs` 先查 `ide.yml` 的运行列表拿 run ID）：

```bash
gh api --paginate 'repos/shirosoralumie648/kiana/actions/runs/{run_id}/artifacts?per_page=100' --jq '.artifacts[] | select(.expired | not) | "\(.name)\t到期 \(.expires_at)"'
```

若上面两条命令输出为空（第二条请先把 `{run_id}` 换成数字 run ID），说明默认保留期（通常 90 天，以 `expires_at` 为准）内没有未过期的 `kiana-ide-package-*` 产物，请打开上方工作流链接查看最近一次全量构建是否成功，或改用方式一、方式三。

上面每行最后一个斜杠后面那串数字就是 `run_id`（它旁边的 `到期` 时间就是保留期截止点，超过这个时间 GitHub 会自动清理）。也可以在浏览器打开那行 URL 对应的 Actions 运行页面，登录后拉到页面最下方 **Artifacts** 区域点击 `kiana-ide-package-<平台>` 下载。用命令下载则把 `{run_id}` 换成这串数字、`{平台}` 换成上表的平台名（不要保留花括号）：

```bash
gh run download {run_id} -R shirosoralumie648/kiana -n kiana-ide-package-{平台}
```

下载得到的文件本身是一个 zip，先用 `unzip` 接上该 zip 文件名解压（macOS/Linux）或用 PowerShell `Expand-Archive`（Windows）解压，取出里面的 `.deb` / `.dmg` / `.exe` 与 `.sha256`，放到同一个空目录后再执行下面的校验和安装步骤。若仓库未登录或找不到未过期产物，请用方式三自行构建，或向维护者询问最新可下载的运行记录。

### 方式三：自行从源码构建

按 [ide/README.md](../../../ide/README.md) 的说明在本机准备 Rust、Node 和打包工具后直接构建出 `.deb` / `.dmg` / `.exe`，不依赖 Actions 产物的保留期。

| 平台 | 安装包后缀 | 核对后安装 |
| --- | --- | --- |
| Ubuntu 22.04 或兼容的 x86-64 Debian 系统 | `linux-x86_64.deb` | 运行 `sha256sum --check *.deb.sha256` 后执行 `sudo apt install ./kiana-ide-*-linux-x86_64.deb`，在项目里运行 `kiana-ide .` |
| Apple Silicon | `macos-aarch64.dmg` | 运行 `shasum -a 256 -c *.dmg.sha256`，打开磁盘映像，将 Kiana IDE 拖入“应用程序” |
| Intel Mac | `macos-x86_64.dmg` | 使用同样的 macOS 校验和安装步骤 |
| Windows x64 | `windows-x86_64.exe` | 用下方 PowerShell 命令比较摘要后，运行安装程序，在开始菜单打开 Kiana IDE |

```powershell
$package = Get-Item .\kiana-ide-*-windows-x86_64.exe
$expected = (Get-Content ($package.FullName + '.sha256') -Raw).Split(' ')[0]
if ((Get-FileHash -Algorithm SHA256 $package.FullName).Hash -ne $expected) { throw 'SHA256 mismatch' }
```

先核对仓库、提交和校验结果。当前 Windows 包尚无发布者签名，macOS 包仅有本地临时签名，尚未完成 Developer ID 签名和公证。系统可能阻止安装。请遵循组织的软件安装策略，不要关闭系统安全功能。正式发布还会把安装包和校验文件纳入 `SHA256SUMS` 与发布清单。

打开本机项目，仅在确认所有项目来源可信后授予工作区信任。受限模式不会启动项目 Host。

默认使用 Open VSX 获取编辑器扩展，关闭编辑器遥测、崩溃上报和自动更新。模型服务和账号连接由 Kiana 自己的[个人设置](models-and-providers.md)管理。安装包自带 CLI 与 Host，不会替换系统上已有的 `kiana` 命令。

## 在项目里用 Agent

右侧选择 **Agent**。看不到面板可按 `Ctrl+Shift+P`，输入 `Kiana`，选择“打开对话”。按 Enter 发送，Shift + Enter 换行。处理过程中可以停止当前轮次。

输入框支持引用文件和代码、贴图片、在会话内切换模型，以及在执行中追加要求：

- 输入 `@` 弹出候选（当前文件、文件、文件夹、符号、诊断、Git 改动、历史），`↑`/`↓` 选择、`Enter` 或 `Tab` 插入、`Esc` 关闭。选中的候选显示为输入框上方的标签，可点 `×` 逐个移除。
- 在编辑器里选中代码后按 `Ctrl+Alt+K`（macOS `Cmd+Alt+K`）或右键“添加选中代码到对话”，加入带行号的代码引用标签；发送时把选中的行展开在消息后面。一条消息最多 32 个引用、引用代码合计 32 KiB（单段选区 32 KiB），超出时提示「待发引用已满，请先发送或移除部分引用。」或「本条消息最多附带 32 KiB 代码。」。只能引用项目内的普通文件；选中非本地工作区编辑器里的内容时会提示只能引用本地工作区内的文件。
- 图片可以粘贴或拖进输入框，显示缩略图，发送时作为图片附件（PNG/JPEG/WebP/GIF，单张最大约 4.5 MiB，一条消息最多 8 张）。当前模型不支持看图时，加入图片会提示；有可用的图片模型时提示可以点「换一个能看图的模型」，没有可用的图片模型时提示先在设置中配置支持图片的模型。
- 输入框下方显示“本次带入：…，约 N token”，随输入和标签变化。
- 输入框里的模型下拉只对当前会话生效，不弹窗、不改默认模型；任务执行中不能切换。
- 处理中按 Enter 直接插话（steer），`Ctrl+Enter` 加入排队。排队最多 16 条，可编辑、调整顺序、删除，当前轮次结束后自动发下一条；被停止或失败时暂停，确认后继续。排队消息记录入队时的模型和计划模式，两者变化后会暂停并提示「对话、模型或计划模式已改变。请取回消息，核对后再发送。」，改回原样并确认后才能继续。停止按钮独立放在输入框工具栏，发送按钮始终是“发送 ↑”，不再变成停止。
- 按 `↑`（光标在输入框开头时）取回本对话最近发过的消息和排队消息，`↓` 往回走，越过后恢复原来打的草稿。
- 引用的路径命中 `.env`、`*.pem`、`*.key` 等敏感文件时，第一次 Enter 会提示，再按一次 Enter 才发送。

首次使用打开 **设置 → 配置上游**。填写唯一 ID、显示名称、接口地址和协议。选择环境变量时只填写变量名，确认启动 IDE 的进程能读取它。直接填写 API 密钥会由本机 Host 保存到个人 `models.json`。只有无认证的接口才选“无需认证”。

1. 点击“保存上游”。后续在列表里选中该项即可编辑。更换接口地址需要重新指定认证方式。
2. 点击“拉取模型”，也可选“手动添加模型”输入模型 ID。按需调整该模型的协议、上下文长度、输出上限和推理能力。
3. 点击“保存并设为默认”，再点“完成”即可发第一条消息。仅想修改参数时可点“保存参数”。已启用模型的思考强度可以在“设置”中调整。

个人模型与权限设置可供同一账号的其他项目使用。其他已打开的 Host 如需立即读取新配置，请在该项目空闲时点“重连 Host”。

打开多根工作区后，在右侧 **当前项目** 选择本机文件夹。首次切入时启动对应 Host，切走后保留运行中的任务、对话、草稿、审批、改动和撤销记录。项目列表提示待审批数量。切换前后请核对项目名，处理编辑器里的改动时应选中对应项目。Work 使用同一位个人管家。

## 多个对话、历史和标签

- 顶部“新对话”按钮或 `Ctrl+Alt+N`（macOS 为 `Cmd+Alt+N`）新建空白对话，当前任务在跑时也可以；命令面板的“Kiana: 新对话”效果相同。新对话不会带入上一条对话的消息。
- 打开的对话显示在顶部标签栏，点击标签切换，点 `×` 关闭。切换对话时，消息、草稿、审批、待审改动和上下文用量分别保留在各自对话里。重启编辑器后会恢复上次打开的标签和活动对话。
- 同一对话正在终端或其他窗口打开时，切换会提示并保持当前对话不变。
- 点“历史”打开历史对话列表：可按标题或编号搜索，重命名、归档或删除。已归档的对话默认隐藏，勾选“显示已归档”后可查看和取消归档。标题默认取首条用户消息（最多 40 字），重命名后以手动名称为准。删除只移除历史列表记录，不删除 Host 保存的会话文件。列表一次显示 100 条，可点“显示更多”继续加载。
- 用户消息和助手回复旁的“从这里分支”可从该条消息新建对话，原对话保持不变。
- Agent 上下文用量达到 80% 时显示提示条，可点“压缩”或“带摘要开新对话”。带摘要开新对话会把最近对话的简短摘要放进新对话的输入框，确认后再发送。

当前限制：Host 的本地控制接口尚未放行并实现旧版会话方法（`new_session`、`switch_session`、`fork`、`set_session_name`、`get_session_stats`）。在真实 Host 上新建、切换、分支、重命名或压缩可能提示无法执行；扩展侧的多对话状态、界面和脚本化 Host 测试已经完成。拖到编辑器区域放大查看、终端会话与 IDE 列表的完整双向续聊尚未完成；跨设备同步不在本次范围。

可以先让 Agent 做一个小改动，例如在 README 中补上测试命令。回合结束后，右侧改动审查会列出相对于轮前文件状态的差异。命令、补丁、笔记本和子代理的写入也会进入列表。原有 Git 改动另行列出。标为“可能是其他程序改的”的文件需要你判断来源，确认后才能还原。

| 操作 | 效果 |
| --- | --- |
| 审批卡的“允许一次”或“拒绝” | 在操作执行前决定是否放行 |
| “接受文件”或“全部接受” | 标记为已审查，默认不暂存。“接受时暂存”设置适用于来源已核对且轮前干净的 Git 文件 |
| “拒绝文件”或“全部拒绝” | 按本轮开始时的字节恢复。未保存的缓冲区和轮后发生冲突的文件会保留 |
| “拒绝此处” | 回退一处文本改动。只有这段内容及其上下文在当前文件中可唯一定位时才执行，其他位置的编辑会保留 |
| “撤销上次还原” | 撤销最近一次文件还原，期间又有编辑时拒绝覆盖 |
| “写意见”和“发送审查意见” | 在若干文件或行旁记录意见，再汇总为一条 Agent 消息 |

### 影响范围无法静态确认的 shell 命令

在 IDE 的已授权项目（Space）里，`python3 -m pytest`、`node index.js`、`python3 main.py`、`source .venv/bin/activate && pytest` 这类静态分析无法确定读写范围的命令不再被直接静默拒绝：

- **本机沙箱可用时**：命令会在仅限当前项目根目录可写的项目沙箱中执行（不继承 `addDirs` 等额外可写目录，`.git` / `.kiana` 与凭据路径仍受保护），普通权限模式下无需先弹窗审批。若权限策略本身禁止放行（只读模式、匹配的 `Deny` 规则、`denyInsteadOfPrompting`），仍按策略拒绝，并在对话中说明是策略不允许及如何处理。
- **本机沙箱不可用时**：弹出高风险审批卡，顶部写明“无法确认会影响哪些文件”，展示完整命令和工作目录，只提供“允许一次”和“拒绝”，不提供“以后都允许”（即使选了也会被后端拒绝）。审批超时、拒绝或没有可用审批通道时会拒绝执行并说明原因；显式 `bypass` 模式仍按 `bypass` 放行。
- **对话可见性**：被拒绝的工具步骤在对话里默认展开，标题标为“已拒绝（策略或权限未放行）”，正文保留具体拒绝原因和建议操作。

编辑器状态栏显示当前审查位置。使用命令面板中的“Kiana 打开改动审查菜单”即可用键盘切换文件和处理审查。回合结束时保持编辑焦点，打开文件或差异由你操作。选择指定轮次查看该轮快照，选择“全部轮次”查看同一文件的合计。删除的文件可打开历史快照，二进制内容提供前 4 KiB 的十六进制预览。相同字节的唯一新增和删除会提示可能的重命名。

审查也适用于非 Git 项目。Git 项目覆盖已跟踪和未忽略的文件。Host 暂存最近五轮的快照，关闭 Host 后这些审查快照会失效。快照覆盖不足时，列表会说明原因并停用该轮还原。大文件可能只有摘要，目录、符号链接和特殊文件没有内容快照。

### 按轮回退

点击 Agent 用户消息旁的“回到这里”，或从命令面板运行“Kiana 按轮回退 Agent”。先预览涉及的文件和会保留的文件，再选择只回退对话、只回退代码或两者一起。没有代码检查点的轮次只提供对话回退。命令面板的“Kiana 恢复回退前的 Agent 状态”撤销最近一次按轮回退。之后的新对话、未保存编辑或已变化的文件可能使撤销失效。

## 查看和保存项目规则

命令面板的“Kiana: 查看项目规则”列出当前项目生效的规则：`AGENTS.md`、`CLAUDE.md`，没有 `paths` 的 `.kiana/rules`、`.claude/rules` 和 `<agentDir>/rules` 规则，以及带 `paths` 的按路径规则。每条显示来源文件（点开在编辑器里打开）、来源（项目 / 全局 / Claude）、开场加载还是按路径、`paths` 模式和文件字节数。规则文件发现时的诊断单独列出，带文件名和行号，点击可定位。列表可刷新。未受信任的项目只列出全局规则，并显示跳过项目规则的诊断。

“Kiana: 把这条要求存成规则”把当前对话最近一条用户要求（或编辑器里选中的文字）填进规则正文，确认或修改后填规则名和适用路径（逗号或换行分隔，留空就是开场加载），保存为 `.kiana/rules/<规则名>.md`。保存只在受信任的项目里可用，不会覆盖已有同名规则，规则名不能带路径分隔符或 `..`，`paths` 里的模式写错会指出位置并拒绝保存。保存成功后打开新规则文件并刷新列表。

## 使用项目的 Python 和 Node

受信任项目打开时，Kiana 会从当前目录逐级向上读到项目根目录，只读取声明文件得出“项目环境”，供 Agent 的 Bash 和 PowerShell、内置终端、语言服务以及 Host 启动的项目进程共用。运行 `pytest`、`python` 或 `pip` 时使用最近的 `.venv`；运行 `node`、`npm` 或 `npx` 时，`.nvmrc` 可指定版本，如 `18` 或 `v22.15.0`，`package.json` 的 `engines.node` 也会参与匹配。命令在哪个目录执行，就用那个目录向上找到的环境；仓库里多个子项目各自有 `.venv` 时互不干扰。`source .venv/bin/activate && pytest` 这类复合命令同样使用项目环境，审批按上一节的规则处理。

识别的声明包括：

- Python：`.venv`（带 `pyproject.toml` / `poetry.lock` / `uv.lock` 标记时标注 uv 或 Poetry 来源）、Conda `environment.yml` / `environment.yaml`、`.python-version`、`.tool-versions`、`mise.toml` / `.mise.toml`。
- Node：`.nvmrc`、`package.json` 的 `engines.node`、`.tool-versions`、`mise.toml` / `.mise.toml`。
- Rust、Go、Java：`rust-toolchain.toml` / `rust-toolchain`、`go.mod`、`.java-version`、`.sdkmanrc`、`pom.xml`、`build.gradle` / `build.gradle.kts`，以及 asdf / mise 配置。

只有一个明确结果时直接使用，状态栏显示当前运行时；点击状态栏或运行命令面板的“Kiana 查看和选择项目环境”可以查看详情。同一要求匹配到多个已安装版本时，会弹出一次选择并记住到项目的 `.kiana/project-environment.json`。声明的版本本机没有安装时会明确提示，相关命令不会悄悄改用系统版本。切换环境后，新启动的命令立即生效，已经在执行的命令不受影响。Agent 会收到当前项目环境的简短说明，减少自行猜测路径。

Kiana 只检查声明文件和 `.venv` 的标准布局，不执行项目里的脚本。发现 `.envrc` 时只显示提示和只读预览，不会自动执行或加载其中的变量；`.env` 的内容不会自动进入模型上下文、状态栏摘要或日志。未受信任的项目不会读取项目环境，也不会执行项目目录里的程序或改变环境。独立编辑器的普通终端仍使用编辑器自己的终端设置。

## 让终端处理同一项审批

- 点击“终端审批”，查看完整请求后按 `Y` 选中“允许一次”，再按 `Enter` 确认；按 `N` 拒绝。
- 在同一台 Linux 机器上，用相同个人档案在同一项目目录另开新版 `kiana --app agent`，输入 `/approvals`。按 `A` 选中允许一次，再按 `Enter` 确认；按 `D` 填写拒绝理由。旧版 CLI 可能看不到 IDE 审批。
- 两边同时查看时，先提交的有效决定生效。另一边会关闭已处理的请求。参数敏感或显示不完整时，终端不会提供放行选项。

## 切换到 Work

选择 **Work** 后，消息发给私人管家。Agent 的草稿和项目对话保留在原标签。本机管家使用自己的工作目录。将个人设置中的 `pm.location` 设为 `cloud` 或自托管地址后，面板读取账号管家的消息和工单。详细配置见[多台设备和手机访问](account-pm.md)。

可在 Work 面板处理设备选择、允许一次、拒绝和取消派工，确认前先核对项目、设备、权限与操作摘要。需要团队管理或更复杂的派工选项时，点击“打开 Work 终端”。普通 Work 面板发送沿用命令行的默认只读派工范围。Work 模式暂不支持引用、图片、插话和排队：添加引用或图片、`Ctrl+Enter` 排队都会被提示不支持。

## 恢复和限制

- 退出编辑器会停止本窗口的 Host。重开项目会恢复已写入项目日志的对话。进程中断前正在执行的工具不会由面板自动重发，请先核对文件与现有结果。
- 同一会话在另一个终端或编辑器窗口打开时，后打开者只读跟随并自动同步新内容；在终端输入 `/takeover` 接手后原窗口转为只读，正在执行的任务不中断。
- SSH、容器和虚拟工作区不会自动启动本机项目 Host。Linux 支持同项目的独立终端与 IDE 共同审批。
