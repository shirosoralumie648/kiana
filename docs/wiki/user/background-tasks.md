# 后台任务与对话结束后的收尾

本页讲什么：`bash` 工具以后台方式启动的命令如何归类扣费来源，主轮结束后怎样列出相关后台任务、选择继续/做完已开始的/停止，以及扣费回执、剩余额度和停止入口分别表示什么；也说明定时任务的脚本输出约定、状态目录、结束条件和试跑方式。

## 启动后台任务

本地交互终端默认启用 continuity 的 `background` 分项（`continuity: false` 或
`continuity.background: false` 仍可关闭；`-p` 仍需要显式开启，`--serve` 和 Work 应用沿用原有默认）。
启用后有两种方式把命令放进后台：

- **`bash` 传 `background=true`**：立即返回 task id 和输出文件路径，不等待命令结束。
  后台任务不受工具自身的 `timeout` 或默认 120 秒限制，不会被工具超时杀掉；非法的
  `timeout` 参数仍按前台同样的规则报错。
- **前台命令到达 `timeout`（或默认 120 秒）**：不再杀掉进程，而是原地转成后台任务继续跑。
  工具返回 `Background task started: <task-id>`、输出文件路径和已产生的输出尾部（最多 4 KiB，
  超出时提示查看输出文件）；命令只启动一次，不会重跑。连续性的 `background` 关闭或未启用
  continuity 时保持旧行为：到时间终止命令并返回超时结果。

模型可以用两个模型工具管理后台任务：

- `background_task`：`task_id` 必填；`action` 为 `status`（默认，返回状态、退出码、原因、
  输出路径和字节数）、`output`（返回输出文件最后 16 KiB）或 `wait`（轮询到终态或
  `timeout_ms` 到点，默认 30000，最大 300000；等待超时只返回当前状态，不会取消任务）。
- `cancel_background_task`：`task_id` 必填，请求停止运行中的任务并返回最终状态；已完成的任务
  返回 `already finished with status ...`。

两个工具都绑定到创建任务的父会话，只能查看和停止本会话的任务；其他会话或不存在的 task id
一律返回 `Background task not found: <task-id>`。子代理不继承这两个工具。它们只在
continuity 的 `background` 启用时注册为默认工具；显式配置了 `defaultTools` 且名单里没有它们时
需要按名加入。

任务在后台继续运行，不随当前 turn 结束而取消；终态通过会话的后台通知送达，通知正文末尾附上
输出文件最后 2 KiB 的输出尾部（`content` 仍是字符串，`details` 额外带 `outputTail`）。
用户明确放到后台的任务不随 Ctrl+C、关窗口或 Kiana 进程退出而终止；普通前台 `bash` 调用在
Kiana 退出、按 Ctrl+C 或关窗口时会先停止命令及其子进程。
continuity 的开关和状态目录见[会话、分支与恢复](sessions.md)。

## 扣费来源

受管入口在启动前按命令或任务类型标出扣费来源：

| 扣费来源 | 典型情况 | Kiana 能否观测/约束费用 |
| --- | --- | --- |
| Work 预算（`work_budget`） | 由 Work 账本驱动的 attempt | 能，受 Work 预算上限约束 |
| 受管可计量通道（`metered_channel`） | Kiana 管理的 `agent` / `subagent` 任务 | 能 |
| 外部自带凭据（`external_credentials`） | 直接调用 `claude`、`codex`、`opencode`、`gemini`、`aider` 等模型 CLI，经 `npx` / `bunx` / `pnpm dlx` 启动同类 CLI，或命令里出现 `OPENAI_API_KEY`、`ANTHROPIC_API_KEY` 等 `_API_KEY` 变量 | 不能 |
| 本地命令（`local_only`） | `npm run dev` / `start` / `preview` / `serve`、`vite`、`next dev`、`uvicorn`、`python -m http.server`、`rails server`、`php -S` 等本地预览/服务命令 | 不调用付费模型，不产生模型费用 |
| 未知（`unknown`） | 无法确认是否调用付费模型的普通命令 | 不能，按可能产生费用处理 |

外部自带凭据和未知命令在启动前就会显示限制说明：Kiana 无法观测或约束它发起的付费调用，对话结束后仍可能产生费用，可用停止入口结束进程。结束时（终态通知）也会再次显示「仍可能产生费用」，不会显示「已停止计费」或「0 元」。本地预览/服务命令在启动前说明它不调用付费模型，对话结束后不会被自动终止。

## 主轮结束时的收尾检查

主轮正常结束后，收尾检查把关联到本轮或整个会话的后台任务分成三类，并同时给出许可、剩余额度和停止入口：

