# Daemon 事件服务（`--serve`）

本页介绍终端事件服务。VS Code 扩展直接在集成终端启动 `kiana --app agent` 或 `kiana --app work`，不需要启用本服务。`--serve` 面向需要订阅会话事件或使用配对控制协议的外部客户端。跨进程继续同一项目的规则见[个人 PM 会话](agent-and-work.md#重启和记忆)。

`kiana --serve` 在本机发布一个会话的事件。客户端可用 SSE 或 WebSocket 订阅，用 HTTP 获取落盘事件。添加 `--serve-control` 开启配对及 WP21 v3 控制。

## 在另一台电脑上接单

先按[账号与设备](cloud.md)登录，再进入拟开放的项目。先用只读模式检查派工链路。

```sh
cd ~/projects/gallery
kiana work link gallery
kiana daemon --executor --allow-root . --project gallery
```

执行者在前台运行，只主动连接登录时的中继。需要无人值守时，可将同一条命令交给系统的用户服务管理器，并设置正确的工作目录。一个用户配置目录只能启动一个执行者。同一设备的 `kiana connect` 和执行者共用一个中继连接，请只启动其中一个。

新开一个终端管理接单。

```sh
kiana daemon status
kiana daemon status --json
kiana daemon pause
kiana daemon resume
kiana daemon stop
```

- `status` 显示连接状态、已开放的别名、执行者使用的模型（“执行者使用 X 模型”）、就绪状态、最近工单编号和错误。待补报表示回执还没得到中继确认。
- `pause` 立即拒绝新派工，已接的工单继续执行。暂停状态在重启后保留。用 `resume` 解除暂停。
- `stop` 或 Ctrl+C 会中断尚未完成的执行。中断后到项目目录用 `kiana work portfolio` 核对账本。进程退出或网络中断不会触发自动重做，必要时用 `kiana work reconcile <工单号>` 在现场核对结果。
- 一个项目一次执行一张工单，同一执行者最多同时处理四个项目。临时会话、禁用配置的会话和离线会话不能启动接单。

### 启动自检与就绪状态

执行者启动时会先用当前设置检查模型和凭据（默认渠道、默认模型、是否过期），再检查允许目录；开启 `--allow-execute` 时还会检查沙箱。未通过时终端会打印中文原因和修复命令，例如：

- 没有可用模型：用 `kiana config set defaultProvider <渠道名> --string --scope user` 和 `kiana config set defaultModel <模型名> --string --scope user` 设置默认模型。
- 模型鉴权失败：用 `kiana auth login --provider <渠道名>` 重新登录模型渠道。
- 允许目录不可用或不可写：检查 `--allow-root` 指向的目录和 `--allow-write`。
- 沙箱启动失败：检查沙箱是否可用（例如安装 bubblewrap）和 `KIANA_SANDBOX` 设置，修复后重启执行者。

未就绪时执行者仍会连上中继，但不上报可接单的项目，云端设备列表显示“未就绪”，暂不接单。模型、凭据和允许目录修复后执行者会自动重新检查并恢复就绪，无需重启；沙箱问题修复后需重启执行者。

每次接单前还会再检查一次模型、凭据和允许目录。凭据过期或模型被删时执行者拒绝接单并回报“设备未就绪：模型鉴权失败”等原因，工单留在“需要你”，可以换一台设备重新派工。同一张单在设备恢复就绪后重新派给同一设备也会重新检查。

执行者使用设备当前的默认渠道和模型。修改默认设置后不用重启执行者，下一张单就会使用新模型：

```sh
kiana config set defaultProvider <渠道名> --string --scope user
kiana config set defaultModel <模型名> --string --scope user
kiana daemon status
```

### 失败原因分类

执行失败或需要复核时，回执会带一个固定原因类别和固定中文文案：模型鉴权失败、没有可用模型、沙箱启动失败、超时、验收条件无法检查、允许目录不可用、允许目录不可写。只回传类别和固定文案，不回传项目内容或模型服务返回的原始报错。管家对话、终端和网页设备页都会显示原因。

### 接单权限

可以重复指定 `--allow-root` 和 `--project`。省略项目名时列出允许目录下已登记的所有项目。执行者会定期重扫已登记项目，新增 `kiana work link` 登记后无需重启执行者即可接单。可用 `--project-description 'gallery=相册网站'` 向账号规划模型提供项目简介。每个本次开放的已登记别名可填写一条，可重复该选项为不同项目填写。简介须非空，UTF-8 最多 256 字节，不含控制字符。它会随项目能力发布给账号服务。

远端派工使用项目别名、目标、验收标准和所需能力。每次接单会重新核对目录身份、项目章程、执行权限和预算，再通过现有的 Work 接单流程启动项目会话。

| 需要的操作 | 启动选项 |
| --- | --- |
| 读取、列目录和搜索 | 只指定允许目录即可 |
| 编辑或新建文件 | 添加 `--allow-write` |
| 请求执行命令 | 添加 `--allow-write --allow-execute` |
| 允许执行命令时使用网络 | 再添加 `--allow-network` |

这些选项限制可用的工具。项目权限、审批和沙箱仍然生效。命令执行需要可用的系统沙箱，写入范围和联网限制必须符合本次派工。审批卡与工单和实际操作绑定，已过期、已答复或属于另一工单的决定不会被采用。

派工目标、验收标准、脱敏审批卡及汇总回执会通过账号服务。请只连接可信的服务，避免把凭据写入任务。项目原始对话和工具输出留在执行设备。项目模型仍会按本机配置处理工作内容。确认完成以工单账本上的独立验收为准。

## 常驻终端与 SSH 续接

当最长终端名需要短路径目录时，`kiana terminal --list` 也检查原来的主目录，以列出按较短名称创建的会话；旧目录不安全或无法读取时会提示并跳过，仍列出短路径中的会话。

在 Linux 或 macOS 主机上，普通 `kiana` 默认就在常驻终端里运行：在项目目录直接运行 `kiana` 即可，关掉窗口或 SSH 断线后任务继续。重新在同一个项目目录运行 `kiana`，会提示「上次的任务还在进行（<项目>，<状态>，已运行 <时长>），按 Enter 接上；Ctrl+C 退出（后台保留）」。自动会话名按项目根目录生成，形如 `auto-<16 位十六进制>`。套接字路径接近系统上限时，连接文件会改放到 `$XDG_RUNTIME_DIR/kiana`，没有可用的运行时目录时使用 `/tmp/kiana-<用户号>`，两个目录都会检查为当前用户独占的 0700 目录。常驻终端因目录权限、路径长度或其他本地原因启动失败时，Kiana 会说明原因并继续打开普通会话；也可以设 `KIANA_KEEP_ALIVE=0`（或 `false`/`off`）直接关闭自动常驻。Windows 不支持常驻。

也可以显式启动一个命名的常驻终端。第一次启动会在本机创建一个名为 `dev` 的常驻终端。加上 `--work` 可以从管家标签开始。

```bash
kiana terminal --name dev
```

按 `Ctrl+]` 分离，或直接断开 SSH。Agent 和 Work 都留在原主机，正在生成的回答会继续。常驻终端里的任务和命令不随客户端断开而终止。重新登录同一台主机的同一系统账户后，运行下面的命令。若使用一行 SSH 远程命令，需要给 SSH 加上 `-t`。

```bash
kiana terminal --name dev --attach
```

- `--attach` 找不到原会话会报错。去掉它会在名称空闲时新建。省略名称时使用 `main`。离线启动的终端要以相同的离线设置接回。
- `kiana terminal --list` 列出后台终端：名称、项目、状态（在做 / 等你确认 / 做完了 / 空闲）、已运行多久、最近活动、是否已连接，并给出接上和停止的命令。`kiana terminal --stop --name <名称>` 停止它并清理进程组；5 秒内没停会报错，没有这个终端也报错。元数据在 `~/.kiana/agent/terminals/<名称>.json`（目录 0700、文件 0600），等待批准时状态显示「等你确认」，不会自动批准。
- 一次只允许一位客户端连接。换机器前先分离。输入为空且没有弹窗时按 `Ctrl+D` 会结束整个终端和两个标签；在常驻终端里，只要还有未完成的事（在跑的任务、工具审批卡、项目审批卡等），按 `Ctrl+D` 会问「在后台继续」「停止」「取消」，有工具审批卡或项目审批卡时也先出这个三选一。仅想离开时请用 `Ctrl+]`。
- 连接只经过本机用户独占目录下的 Unix 套接字，服务端核对系统用户。不会额外开放 TCP 端口。常驻进程保留上一次完整画面用于重绘，画面和输入流不另存为文件。正常会话日志仍按原配置保存。
- 主机重启、会话进程被杀、服务器在注销时清除用户进程都会中断任务。需要保存历史时请用 `/resume` 查看会话。关机、休眠和崩溃还不能完整区分。
- 普通 `kiana` 的自动常驻会话在断开且两个标签都没有任务、审批或草稿时，空窗口会在 5 秒内退出。若已完成任务，从断开和任务完成两件事都发生时开始计算空闲时间，默认 30 分钟后结束。可在启动前设置 `KIANA_TERMINAL_IDLE_TIMEOUT_SECS`（秒），设为 `0` 会在任务完成且没有客户端时立刻开始退出。会话照常保存，可用 `/resume` 或 `kiana --continue` 续接。运行中的任务、待确认事项和未提交的草稿会继续保留。旁路面板里的临时对话保存在内存中，断开后可续接，直到你关闭旁路。显式命名的常驻终端仍可用 `kiana terminal --stop --name <名称>` 结束。
- 下文的 `--serve` 提供事件订阅和控制接口，常驻终端无需启用它。

## 启动

```bash
kiana --serve --serve-addr 127.0.0.1:8787
```

默认绑定 `127.0.0.1:0`，由系统选择可用端口。可指定数字 loopback 地址和端口，例如 `127.0.0.1:8787` 或 `[::1]:8787`。服务拒绝非 loopback 地址，并检查请求的 Host 和 Origin。

启动时 stderr 会打印监听地址和 bearer。默认用系统随机源生成 32 字节并以十六进制显示。显式指定 `--serve-token` 可覆盖，空串仍触发自动生成。收到 Ctrl-C 后正常关闭。无 TTY 时可启动事件服务，提交模型请求仍需模型与凭据。 [CLI 源码](../../../crates/kiana-coding-agent/src/app/background.rs)

## 事件端点

| 方法与路径 | 用法 |
| --- | --- |
| `GET /healthz` | 返回 `ok`，免凭据 |
| `GET /events/latest?limit=N` | 使用 `Authorization: Bearer <token>` 获取最新 durable 事件。默认 200 条，上限 10000 |
| `POST /events/ticket` | 使用同一个 bearer，发送空请求体，返回 `ticket` 和 `expires_in_seconds` |
| `GET /events` | 用 bearer 请求头或 `?ticket=<ticket>` 订阅 SSE 或升级到 WebSocket |
| `POST /pair` | 在 `--serve-control` 模式下以配对码建立控制会话 |
| `POST /rpc` | 用配对会话发送 WP21 v3 请求，首个方法为 `hello` |

```bash
ADDR=http://127.0.0.1:8787
read -rsp 'Daemon bearer: ' KIANA_DAEMON_BEARER
printf '\n'
curl -fsS "$ADDR/healthz"
curl -fsS -H "Authorization: Bearer $KIANA_DAEMON_BEARER" "$ADDR/events/latest?limit=20"
curl -fN -H "Authorization: Bearer $KIANA_DAEMON_BEARER" "$ADDR/events?since=0"
```

浏览器的 `EventSource` 和 WebSocket 可先向 `POST /events/ticket` 发送 bearer 请求，再连接 `/events?ticket=<ticket>&since=<seq>`。票据有效期为 30 秒且只能使用一次，并绑定签发时的来源 IP 和 Origin。重连前须重新申请。使用 `?token=` 传递 bearer 的请求会被拒绝。 [事件路由](../../../crates/kiana-server/src/daemon.rs) · [票据校验](../../../crates/kiana-server/src/daemon/security.rs)

使用 curl 可检查票据签发。浏览器客户端发出签发和订阅请求时使用同一个 Origin。

```bash
curl -fsS -X POST -H "Authorization: Bearer $KIANA_DAEMON_BEARER" "$ADDR/events/ticket"
```

## 配对与控制

以 `kiana --serve --serve-control --serve-addr 127.0.0.1:8787` 启动，读取 stderr 中的配对码。向同一个 loopback 地址的 `POST /pair` 发送 `Content-Type: application/json`、同源 `Origin` 和 `{"code":"<pairing-code>"}`。保存响应 JSON 中的 `client_id` 和响应设置的会话 cookie。事件订阅使用独立的 bearer 或票据。

向 `POST /rpc` 发送 JSON 请求时，携带配对获得的会话 cookie、以 `client_id` 为值的 `X-Kiana-Client` 头部，以及与 daemon 同源的 loopback `Origin`。先用 `hello` 协商 `v = 1` 与 `schema_version = 3`，再调用声明的控制方法。配对码有效期为 60 秒且使用一次即失效。初始控制会话有效期为 15 分钟。 [控制协议实现](../../../crates/kiana-server/src/daemon/control.rs) · [WP21 方法及握手定义](../../../protocol/manifest.json)

## 事件、续传与落盘

会话事件将载荷中的事件种类发布为信封的 `type`。例如 `message_update` 会生成同名 SSE `event:` 和 WebSocket 消息类型。 `message_update`、`tool_execution_update` 和 `bash_execution_update` 进入 volatile 通道。其余会话事件进入 durable 通道，写入 `<agentDir>/daemon-events/<session-id>.jsonl`。

```json
{"seq":42,"channel":"volatile","type":"message_update","data":{"type":"message_update"}}
```

SSE 通过 `id:`、`event:` 与 `data:` 传送同一信封。WebSocket 每条消息包含一个 JSON 对象。连接初始收到 `server.connected`，SSE 活跃期间可收到 `server.heartbeat`。

记录已消费的序号，在 `/events?since=<seq>` 或 SSE 的 `Last-Event-ID` 中提交，以补放后续 durable 事件。`/events/latest` 返回 `events`、`since` 及 `has_more`。接收 `server.gap` 后可重新取最新页，再从该页的 `since` 续传。 [事件传输](../../../crates/kiana-server/src/daemon/transport.rs) · [故障排查](troubleshooting.md#daemon-返回-401)
