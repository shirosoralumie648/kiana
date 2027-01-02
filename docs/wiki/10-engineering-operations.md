# 工程开发与运维

> **页面范围** 本页说明 Kiana 的开发工作流、配置与数据边界、外部接口、测试、构建和发布职责。本文记录仓库当前实现与 CI 自动化，不把规划中的能力作为已交付功能。
>
> **维护责任** 平台工程负责人协调本页。配置、会话、遥测和外部接口由下表对应的代码领域负责人维护。变更相关源目录、协议或工作流时，提交该变更的领域负责人应更新事实与命令。
>
> **最后核验** 2026-12-23 核对模型目录、Kiana IDE 和 Cloud 工作流。首版实际执行的检查见[首版发布记录](13-release-and-compatibility.md#首版发布记录)。

## 职责分区

代码目录是行为的权威来源。Wiki 解释职责和跨目录关系，遇到冲突时以实现、协议 schema 和 CI 定义为准。

| 代码目录 | 维护角色 | 负责内容 |
| --- | --- | --- |
| `crates/kiana-coding-agent/` | CLI 与产品入口负责人 | 参数解析、启动与模式分发、命令、安装和更新、会话创建、Agent 对话、Work 工作台及可选兼容桥接 |
| `crates/kiana-config/`、`crates/kiana-core/src/config.rs` | 配置与模型目录负责人 | 设置 schema、分层与迁移、provider/model 目录、认证配置、项目可信度与配置诊断 |
| `crates/kiana-session/`、`crates/kiana-session-core/` | 会话与工作流负责人 | `AgentSession`、会话运行时、工具调度接线、子 Agent、Work/PM、工作账本、会话文件、投影、恢复和导出 |
| `crates/kiana-agent-core/`、`crates/kiana-ai/` | Agent 与模型运行时负责人 | Agent 循环、消息和请求格式、provider 传输、用量、缓存、重试、结构化输出和模型调用策略 |
| `crates/kiana-tools/`、`crates/kiana-sandbox/`、`crates/kiana-policy/` | 工具安全负责人 | 内置工具、工具授权、执行策略、沙箱、审批和本地/远端执行适配器 |
| `crates/kiana-memory/` | 持久记忆负责人 | 用户和项目记忆、召回、抽取、脱敏、审计、迁移、审批和跨设备同步协议 |
| `crates/kiana-telemetry/` | 可观测性负责人 | 遥测契约、指标、trace context、隐私处理、OTLP 导出和关闭行为 |
| `crates/kiana-server/`、`crates/kiana-protocol/`、`crates/kiana-sdk/` | 协议与集成负责人 | RPC、headless JSONL、daemon/ACP、控制面协议、schema 和 SDK 兼容性 |
| `crates/kiana-mcp/`、`crates/kiana-lsp/`、`crates/kiana-env/`、`crates/kiana-host/` | 外部集成负责人 | MCP、LSP、远端执行 daemon、本地 HTTP/stdio/ACP 宿主及相关协议 |
| `crates/kiana-coding-agent/src/{agent_tui,app/work_tui,terminal_ui}/`、`crates/kiana-tui/`、`crates/kiana-selectors/`、`third_party/codex/`、`desktop/` | 交互界面与桌面接入负责人 | Kiana TUI 组件、交互循环、终端输入与渲染、固定版本的兼容客户端、VS Code 启动扩展 |
| `ide/`、`crates/kiana-desktop-core/` | Kiana IDE 维护者 | 固定编辑器源、Node-API 桥接、工作区 Host、安装包和原生窗口测试 |
| `cloud/` | 账号服务维护者 | Rust Worker、控制台、账号与设备、迁移、预览和部署 |
| `scripts/`、`.github/workflows/`、`sdks/` | 工程效率与发布负责人 | 架构门禁、生成检查、CI、安装、版本同步、发行包和 SDK 发行流程 |

这里的角色是按代码责任划分的维护职责，不代表当前已配置的 GitHub 用户或 CODEOWNERS 名单。实际审查人以 `.github/CODEOWNERS` 和仓库权限配置为准。

## 开发工作流

### 分支

| 分支 | 用途 | 怎么更新 | 检查 |
| --- | --- | --- | --- |
| `master` | 用户现在能下载到的版本，默认分支。访客看到的首页、issue 模板和定时任务都用它 | [发布功能版](13-release-and-compatibility.md#自动发布功能版)时自动前进到 `dev` 上检查全绿的提交，不强推 | 用 `dev` 上同一个提交的结果 |
| `release/v版本号` | 准备发布一个大版本 | 从 `master` 拉出，只修问题，见[发布大版本](13-release-and-compatibility.md#发布大版本)。功能版的同名分支由 CI 建和删 | 每次推送 |
| `dev` | 开发主线，跑过全部检查的改动 | [一批一批从 `next` 过来](#一批一批进-dev) | 每次推送，[只改文档时只跑文档检查](#只改文档时跑什么) |
| `next` | 攒改动用：编译过，还没测过 | PR [编过就自动合](#合进-next)，不等测试 | 只编译 |
| `batch/日期` | 从 `next` 切出来、准备进 `dev` 的一批 | 从 `next` 拉出，提 PR 到 `dev`，合完删掉 | PR 里跑全部检查 |
| `feat/…`、`fix/…`、`docs/…` | 一个任务一个分支 | 从 `next` 拉出，提 PR 到 `next`，合完删掉 | 只编译，新推送取消旧的 |

平时不用手动更新 `master`。大版本或自动发布出问题时才这样做：

```bash
git fetch origin
git push origin origin/dev:refs/heads/master
```

推送钩子会核对这个提交在 `dev` 上，而且 `gate-check`、`cloud` 和 `Kiana IDE` 都是绿的。它不再重查 `dev` 上已有提交的说明，也不要求在本机编译，这些进 `dev` 时都查过。提示提交不在 `dev` 上时，先确认刚才的 `git fetch` 成功了。有任务因为排不到机器被取消时也不算绿，先重跑那个任务。`master` 上的目录数据有变化时，会触发模型目录发布。

#### 合进 `next`

一轮完整检查要两个多小时，一条一条等太慢，所以测试留到攒够一批再跑。

1. `git fetch origin next && git switch -c fix/123 origin/next`。一条 issue 一个分支。
2. 写完跑 `python3 scripts/precheck.py --fast`，推送，提 PR 到 `next`。标题带 `#编号`，说明里写清没试什么。不要用草稿，草稿只编译不合。
3. [`next.yml`](../../.github/workflows/next.yml) 把这个 PR 和最新的 `next` 合在一起编译，Rust、云端和 IDE 改到哪个编哪个。编过就自动合。别人先合了会带上新的再编一次，所以 `next` 一直能编译。
4. 编不过，看任务里的错误。冲突了，把 `origin/next` 合进自己的任务分支。一开始就有冲突的 PR，GitHub 不会启动检查，要先解决冲突。协调者派下一批前先核对下面的范围。
5. 改了 `.github/workflows/` 的 PR 编过以后要手动点合并，GitHub 不让自动程序改工作流。

#### 一批一批进 `dev`

派工和切批前，先看共享分支的检查，再跑 `git fetch origin` 和 `python3 scripts/gate_status.py --batch-plan`。这个命令只读 GitHub 和本地历史，不建分支、不改队列。它单独报告派工状态，不能代替完整检查。

| 退出码 | 协调者怎么做 |
| --- | --- |
| 0 | 未满 10 条，可继续安排同一主题。大功能做完可以提前切批。 |
| 1 | 暂停普通派工。已有批次就锁定功能范围，保留在途工作，只处理阻塞项和验收。没有在验批次时按提示切批或先同步 `dev`。 |
| 2 | 范围未知。核对开放的批次、网络和本地提交，补全历史后重试。 |

没有在验批次时，先找本次 `dev` 已同步回 `next` 的位置。如果合并提交的第二父提交就是当前 `dev`，并且该合并与两个父提交的文件树三者一致，就从它之后开始计数。合并时仍有差异、丢弃了第一父提交的变化，或正在验收批次时，保留原有的分组试合和冲突提示。

清单按 `next` 第一父链的实际合入顺序列出最早 10 条，PR 内多个提交只算一条。待验范围内的直接推送、合回和等效修复也占一条，无法识别 PR 号时显示提交号。工具在隔离目录试合截止提交与基线。若结果与基线相同，跳过这组空改动，继续检查后面的提交。有冲突就停在该组，先处理冲突。已有批次时以该批次头为基线，只预览批次以外的提交，合进 `dev` 后重算。

1. 先确认没有在验的批次。用清单中的完整提交号执行 `git switch -c batch/日期 <截止提交>`。如果截止提交缺少前批修复，执行 `git merge --no-ff <dev 基线提交>` 并核对合并结果。检查与基线的实际差异，空批不提。把基线、截止提交和验收项写进目标为 `dev` 的 PR。新功能留给下一批，验收期间不把最新的 `next` 合进来。
2. 按改动先跑针对性测试，PR 上跑全部检查。同时把这批碰到的功能[从用户入口真的走一遍](product/users-and-experience.md)。涉及 Agent 时，用临时项目核对读写、命令审批、拒绝后文件不变、撤销和重开会话，说明用的是真模型还是模拟回复。
3. 有问题就在这个分支上修，不退回去重做。修一条是一个提交。当天从最新的 `origin/next` 拉修复分支，用 `git cherry-pick -x <修复提交>` 逐条带回，提 PR 到 `next`。已有等效修复时核对测试，避免重复。
4. 全绿、走通以后，把结果告诉用户，问过再合。用合并提交，不要压成一个：每条改动才能单独撤回，原来的 PR 也才会显示已合并。
5. 批次负责人从切批当天起，每天至少把批次合回 `next` 一次，不等第 4 步完成。从最新的 `origin/next` 拉临时分支，合入批次、解决冲突并核对测试，提 PR 到 `next`。已包含批次最新提交时不用空提 PR。批次合进 `dev` 后仍把 `dev` 合回 `next` 直接推送，触发完整编译。

`python3 scripts/gate_status.py` 另报一行，按目标为 `dev` 的未关闭 `batch/*` PR 的创建时间算最早一批开了多久，逐批列出与 `next` 冲突的文件数。任一批超过 10 个文件或超过 48 小时就标黄。按 GitHub 返回的提交在本地试合，不自动拉取。各批次本地试合共用 5 秒预算。超时、缺提交、Git 不支持或查询失败时对应项显示未知。提示不改变门禁退出码、认领和 CI 报告，也不改变 `--json` 输出。

### 规则、自查和复盘

[AGENTS.md](../../AGENTS.md) 是唯一的开发规则入口，`CLAUDE.md` 只引用它。下面这些脚本只用 Python 标准库，不改源代码。

| 什么时候 | 命令 | 作用 |
| --- | --- | --- |
| 每个克隆一次 | `python3 scripts/precheck.py --install-hooks` | 装好提交和推送钩子。已有别的钩子目录时不会覆盖。`scripts/lane.py` 新开或复用的工作树会自动装好 |
| 开工 | `python3 scripts/gate_status.py` | 看共享分支是红、绿还是未知，红在哪里，谁在修 |
| 改之前 | `python3 scripts/rules_for.py 文件…` | 只列出有关的决定、规则和教训，不超过 2 KB |
| 推送前 | `python3 scripts/precheck.py --fast` | 不编译，一两分钟。编译在 PR 的 CI 里做，全部测试在进 `dev` 的 PR 里跑。直接推 `dev` 或 `release` 的，要先在本机跑完整的 `precheck.py` |
| 提 issue | [`.github/ISSUE_TEMPLATE/`](../../.github/ISSUE_TEMPLATE) | 缺陷报告、功能建议、开发任务三种。GitHub 只用默认分支上的模板 |
| 大功能做完 | `python3 scripts/release.py bump minor` | 改好所有版本号和更新说明，合进 `dev` 变绿后[自动发布](13-release-and-compatibility.md#自动发布功能版) |
| 用户说“复盘” | `python3 scripts/daily_review.py` | 收集返工和红灯，步骤见[每日复盘](maintainer/daily-review.md) |
| 改了检查以后 | `python3 scripts/replay_lessons.py` | 在当时出错的提交上重跑，确认检查还灵 |

推送钩子做三件事：共享分支红着时，只放行写了 `Fixes-red:` 且名字对得上的修复；每个提交说明要写“跑过”和“没试”，超过 300 行或碰到权限、沙箱、数据格式、计费的还要写 `审过：<提交号>`（由另一个 Agent 按 `.kiana/agents/reviewer.md` 核对，改过要重看）；任务分支的快档检查必须在同样的文件内容上跑过（编译档交给 PR 的 CI），`dev`/`release` 则要求编译档也在本机跑过。更新 `master` 时 `dev` 上已有的提交都不重查，见[上面](#分支)。读不到 CI 状态时会提醒，但不拦。

“跑过”“没试”“反证”“审过”“放宽”在冒号后同一行填写。字段重复时每一处都要有内容。每行“审过”以一个提交号开头，每行只能写一个，多个审阅提交都要对应本次文件树。分块可在后面多行逐项列出，下一条记录或关联的 issue 不能当成分块内容。复盘只把“跑过”和“没试”都填写完整的提交算作有记录。

手动运行 `python3 scripts/precheck.py --fast` 并实际执行检查后，可以单独保存“快检回执”这一行，对照提交说明里的“跑过”。回执列出检查范围、比较基线、Git 文件树、通过、失败和没跑的项数及总耗时。先暂存再检查，用 `git rev-parse <提交号>^{tree}` 核对文件树。`tree=unbound` 表示无法绑定，不可用来证明该提交通过。指定文件时只检查指定范围（`scope=files base=unused`）。没有共同祖先时显示 `base=none`，无法确定单一基线提交时显示 `base=unknown`。

钩子从待推提交读取检查清单。快检命令和 Git 文件树都相同才能复用通过记录，建议先暂存再自查。缺少必跑工具时推送停止。缺 Python 时提交也会停止。钩子逐一检查待推分支的最新提交是否带齐开发脚本和清单，已有远端副本的提交也检查。已引入钩子的版本若缺少提交说明或推送自查脚本，钩子会停止并提示恢复文件。缺脚本的旧工作树仍可提交和推送未引入钩子的旧版本，但不能推到 `dev`、`master` 或 `release/*`。仅删除远端分支无需自查。

需要补跑时，若当前提交不同、有暂存或未暂存改动，或受版本管理的目录里有本地散文件（包括被 Git 忽略的文件），钩子在独立临时目录检出待推提交。不会改动原工作区或暂存区。快检记录只证明受版本管理的内容。整个未跟踪目录（如构建缓存、依赖目录）不递归检查，外部工具版本也不在记录里。

推送范围测试为每个用例单独创建临时仓库，用一次 `git fast-import` 写入 60 个真实历史提交，不共享工作目录或检查结果。

快档最多同时跑四项，优先启动设置清单检查和检查脚本自测，按清单顺序报告。开发规则自测只在文件名固定的临时仓库里复用文件名清单，每次仍读取变更后的内容。

快档运行不编译的检查脚本测试；工作树编译复用的真实工程测试属于编译档，由 GitHub gate 显式运行。

任务分支不在本机编译：用户的电脑要留着干别的（用户 2026-12-26 定的）。编译没有省掉，合进 `next` 或 `dev` 之前 GitHub 上一定会编。

`gate_status.py` 同时看 `gate-check`、`cloud` 和 `Kiana IDE`，有一个红就算红。任务只是排队太久被取消时算未知，不算绿，也不拦推送。

`dev` 的最新一次推送由 `gate-check` 最后的 `gate-red` 任务维护红灯记录。只认 `github-actions[bot]` 为本分支开的、带运行编号的 `gate-red` 工单。普通工单和 PR 即使同名或共用标签也不算。写入前再次核对运行和工单。查不全、记录已变或有多条记录时停止更新。写入结果不明时不自动重发。首次失败建单，连红更新同一条。只有本次检查通过且同一提交的云端和 IDE 检查均已通过，才自动关闭。云端或 IDE 在它之后才跑完的，下一次推送时才更新这条 issue。认领前必须确认当前分支仍为红，且唯一未关闭的 `gate-red` issue 同时匹配分支和最近一次红灯提交；状态未知、已变绿、记录过期或匹配多条时不写评论。

钩子只管本机，`--no-verify` 能绕过。要在服务器端强制，需要仓库管理员在 GitHub 上给共享分支加保护规则。

### 先写文档，再写代码

要改行为的任务，先在 Wiki 对应的小节写清楚做完以后用户怎么用、能看到什么，再写代码。文档先定下来，几个人同时干才不会各做各的。

| 什么时候 | Wiki 里怎么写 |
| --- | --- |
| 想好了，还没人做 | 开头加上计划中标记，写 issue 编号和日期 |
| 有人开始做 | 换成在做标记，日期改成当天 |
| 做完 | 在写代码的同一个提交里，按实际行为改正文，去掉标记。提交说明写 `Closes #编号` |
| 不做了 | 删掉这一段，在 issue 里写原因 |

```text
**计划中**（#编号，最后核对 2026-12-22）做完能看到什么。
**在做**（#编号，最后核对 2026-12-22）做完能看到什么。
```

- 没有标记就表示现在能用。已有功能要改时，原来的说明先留着，新行为另起一段加标记，做完再合成一段。
- 纯粹修正文档错误、修缺陷让代码回到文档说的样子、不影响行为的整理，不用先写。
- `check_wiki_status.py` 会拦下没写日期的标记，和没写 issue 编号的在做标记。在做超过 7 天没更新会提醒。
- 提交说明写了 `Closes #编号`，Wiki 里它却还有标记时，提交和推送钩子都会拦。
- PR 合进 `dev` 时 issue 不会马上关。GitHub 只认默认分支，要等 `master` 更新到这个提交。

### 几个 Agent 一起干

互不相干的 issue 不用协调：各拉各的分支，各提各的 PR [到 `next`](#合进-next)。

几条 issue 要改同一块、必须一起设计时，才由一个协调者拆活和收活，其他 Agent 各做一条，最后合成一个 PR：

1. **分批**。一批三到六条，最好是同一个主题。先列出每条会改哪些文件，改同一个文件的排成先后，或者交给同一个 Agent。
2. **先提交文档**。协调者从最新的 `next` 拉出批次分支，例如 `feat/work-inbox`。第一个提交只写 Wiki，把这批要改的行为都标成在做。
3. **一条一个工作树**。用 `python3 scripts/lane.py ../kiana-310 -b task/310` 拉出，编过的部分直接沿用，见[新工作树不从头编](#新工作树不从头编)。Agent 只改自己那条的文件，跑对应的测试，做完留一个本地提交，不推送。提交里包括改好的 Wiki 小节。
4. **公用文件最后改**。`CHANGELOG.md`、版本号、Wiki 目录页和依赖版本由协调者统一改，其他 Agent 只在交活时说明需要改什么。
5. **换一个 Agent 核对**。没写这段代码的 Agent 对着 issue 的验收标准看改动，并亲自做一次反证。没通过就退回去。超过 300 行或碰到权限、沙箱、数据格式、计费的提交必须这样做：核对报告写明被核对的提交号，作者在提交说明写 `审过：<提交号>`；之后又改过要重看。提交标题写用户能看到的变化，纯内部改动写“内部整理，用户看不到变化”。
6. **一条一条收**。协调者用 `git cherry-pick` 按依赖顺序拿过来，每拿一条就跑 `python3 scripts/precheck.py`。有冲突时，让写的人在最新的批次分支上重做，不要猜着合。
7. **推一次，提一个 PR**。全部收完后从用户入口走一遍，再推送批次分支，提 PR 到 `next`。每条 issue 保留自己的提交，合并时不要压成一个，出问题才能单独撤回。
8. **收拾**。合并后用 `git worktree remove` 清掉工作树，删掉本地的 `task/…` 分支。

能同时开多少，要看做什么：

- 改文档、查代码、写方案和核对不用编译，可以多开。
- 改 Rust 的先开三四个，机器不卡再加。每个工作树都有自己的 `target/`，编译后能占十几 GB。
- 进 `next` 的 PR 只占一台机器编译，可以多开。进 `dev` 的 PR 要跑一整轮检查，同时只开一个。

### 用 Claude Code 一批一批做 issue

上面的分工写成了四个 Workflow，入口是一条命令。在仓库根目录启动 Claude Code，第一次先接受信任这个目录：

```bash
CLAUDE_CODE_WORKFLOW_MAX_CONCURRENT_AGENTS=32 claude --effort ultracode --permission-mode auto
```

然后输入 `/finish-issues`。中断或退出后，回到同一个会话再输入一次，做完的步骤不会重来：

```bash
CLAUDE_CODE_WORKFLOW_MAX_CONCURRENT_AGENTS=32 claude --resume --effort ultracode --permission-mode auto
```

想让它做完一批自动接下一批，再输入 `/goal queue.json 里能做的都做完并提了 PR，或者只剩要我决定的`。

| Workflow | 做什么 |
| --- | --- |
| `/kiana-product` | 先站在用户那边把产品用一遍，挑出最该先改的几件事。见[下面](#先站在用户那边用一遍) |
| `/kiana-triage` | 把开着的 issue 全部过一遍。说“已经做完”“重复”或“要问用户”的，都有另一个 Agent 去反驳，站不住就算没做。产品经理把对用户最有用的往前排，也可以建议砍掉，用户决定。剩下的排成每批最多 8 条 |
| `/kiana-batch {"issues": [472, 434], "branch": "fix/undo"}` | 做完一批。一批最多 10 条 |
| `/kiana-polish` | 像挑剔的老用户一样把每块功能真的用一遍，连续两轮没有新发现才停。找到的提成新 issue |

一条 issue 在 `kiana-batch` 里要过这几关：

1. 三个 Agent 从不同角度摸底。产品经理先写清楚用户会看到什么、按几下、等多久、出错时怎么办，觉得不该做就交给你决定。然后三个 Agent 各出一个方案，再定一个，由别人挑毛病。
2. 一个 Agent 在自己的工作树里写，先有会失败的测试或复现步骤。
3. 六个 Agent 分别从做全、对错、数据和安全、测试、体验、整洁几个角度挑错，三个 Agent 反驳，站得住的都要修。
4. 连续两轮没人挑得出，再用真的程序走一遍，并做反证。然后产品经理不看代码，照第 1 步说好的样子验收，用着别扭就退回，哪怕测试全过。这时又有问题，从第 3 步重来。最多 8 轮，还不干净就如实报告没做完。用户感觉不到的内部改动不用产品验收。
5. 一条一条接到批次分支上，每条都跑完整自查。接的时候改过代码，要重新挑错。
6. 整批合在一起再挑一次，由产品经理把碰到的那几条路从头走到尾，再跑完整自查，写好 PR 的标题和正文。

怎么保证不乱：

- 写代码的只在 `.claude/worktrees/` 下的 `lane-*` 里干，批次分支在 `batch` 里，主目录不动，你可以照常用。`scripts/lane_guard.py` 在每次调用工具前检查，写到主目录、推送、提 PR 和改 issue 都会被拦。它只管 Workflow 里的 Agent，防的是手滑，不是安全边界。
- 会改同一个文件的 issue 不会同时做，有先后要求的按先后做。
- 写代码的条数按核数、内存和硬盘算，4 核 16GB 大约两条。读代码和挑错的不占名额，由上面命令里的 32 限制。
- 推送和提 PR 由主对话做，提到 `next`，编过自动合。进 `dev` 要等用户同意。
- 这套流程每条都在本机编译、跑测试和走查，做得细，但占电脑。想让电脑空着，就不用它，直接[一条一条合进 `next`](#合进-next)。
- 开了新会话就接不上原来那次运行：收好的 issue 会跳过，写到一半的从 `task/…` 分支接着写，方案和挑错要重来。
- 很费额度。一条很小的 issue，光定方案就用了约 1400 万 token，大部分是重复读缓存，还碰上了 5 小时上限。用订阅登录、在终端或桌面版的本地会话里跑，碰到上限会自己等到恢复，最多等两次。云端会话和 `claude -p` 不会等，要在恢复后回到同一个会话接着跑。

#### 先站在用户那边用一遍

一条一条做 issue，容易每条都对，合起来却不好用。所以开工前先跑 `/kiana-product`，之后每做完三批再跑一次。它照着[给谁用，怎样算好用](product/users-and-experience.md)里的那几条路走：

1. 每条路三个 Agent：一个第一次用，一个会走神手滑，一个去用同类产品办同一件事。前两个不看代码和 Wiki，只照屏幕上的字走。
2. 每个人报办成这件事最少用了几步、等了多久、哪些词看不懂。这些数原样进结果，产品经理改不了，两次之间可以直接比。
3. 产品经理把记录放在一起看，挑出最多七件最该先改的，并建议可以合并或者去掉什么。
4. 每件事都由别人重新核对，站不住的不算。

试用用的是假模型，测得出界面顺不顺，测不出回答好不好。AI 装新手也不像真人，所以结论只当线索，真人的感受靠你自己用和找人试。

改了 `.claude/workflows/` 后，用假的 Agent 跑一遍流程，不花 token：

```bash
python3 -B -m unittest discover -s scripts -p 'test_check_claude_workflows.py'
```

### 新工作树不从头编

先在当前目录编一次，再用脚本开工作树。没改过的代码沿用编好的结果，改过的和用到它的部分才重编：

```bash
cargo build --locked -p kiana-coding-agent --bin kiana
python3 scripts/lane.py ../kiana-310 -b task/310
python3 scripts/lane.py ../kiana-311 -b task/311 --from feat/work-inbox
```

4 核 16GB 的 Linux 上，从零编到能跑程序和 `kiana-session` 的测试，对比是这样：

| | 用时 | 占硬盘 |
| --- | --- | --- |
| 直接 `git worktree add` 再编 | 10 分 48 秒 | 16GB |
| 用脚本 | 35 秒 | 8GB |

进新工作树后，头一回改 `kiana-session` 再编程序要 2 分 11 秒，之后每次约 28 秒。Rust 编译器的增量缓存绑定目录，搬不过来，所以每个改到的 crate 头一回要整个编。

- 从哪个目录运行脚本，就沿用哪个目录的结果。要改哪个 crate 的测试，先在这里用 `cargo test --no-run -p <crate>` 编一次，后面每个工作树都省下这一步。编过的会全部复制，编得多，每个工作树也占得多。
- 分支或工作树已经有了就接着用。中断后再跑一遍同一条命令，还没编过的工作树会补上编好的结果。
- 脚本按文件内容判断改没改。没提交的改动不会带过去，用到它们的部分会重编。
- 测试里用 `env!("CARGO_MANIFEST_DIR")` 会把目录写进程序，脚本会让它们重编，改读新工作树自己的文件。正式代码不要这样写，否则每开一个工作树，它和用到它的 crate 都要重编。
- 没重编的部分报错时，调用栈里还是原来目录的路径。
- 当前目录没编过、硬盘不够，或者脚本看不懂这个版本的 Cargo 怎么存放结果时，只建工作树，并说明要从头编。

不要手动复制 `target/`，也不要让几个工作树共用一个，包括给它们设同一个 `CARGO_TARGET_DIR`。Cargo 只看文件时间，不看内容，会把别的分支编出来的旧程序当成最新的，而且不报错。设了共用目录时脚本会停下。

### 工作区与工具链

根 `Cargo.toml` 定义 edition 2024 的 29 crate workspace，并排除独立 VS Code 扩展目录 `desktop/`。Workspace 声明 `rust-version = "1.97"`。`rust-toolchain.toml` 选择 stable，并要求 `rustfmt`、`clippy` 和 `rust-analyzer`。

在仓库根目录运行以下常用检查。

```bash
cargo check --locked -p <crate>
cargo nextest run --locked -p <crate> --profile ci
cargo test --locked --doc -p <crate>
cargo fmt --all --check
cargo clippy --locked --workspace --lib --bins --no-deps -- -D warnings
```

改动跨 crate 接口、序列化、配置 schema 或共享协议时，应至少执行 workspace 的 all-targets 编译和对应 crate 测试。新增测试文件要挂进入口，见[测试放在哪里](12-validation.md#测试放在哪里怎么只跑一个)。只有一个工作树时，可以用 `CARGO_TARGET_DIR` 把构建结果放到单独的盘。有几个工作树时不要设，它们会用到彼此的旧代码。

### 启动 Agent 与 Work

普通本地交互使用同一个终端。`kiana` 或 `kiana --app agent` 先打开项目 Agent，`kiana work` 先打开私人管家。用 `Ctrl+Tab`、`F12`、`Ctrl+6` 或点击顶栏切换。项目侧 PM 会话仍用 `kiana --app work` 打开。VS Code 的启动扩展提供三个命令，分别打开 Agent、个人 Work 和项目 Work。

在仓库根目录运行开发版本。

```bash
cargo run --locked -p kiana-coding-agent --bin kiana -- --app agent
cargo run --locked -p kiana-coding-agent --bin kiana -- work
cargo run --locked -p kiana-coding-agent --bin kiana -- --app work
```

两个标签各自持有会话和权限。启动分发见 `crates/kiana-coding-agent/src/app/modes/interactive.rs`，原生界面见 `agent_tui/`、`app/work_tui/` 和 `terminal_ui/`。仅在验证旧客户端兼容性时为标准会话视图设置 `KIANA_TERMINAL_CLIENT=external`。此时依次查找 `KIANA_CODEX_BIN` 指定的文件、同目录 `kiana-codex` 和 PATH 中的 `codex`。团队工作台保持原生。

### 调试与问题定位

1. 确认实际入口、运行模式、当前项目目录和启动参数。CLI 参数与 mode 分发的权威实现位于 `crates/kiana-coding-agent/src/cli/` 和 `crates/kiana-coding-agent/src/app/`。
2. 配置问题先检查层来源与诊断。使用 `kiana config explain` 查看配置来源，使用 `kiana config validate` 校验文件和 schema。模型问题另核对 `kiana --list-models`、模型配置、认证和 provider 运行时，不要把遥测端点当作模型目录。
3. RPC/SDK 问题记录协议版本、输入 JSONL、输出 JSONL、stderr 和退出码。协议输出必须使用 `kiana-json` 的 JS 语义序列化路径。
4. 远端执行问题区分客户端 `kiana-tools` 和 daemon `kiana-env`。确认 daemon 握手报告的协议版本与 features，再查看请求状态、远端路径和进程生命周期。
5. Work 问题分别记录 Work 状态、Run 状态、审批决定和验收证据。不得将一次工具成功等同于整个 Work 已验收。

## 配置与运行环境

### 配置位置与优先级

默认配置目录为 `~/.kiana/agent`，可由 `KIANA_CODING_AGENT_DIR` 覆盖。主要文件包括 `settings.json`、`models.json`、`auth.json`、`sessions/`、`tools/` 和 `prompts/`。

项目配置默认位于 `<项目>/.kiana/settings.json`，项目本地配置位于 `<项目>/.kiana/settings.local.json`。项目层仅在项目已受信任时参加加载。管理员配置的文件名、分层目录和平台默认路径由 `crates/kiana-config/src/settings/layers.rs`、`crates/kiana-config/src/settings/managed_files.rs` 和 MDM 读取器定义，不应把 Linux 路径套用到其他平台。

配置层从低优先级到高优先级排列如下。

```text
Builtin < EnvDefault < System < Managed < Enterprise
        < User < Project < Local < Profile < CliFlag < Session
```

嵌套对象递归合并。普通数组由高优先级层整体替换，权限规则等特定字段使用自己的合并规则。命令行 flag 只影响本次运行，不写回设置文件。策略来源只允许由相应管理层控制。更新配置层或优先级时，应检查 `settings/layers.rs`、合并逻辑、schema 导出、迁移和 `scripts/check_architecture.py` 的文档门禁。

### 模型、凭据和环境变量

模型渠道和目录由 `crates/kiana-config/src/models/` 管理。具体目录与覆盖来源应查阅模型配置实现和 provider 适配器。凭据由 agent 配置目录下的 `auth.json` 等认证存储负责，不能写入源码、项目 Wiki、日志或验收产物。

自建 Kiana 服务根地址由 `KIANA_API_BASE_URL` 提供。模型目录服务与遥测是两种独立接口。`--offline` 或取值为 `1`、`true`、`yes` 的 `KIANA_OFFLINE` 会关闭启动期网络操作和 OTLP 导出。设为 `0` 时，模型运行时和 OTLP 不会因此禁用网络，安装上报和自更新仍按非空值跳过。恢复在线行为时应移除该变量。详见[遥测与离线](user/telemetry-and-offline.md)。

下表列出影响开发和验收的环境变量。

| 变量 | 作用 | 权威实现 |
| --- | --- | --- |
| `KIANA_CODING_AGENT_DIR` | 改变用户数据与配置根目录 | `crates/kiana-core/src/config.rs` |
| `KIANA_API_BASE_URL` | Kiana 服务根地址，供已实现的远程目录及其他 Kiana 服务功能派生端点 | `crates/kiana-config/`、`crates/kiana-coding-agent/` |
| `KIANA_OFFLINE`、`--offline` | 跳过已实现的启动期网络操作并关闭 OTLP 导出 | `crates/kiana-coding-agent/src/app/mod.rs`、`crates/kiana-telemetry/src/otel/settings.rs` |
| `KIANA_TELEMETRY` | 覆盖安装遥测/归因设置，并影响 OTLP 是否允许导出 | `crates/kiana-config/src/defaults.rs`、`crates/kiana-telemetry/src/otel/settings.rs` |
| `KIANA_ENV_DAEMON` | 指定远端环境 daemon 二进制 | `crates/kiana-coding-agent/src/app/remote_workspace.rs` |
| `KIANA_TERMINAL_CLIENT` | 标准会话视图默认内置，显式选 `external` 可验证旧客户端 | `crates/kiana-coding-agent/src/terminal_ui/rpc.rs` |
| `KIANA_CODEX_BIN` | 显式选择外部客户端后指定可执行文件路径 | `crates/kiana-coding-agent/src/codex_ui/mod.rs` |

OTLP traces、metrics、logs 的端点、协议、headers、timeout 和队列由 `crates/kiana-telemetry/src/otel/settings.rs` 与 exporter 解析。信号专用的 `OTEL_EXPORTER_OTLP_<SIGNAL>_*` 环境变量优先于通用 `OTEL_EXPORTER_OTLP_*`，再回落到配置和默认值。隐私相关设置默认不捕获消息正文，也默认不加入主机名。任何开启内容捕获的诊断实验都要限制访问和保留期限。

## 持久化与恢复

### 会话记录

`kiana-session-core` 拥有会话文件格式、JSONL 解析、追加、分支、迁移、恢复和会话发现。默认数据根目录为 `<agentDir>/sessions/`。具体项目的默认会话目录会使用 cwd 编码成 `<agentDir>/sessions/--<cwd>--`。持久化文件为 append-only JSONL 树，条目通过 `id` 和 `parentId` 形成分支。会话 header 保存格式版本。

会话首次落盘发生在对话内容写入后，或建立持久 Work 所有权时。仅创建无 Work 归属的会话或写入模型等 setup 条目不会产生持久文件。格式迁移前会备份原文件，未知条目和未知字段应保留往返能力。改变字段键序、JSON 数字格式、迁移规则、leaf/index 语义或文件路径时，需要版本迁移、兼容测试和备份恢复验证。

不要把运行中的 session、线程级 trace context 或 provider 私有对象直接作为 durable 应用状态。产品 Work、运行和审批账本由 `kiana-session` 与其 work store 管理，与 JSONL 的 Agent 对话记录分开核对。

只读跟随在运行完全结束后采纳外部会话更新，同步消息与上下文；运行中保留当前消息，稍后刷新。接手仍须取得独占租约。

### 跨会话记忆

`kiana-memory` 按用户或项目 scope 保存索引、主题文件、审计记录、抽取状态和 tombstone。用户记忆默认位于 `~/.kiana/memory`。项目记忆按 repo key 存放在 `<metadata-root>/projects/<repo-key>/memory`。metadata root 依次尝试 `~/.kiana`、平台用户数据目录下的 `kiana` 和仓库上级目录中的 `.kiana`，目标必须位于 Git checkout 外部。具体路径由 `ScopePaths::project_at` 计算。`.kiana/memory` 是显式旧库迁移入口，不是当前默认项目库。写入要经过权限 gate、脱敏、审计和版本校验。记忆可被召回为上下文，召回内容被标记为参考资料，不能成为工具权限来源。

涉及记忆格式的变更需要覆盖老格式读取、导入/导出、索引重建、写冲突、审批 pinning、脱敏、审计和用户明确删除路径。不能依赖从会话 transcript 重新抽取来恢复已被用户删除的记忆。

## 对外接口与集成边界

| 接口 | 模块 | 维护要点 |
| --- | --- | --- |
| CLI print / RPC / headless JSONL | `kiana-server`, `kiana-protocol`, `kiana-coding-agent` | JSON、RPC、ACP 等协议模式的 stdout 是机器协议通道，日志和诊断写入 stderr。协议行、事件字段顺序、退出码、取消和 flush 都属于兼容契约 |
| Rust SDK | `crates/kiana-sdk/` | 通过 Kiana 子进程使用 JSONL，权限回调、错误和关闭语义与 CLI 一致 |
| Python SDK | `sdks/python/` | Python 3.10+ 标准库客户端。包版本需跟随 Cargo workspace 版本 |
| TypeScript SDK | `sdks/typescript/` | Node.js 22+，零运行时依赖。源、构建输出和 package lock 需一起维护 |
| MCP | `crates/kiana-mcp/`, `crates/kiana-extensions/` | 支持的传输和 OAuth 能力由实现决定。新增工具需同时检查权限、环境继承和关闭行为 |
| LSP | `crates/kiana-lsp/` | JSON-RPC over stdio，处理客户端生命周期、文档、符号和工作区修改 |
| Remote Environment | `crates/kiana-tools/src/remote/`, `crates/kiana-env/` | 客户端启动/重连与 daemon 文件、shell、PTY、watch 协议必须一起维护。能力 feature 必须协商 |
| Local Host | `crates/kiana-host/`, `crates/kiana-server/src/daemon/` | 本地 HTTP、stdio、ACP 与控制面接口。安全边界和 token 脱敏以 host/security 实现为准 |
| VS Code | `desktop/` | 独立于根 Cargo workspace 的启动扩展。入口只负责选择项目并在集成终端启动 Agent 或 Work |
| 可选 Codex 兼容桥接 | `crates/kiana-coding-agent/src/codex_ui/`, `third_party/codex/` | pinned 上游 revision 与适配构建流程是发行输入。变更桥接时同时检查 token、loopback socket、RPC 方法列表和当前 UI 行为 |

所有持久 JSON、协议 JSON 和交给模型的 JSON 都要遵守 `kiana-json` 的序列化约定。不要直接使用 `serde_json::to_string` 产生兼容性敏感的 wire 字节。`kiana-protocol` schema 和 SDK 生成物出现变化时，应同步 schema、类型定义、构建输出和 SDK 测试。

## 测试与质量门禁

### 由变更范围选择验证

| 变更范围 | 最小验证路径 |
| --- | --- |
| 单个 crate 行为 | `cargo check --locked -p <crate>`、`cargo nextest run --locked -p <crate> --profile ci` |
| doctest/API 文档 | `cargo test --locked --doc -p <crate>`、必要时 `RUSTDOCFLAGS="-D warnings" cargo doc --locked -p <crate> --no-deps` |
| 配置或模型 schema | `kiana-config` 测试、schema golden、`scripts/check_architecture.py` |
| wire/protocol/SDK | `kiana-protocol` 和受影响 SDK 测试、真实二进制 E2E、schema 兼容检查 |
| 外部进程、权限或沙箱 | 相关 crate 测试、`kiana-env` 构建和协议测试。按目标系统运行 live sandbox gate |
| VS Code 扩展 | `npm --prefix desktop test`、VSIX 打包与检查 |
| Kiana IDE | `npm --prefix ide test`、原生桥接、安装程序、已安装窗口与项目 Host 验证，见 [IDE 构建说明](../../ide/README.md) |
| Cloud 账号服务 | Rust Worker 编译、`npm run console:check`、本地绑定和浏览器回归，见 [Cloud 工作流](../../.github/workflows/cloud.yml) |
| 公共模型目录 | `python3 -B scripts/catalog_refresh/tool.py verify`、目录生成对照和离线发布契约，见 [模型目录更新与发布](13-release-and-compatibility.md#公共模型目录的更新与发布) |
| 发布/安装/升级 | 安装器脚本测试、发行物扫描、SBOM/校验和验证、跨平台 CI |

### 会话启动的栈预算

`kiana-session` 的 `suite_agent` 里，`creates_session_and_reads_settings_on_one_mib_stack` 在 1 MiB 栈上创建会话，从会话读回合并后的主题设置（#1176）。公用测试入口在进入 `LocalSet` 前把测试任务放到堆上，夹具创建任务也放在堆上。跑 `suite_agent`、`suite_rules`、`suite_work` 时保留默认测试线程栈。

### 检查整套测试后的终端进程

Linux 上可用下面的命令跑整套 Rust 测试并检查 Kiana 进程残留。

```bash
python3 -B scripts/check_terminal_leaks.py cargo test --locked --workspace
```

脚本为该命令在 `/tmp` 下创建一个独占的短 `TMPDIR`。例如 U3 和规划恢复的 PTY 用例会把项目建在里面。测试结束后，脚本给正常退出留出最多 5 秒，只检查当前用户可读、可执行文件名为 `kiana`、工作目录在本轮临时目录内的进程。若发现残留，脚本报告 PID 并保留目录，由调用者决定如何处理。测试命令本身失败时保留其退出码，只有检测到残留且测试原本成功时才另返回 1。工作目录在临时目录外、进程信息不可读或已经退出而尚未回收的记录不在覆盖范围内。

### CI 中的门禁

提到 `next` 的 PR 只跑 [`next.yml`](../../.github/workflows/next.yml)，一台机器，[只编译，编过就合](#合进-next)。下面说的都是推送到 `dev`，和提到 `dev` 的 PR。

`.github/workflows/gate-check.yml` 是主要质量门禁。检查范围如下。

- Python 工程脚本、离线评测工具、评测题目自带的测试和 gate record 自检，并核对每个测试文件都有人跑。
- 架构边界、代码规模、JSON 序列化、文档和仓库卫生检查。
- CPO redline、WASM portability、Desktop 隔离、i18n catalog、Work command map、结构化错误、Work governance matrix 和 shell approval 边界。
- 工作流文件由 `gate-contract` 里的 actionlint、zizmor 和推送前的 `scripts/check_workflows.py` 检查，工具固定版本；规则见[规则表](maintainer/rules.md) R30。
- CI 使用 Rust 1.99.1 做格式检查、workspace clippy、all-targets 编译、rustdoc、doctest。Windows 和 macOS 的检查也跑与 Linux 相同的 workspace clippy（`cargo clippy --locked --workspace --lib --bins --no-deps -- -D warnings`）。
- Linux 检查在编译和测试程序构建成功后继续收集独立测试结果；严格 Clippy 失败后补采分组诊断，保留失败状态。只有全部通过才写 G0 记录。
- 29 crate 的单元、集成测试和产品 mock-provider E2E，用 nextest 一次跑完。
- Windows 编译和定向安全测试、macOS Seatbelt、安装脚本、VSIX、三种 SDK，以及通过回环服务驱动的真实终端测试。Work 和它的网页另用编译好的程序加 Chrome 走一遍。

#### 长任务分到几台机器

测试多的任务拆成几份，每台机器跑一份。一台机器上同时跑几条和以前一样，不再往上加，否则限时的测试会超时。

| 任务 | 分法 |
| --- | --- |
| `verify-lint`、`verify-doctest` | 格式、Clippy、编译和文档一台，文档里的示例一台 |
| `verify-tests` | 全部 Rust 测试分 4 份，由 nextest 的 `--partition` 分 |
| `verify` | 等上面都过了，把 4 份报告合起来，核对每条测试正好跑过一次，再写 G0 记录。有一份没过、被取消或没跑，它就是红的 |
| `real-binary-scripts` | `scripts/` 里用真程序跑的脚本测试，分 4 份 |
| `account-mesh-tests` | `cloud/test/` 的测试，分 4 份。`account-mesh` 留着编译、控制台和打包检查 |
| `check-windows`、`test-windows` | Clippy 一台，测试和安装脚本一台 |

安装包检查（`ide.yml`）慢在给自己的代码做最高优化，缓存帮不上：依赖全部命中缓存时，Intel Mac 编主程序仍要 36 分钟。所以平时用低优化编译，只有 `release.yml` 调用时才用完整优化。安装脚本的测试放在 `kiana-core` 里，Windows 和 Mac 不用为它编整个主程序。

脚本测试怎么分由 [`ci_parts.py`](../../scripts/ci_parts.py) 决定，按里面写的每个文件耗时排匀。新加的测试文件不用登记，会自动分进某一份。某一份明显变慢时，更新那张耗时表。

检查用的编译缓存只在推送 `dev` 时保存，PR 只读。另外 `next` 的编译在推送 `next` 时存一份，发布构建每个平台存一份。仓库一共只有 10 GB，超了就删最久没用的，所以每晚检查、性能测试和真模型测试不存缓存。缓存的名字也算进任务里所有 `CARGO_` 开头的变量，共用一份缓存的任务要设得一样。

每晚 [`nightly.yml`](../../.github/workflows/nightly.yml) 在 UTC 18:23 对 `dev` 跑 Windows 和 macOS 的全量 Rust 测试（`cargo nextest run --locked --workspace --profile ci --test-threads 4`），不参与白天的推送拦截。每轮开始只解析一次 `dev` 完整提交号，两个系统、快照检查和汇总都检出该版本及其失败名单。结果摘要写明各跑了多少条、跳过多少条；汇总核验两份摘要的完整提交号与计划版本一致，缺失或不一致时保留结果与失败详情，不自动关单。同一次夜里还有一个 Linux 的 `snapshots` 任务，跑 `cargo insta test --workspace --unreferenced=reject --check --test-runner nextest` 检查没人引用的快照（`--unreferenced=reject` 让未引用的快照直接判失败）。快照检查使用与白天相同的 `ci` 配置，最多同时跑 4 条测试，失败后最多重跑 2 次。配置和终端主题测试自行读取的对照文件放在各包的 `tests/golden/*.txt`，只有交给 insta 管理的快照才使用 `.snap`。配置测试比对失败时会在原文件旁写出 `.txt.new`，核对差异后再决定是否替换原文件。当前在这两个系统上过不了的测试记在 [`scripts/nightly_failures.txt`](../../scripts/nightly_failures.txt)，这份名单只许变短：修好一条就删掉对应行，名单里的测试不再失败或消失时夜检也会红。出现名单外失败、名单过期、测试报告缺失、任务失败或未引用快照检查失败时，`report` 任务会自动新建或更新一条带 `nightly-red` 标签的 issue；两个系统都通过且未引用快照检查也通过后自动关闭。手动触发用 `workflow_dispatch`。

每晚 [`perf.yml`](../../.github/workflows/perf.yml) 在固定 `ubuntu-24.04` 上用正式版编译设置测 `--help` 冷启动、第一屏、2,000 行一帧、流式一帧，写进 `perf-trend` issue 的最近 30 天表；连续两晚比前 7 晚中位数慢 20% 以上才开 `perf-regression` issue。PR 的 `perf-smoke` 只跑两个 bench 的 `--smoke` 确认没坏，不看快慢。汇总和判定在 [`scripts/perf_report.py`](../../scripts/perf_report.py)。手动触发用 `workflow_dispatch`。

每晚检查会把各系统的失败总数和常见测试程序写入 `nightly-red` 记录。名单太长时只展示部分名称，写明省略数量。完整名单可从对应运行的 `nightly-windows` 或 `nightly-macos` 产物中下载。如果一个任务被取消，汇总仍会标明它没跑完，其他任务的失败照常记录。读取或写入记录失败时，`report` 任务会报错。

以下命令对应仓库质量门禁中的常用检查。

```bash
python3 scripts/check_architecture.py
python3 scripts/check_cpo_redlines.py --strict
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_desktop_isolation.py
python3 scripts/check_i18n_catalog.py
python3 scripts/check_work_command_map.py
python3 scripts/check_work_structured_errors.py
python3 scripts/check_work_entry_matrix.py --plan wp15 --governance
python3 scripts/check_tests_wired.py
python3 -m unittest discover -s scripts -p 'test_*.py' -v
python3 -m unittest discover -s evals/tools -p 'test_*.py'
```

#### 只改文档时跑什么

三个工作流开头都有一个 `changes` 任务，用 [`ci_scope.py`](../../scripts/ci_scope.py) 看改了哪些文件，再决定要不要编译、打安装包和跑多平台测试。它的结论写在运行页面的摘要里。

| 改动 | 跑什么 |
| --- | --- |
| 只有 Wiki、`AGENTS.md`、issue 和 PR 模板、钩子，或开发流程用的脚本 | 只跑 `gate-contract`：文档链接、Wiki 状态、开发规则、脚本测试等。其他任务显示为跳过，整次运行仍然是绿的 |
| 文档会被程序或测试读到，例如 `docs/wiki/user/cli.md` | 全部 |
| 还有别的文件 | 全部。PR 上 Mac 和安装包按下面的规则少跑 |
| `release/**` 分支、发布时调用的 IDE 构建 | 全部 |

PR 上还有两条，让 Agent 开很多 PR 时也不用排半天队（2026-12-26 用户同意）：

- **先编译，过了才跑别的**：`gate-check` 的 `changes` 任务看完改了哪些文件，接着编译全部代码和测试。编不过，后面的测试、Windows、Mac 和安装包任务都不启动。格式和 clippy 不过不拦测试，和测试结果在同一轮里报出来。`cloud` 和 `Kiana IDE` 是另外两次运行，不等它，各自一开始就编译程序，编不过也会停。
- **Mac 和 Windows 安装包看改动再跑**：账号同时只能用 5 台 Mac，一个 PR 全跑要占 78 分钟。

| 任务 | PR 改到什么才跑 |
| --- | --- |
| Mac 沙箱、配置和安装脚本测试 | `kiana-sandbox`、`kiana-config`、安装脚本、依赖和编译器版本，或任何写了 `target_os = "macos"` 的 Rust 文件 |
| Mac、Windows 的 IDE 安装包 | `ide/`、`kiana-desktop-core`、安装包里的图标和许可文件、依赖和编译器版本 |

其他 PR 不跑这两项，合进 `dev` 后照样全部跑，所以 `dev` 变绿、更新 `master` 和发布的要求都没变。代价是少数只在 Mac 或安装包上出现的问题，要合并后才发现。Linux 的 IDE 安装包和 Windows 的编译、测试仍然每个改程序的 PR 都跑。名单在 `ci_scope.py` 的 `SCARCE`。

- **和谁比**：PR 和它要合进的分支比。推送到 `dev` 时，和同一个工作流最近一次通过的提交比，不和上一个提交比。这样，还没通过的代码后面跟一个文档提交，照样全部跑，不会算绿。
- **哪些文档会被读到**：脚本每次现查，不用手工登记。代码里写了这个文档的路径就算，只在注释里提到不算。
- **拿不准就全部跑**：读不到 GitHub 的记录、判断出错时都是这样。
- **发布**：正式发布要用完整测试留下的 G0 记录。跳过测试的提交没有这份记录，所以自动发布会选它前面最近一个跑过完整测试的提交。

不受影响的文件列在脚本的 `LIGHT` 里。往里加之前，先确认它的检查都在 `gate-contract` 里。

三方评测工具生成的汇总 Markdown 默认写入被 Git 忽略的 `target/kiana-eval-reports/`；支持 `--markdown` 的命令可以指定其他路径。运行清单、回执和 JSON 评测数据仍按对应命令的 `--data-root` 或输出参数保存。注释审计生成的 CSV、报告和分组工作单写入 `target/kiana-comment-audit/`。这些都是可重建的本地工作产物，不属于维护型 Wiki。

`gate-check.yml` 将 CI 运行日志和测试报告写入 `artifacts/gates/kiana-v1/evidence/CI/`，与 G0 记录一起上传为 `verify-evidence`。发布任务按候选提交查找同仓库里带有这份记录的成功 push 运行，并从工作区主测试组的报告中[复核计数和耗时](12-validation.md#后续构建如何计数)。首版证据的读取方法见[复核首版 G0](13-release-and-compatibility.md#复核首版-g0)。

## 构建、发行和发布

### 本机构建

```bash
cargo build --locked -p kiana-coding-agent
cargo build --locked -p kiana-env
npm --prefix desktop test
npm --prefix sdks/typescript ci
npm --prefix sdks/typescript run build
python3 -m unittest discover -s sdks/python/tests -v
```

VS Code 扩展没有独立构建脚本。打包 VSIX 时，CI 使用 `@vscode/vsce@4.1.1` 执行 `vsce package --no-dependencies`，随后由 `scripts/check_release_artifacts.py` 检查发行物。

原生交互终端只需 Kiana CLI。现有发布流程还附带 `kiana-codex` 兼容客户端，构建入口是 `scripts/build_codex_ui.py`。必须提供与 `third_party/codex/REVISION` 匹配的干净上游 checkout。脚本核对 TUI crate 文件和许可证，并只在临时 staged copy 中处理构建输入。不能直接编辑 reference checkout 来绕过 pin 验证。

### IDE 与 Cloud 本地构建

独立 Kiana IDE 的 CLI、环境守护进程和 Node-API 桥接须分别构建。`ide/` 的打包脚本使用固定的编辑器源码与运行时。平台依赖、安装程序和窗口检查见 [IDE 维护说明](../../ide/README.md)。

账号服务在 `cloud/` 使用独立的 Rust 工作区和 Node 工程。准备 Rust 的 `wasm32-unknown-unknown` 目标、Node 和 CI 固定的 `worker-build` 后，从该目录运行 `npm ci`、`npm run build`、`npm run console:check`。要测试双机 Work，在仓库根目录先构建 `kiana`。本地测试的 Worker、浏览器和 CLI 参数见[当前账号服务验证](12-validation.md#当前账号服务)。

### 发行流程

推送 `release/v*` 分支会构建候选包，推送同一提交的版本标签才会尝试公开。标签任务需要同一 SHA 的完整 CI 验证记录，逐项校验文件，生成 GitHub 构建证明并核对草稿的远端摘要。更新版本时一并维护根 `CHANGELOG.md`、包元数据及锁文件。操作命令、签名选项和回退步骤见[发布手册](13-release-and-compatibility.md)。

| 产物 | 工作流与验证 |
| --- | --- |
| CLI、兼容客户端、VSIX 与 Kiana IDE 安装包 | `release.yml` 为同一提交构建和核对附件。独立 IDE 由 `ide.yml` 执行四个平台的安装和窗口测试。见 [Kiana IDE 的构建与发布](13-release-and-compatibility.md#kiana-ide-的构建与发布) |
| 公共模型目录 | `catalog-update.yml` 向 `dev` 提交供审查的 PR，`catalog-publish.yml` 从默认分支将已核对的目录发布到配置好的 R2。见[目录流程](13-release-and-compatibility.md#公共模型目录的更新与发布) |
| Cloud Worker 和控制台 | `cloud.yml` 在本地 Worker 上验证服务。配置独立 Pages 后，`cloud-preview.yml` 可生成同仓库 PR 的静态预览。生产部署和迁移通过 `cloud/` 的部署入口执行。见 [Cloud 的检查、预览与部署](13-release-and-compatibility.md#cloud-的检查预览与部署) |

## 当前限制与文档维护

- Wiki 描述的是仓库代码。服务端能力、生产环境、跨平台 UX 和第三方 provider 行为不能仅凭本地编译或 mock 服务验收推断。
- Work 的 PM、审批、Run 和验收状态由 session/work 子系统维护。验收时要分别核对 Work 展示层和账本投影。CLI 查询能力只能证明数据可查询，不能证明 UI 已完整呈现。
- 遥测契约、内存 recorder 和 OTLP exporter 不是同一种存储。遥测 context/span 不作为持久业务状态。安装遥测、归因、匿名 analytics 和 OTLP 导出有不同开关及行为。
- Windows、macOS、Linux 的沙箱与进程语义不同。某平台的编译成功不等同于该平台的 live sandbox、PTY、输入法或桌面验证通过。
- CI 当前仍引用规划和 evidence 目录。整理 Markdown 时要检查 `scripts/check_architecture.py`、`scripts/check_work_command_map.py`、`scripts/check_work_entry_matrix.py`、`scripts/comment_audit.py`、workflows、issue templates 和安装脚本。只删除旧文档而不更新这些消费方会破坏质量门禁或发布流程。
- [架构参考](reference/ARCHITECTURE.md)仍被 manifest 和 Rust 源码注释按章节引用。修改章节或锚点时，先检查这些引用和 `Cargo.toml` 的说明，并同步 `scripts/check_architecture.py` 的文档检查规则。
- `third_party/`、`schemas/`、SDK 生成输出、许可证、发行说明和测试 fixture 中的 Markdown 不自动属于 Kiana 开发 Wiki。清理文档时按构建依赖、法律义务、对外契约和测试语料分别核实。

## 变更检查清单

- [ ] 定位权威实现、所有调用方和当前协议/配置消费者。
- [ ] 明确变更属于哪个责任目录，并由相应领域负责人审查。
- [ ] 对文件格式、JSON 键序、schema、协议和 SDK 行为补充兼容性说明与版本策略。
- [ ] 覆盖错误、取消、超时、重启恢复、权限拒绝和离线情况中受影响的分支。
- [ ] 运行影响范围内的 cargo、nextest、doctest、脚本、SDK、扩展和平台门禁，并记录准确命令与结果。
- [ ] 若变更用户可见行为，更新 `CHANGELOG.md`。若变更接口或配置，更新 schema 与对应 Wiki 页面。
- [ ] 更新受影响的 Rustdoc、代码注释、CLI help、SDK 使用说明和 schema 描述，清除过期路径、配置项与接口行为。
- [ ] 检查生成物、锁文件、发行物清单、许可证、CODEOWNERS、CI 和 release workflow。
- [ ] 报告未验证的平台、真实模型服务、生产端点或桌面路径，不把 mock 结果写成生产验收。