- **仍在运行**：不产生模型费用的本地任务（例如本地预览服务）。
- **已开始的调用在收尾**：主轮结束前已经启动、仍可能产生费用的后台调用。
- **还允许启动新的付费调用**：是或否，由当前策略、许可截止时间和剩余额度共同决定。

收尾摘要同时列出当前策略、许可窗口、许可截止时间（Unix 毫秒）、剩余额度、停止入口、按调用去重后的回执，以及外部/未知命令的限制说明。没有绑定可计量 Work 预算时，剩余额度显示为「未知（没有绑定可计量的 Work 预算；未知不等于没有费用）」，不会当成 0。

## 三种收尾策略

| 策略 | 对已开始的付费调用 | 对新的付费调用 | 许可窗口 |
| --- | --- | --- | --- |
| 继续（`continue`） | 继续运行 | 允许；可设置截止时间，到期后不再允许 | `Open`，或带 `expires_at_ms` 的 `Until` |
| 做完已开始的，别再开新请求（`finish_started`） | 继续运行到完成，结果与回执保留 | 受管入口拦截 | `UntilStartedCallsFinish` |
| 停止（`stop`） | 取消可能产生费用的运行中任务 | 受管入口拦截 | `Stopped` |

主轮刚结束、用户还没选择时，许可窗口是 `AwaitingChoice`：暂不允许启动新的付费调用，已开始的调用继续收尾。

受管入口在打开输出文件、写任务记录之前检查收尾策略：被拦截的启动不会创建后台任务记录，也不会执行命令；`bash` 后台工具会返回明确错误。`local_only` 命令永远不被收尾策略拦截。用户选择「停止」时只取消仍可能产生费用的任务，本地预览服务保持运行，需要时通过停止入口显式取消。

新一轮对话或用户继续对话后，可以清除当前会话的收尾策略，恢复允许新的付费调用。

## 扣费回执与去重

每次后台调用生成一条扣费回执，字段分开记录：

- `call_id` / `task_id`：同一次调用的标识，回执按它去重；
- `started_at_ms`：启动时间（Unix 毫秒）；
- `finished_at_ms`：结束时间（Unix 毫秒），未结束时为空；
- `charge_source`：扣费来源；
- `usage`：该调用自身的 token 用量；
- `estimated_cost_usd`：估算费用，未知时为空；
- `output_path`：输出文件路径。

同一 `call_id` 的重复回执只合并启动时间（取更早）、结束时间（取更晚）、更明确的扣费来源和终态，不会重复计一次调用，也不会累加费用。回执簿合计只对已知估算费用求和，并单独列出费用未知的调用次数。

外部自带凭据和未知命令的费用说明固定为「费用未知（仍可能产生费用）」；即使上游上报了 `0` 或没有估算费用，也不会显示「0 元」或「已停止计费」。本地命令的回执写明「本地命令，不调用付费模型」。

## 剩余额度

Work 预算状态提供剩余额度：`limit_usd - spent_usd - reserved_usd`，并对浮点噪声归零，结果不会小于 0。剩余额度大于 0 才允许新的付费调用。启动新的付费调用前，同时检查收尾许可窗口和剩余额度：许可窗口不允许或额度用尽都会拒绝。没有绑定 Work 预算时剩余额度为未知，不等于 0；相关字段和用量查看见[用量、额度与扣费回执](usage.md)。

## 停止入口

收尾摘要里的停止入口包含当前可停止的任务 id，并给出两种操作方式：

- 模型调用 `cancel_background_task` 工具，或宿主调用 `AgentSession::cancel_background_task` 取消指定任务；
- `/tasks` 目前只列出后台任务（`-p` 文本模式输出列表），TUI 里还没有接入查看输出或停止任务的交互面板。

停止入口列出所有非终态任务（包括本地预览服务），因此本地预览服务虽然不会被「停止」策略自动终止，仍可从这里手动关闭。

## 当前入口

收尾选择目前通过后台任务运行时接口提供：`begin_closeout` 进入等待选择并返回摘要，`apply_closeout` 应用「继续 / 做完已开始的 / 停止」并返回摘要，`closeout_summary` 只读查看当前摘要，`clear_closeout` 清除会话策略。终端界面的收尾选择提示还未接入。

## 定时任务

定时任务可以先运行一个受管脚本判断有没有新情况，脚本明确说没有变化时不调用模型。脚本是可执行文件，放在定时任务根目录下的 `scripts/` 里，任务用 `script` 字段填写文件名；沙箱限制见[沙箱](sandbox.md#cron-受管脚本)。

### 脚本输出约定

脚本向标准输出写 JSON 对象，并带上 `decision` 字段：

| 字段 | 取值 | 含义 |
| --- | --- | --- |
| `decision` | `"wake"` / `"skip"` | `skip` 表示没有变化，不调用模型；`wake` 表示需要模型处理 |
| `payload` | 字符串或 JSON 对象 | 仅 `wake` 时生效，模型只收到这份内容，而不是整段脚本输出 |
| `finish` | bool，默认 `false` | `true` 表示本次执行后结束任务 |
| `reason` | 字符串，可选 | 记录到执行历史和停止通知里的原因 |

例如：

```json
{"decision":"wake","payload":{"pr":"123","title":"修复登录"},"reason":"有新评论"}
```

- 脚本输出不是符合约定的 JSON 对象（例如普通文本、缺少 `decision` 或 `decision` 不是 `wake`/`skip`）时，保持原有行为：整段输出作为 `script_output` 交给模型。
- `skip` 不调用模型，但会写一条执行记录：`status` 为 `completed`，`outcome` 为 `skipped_no_change`，`reason` 为脚本给的 `reason`，没给时记为「已检查，无变化」。
- `wake` 时模型拿到的 `<managed-script-output>` 只包含 `payload` 的内容；没有 `payload` 时为空。
- 脚本非零退出、超时仍按失败处理；标准输出超过上限时按原有上限截断，并且不解析约定 JSON，按原有截断结果交给模型或报失败。

### 任务状态目录

每个任务有一个可写状态目录：定时任务根目录下的 `state/<任务 id>`。调度器启动脚本前会创建并校验该目录，通过环境变量 `KIANA_CRON_STATE_DIR` 把绝对路径传给脚本；脚本可以在这里保存上次检查结果和排重记录。除这个状态目录外，受管脚本仍然只能读取工作目录，不能写入工作目录，也不能联网。状态目录随定时任务数据目录一起创建为私有目录。

### 结束条件与状态原因

任务除了 `enabled = false` 的手动暂停，还可以设置结束条件：

- `deadline`：截止日期或时间，接受 Unix 秒或 ISO 8601 日期/时间字符串；到点后任务停止。
- `max_runs`：运行次数上限，每执行一次（包括脚本判断跳过）计数一次，达到后停止。
- 脚本返回 `finish: true`：本次执行后停止。

任务停止时会把 `enabled` 置为 `false`、清空 `next_run_at`，并记录状态与原因：

| 状态 | 原因 | 触发 |
| --- | --- | --- |
| `paused` | `user_paused` | 用户手动停用 |
| `paused` | `consecutive_failures` | 连续失败达到 3 次 |
| `finished` | `deadline_reached` | 到达 `deadline` |
| `finished` | `max_runs_reached` | 达到 `max_runs` |
| `finished` | `script_finished` | 脚本返回 `finish: true` |
| `finished` | `one_shot_completed` | 一次性任务完成 |
| `finished` | `missed` | 一次性任务错过槽位 |
| `failed` | `script_failed` | 最近一次执行失败 |
| `failed` | `unknown` | 执行结果未知 |

停止通知只发一次：任务记录里的 `stop_notified` 标记保证同一个停止原因不会在后续 tick 重复通知；手动停用和一次性任务正常完成不额外通知。旧格式任务没有这些新字段时按 `status = active`、`run_count = 0`、`consecutive_failures = 0` 处理，不需要改配置也能继续运行。

### 连续失败自动暂停

脚本非零退出、超时、无法启动，或模型回合失败，都算一次执行失败。失败后任务记录 `last_error` 并增加 `consecutive_failures`；成功执行一次会清零。连续失败达到 3 次时，任务自动暂停（`enabled = false`，`status = paused`，`status_reason = consecutive_failures`），并通知用户一次。之后调度器不再运行该任务，也不会重复通知。重新启用任务时，`consecutive_failures` 保留到下次成功执行。

### 建任务时试跑

试跑接口接收两个样例：一个应当叫醒（`wake`）的输入和一个应当跳过（`skip`）的输入。每个样例各运行一次脚本，使用独立的临时状态目录（位于 `state/` 下，跑完清理），并通过环境变量传入样例：

- `KIANA_CRON_DRY_RUN_SAMPLE`：样例名称；
- `KIANA_CRON_DRY_RUN_CONTEXT`：样例的输入或上下文。

结果返回每个样例实际得到的 `decision`、`payload`、`finish`、`reason` 和是否与预期一致，不调用模型，也不改动任务真实状态目录。当前入口是后台任务运行时接口 `SessionJobDispatcher::dry_run_samples`；终端里建任务的交互试跑入口尚未接入。非交互调用可以跳过试跑。

## 相关页面

- [会话、分支与恢复](sessions.md)
- [内置工具](tools.md)
- [用量、额度与扣费回执](usage.md)
- [子代理](subagents.md)
- [沙箱](sandbox.md)
