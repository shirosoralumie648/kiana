# 在多台设备上使用同一个管家

下面用一台工作机和一台笔记本演示。工作机持有项目和模型配置。笔记本负责交代任务、处理审批、查看回执。两端都先[登录同一个账号](cloud.md)，各用独立的设备名。

## 让工作机接单

进入工作机上的项目目录，先用本机 Agent 验证模型能正常工作。以下示例要求项目根目录已有 `README.md`。

```sh
kiana login --device-code --name Builder
kiana work link gallery
kiana daemon --executor --allow-root . --project gallery
```

让进程保持在线。默认只读。需要修改文件时，按[执行者说明](daemon.md#在另一台电脑上接单)在受信任目录里单独开启写入、执行或联网能力。项目别名由工作机登记。其他设备无法传一个路径让它直接打开。

## 从笔记本交代任务

```sh
kiana login --device-code --name Laptop
kiana config set pm.location cloud
kiana work -p "请在 Builder 的 gallery 项目检查 README.md 是否存在"
kiana work
```

- 在 **F1 对话** 里输入 `进度`、`有哪些项目` 或 `@gallery 请检查 README.md 是否存在`。多项独立任务可以分行写，每行用 `@项目名` 开头，最多四行。消息默认只读，`/write ` 和 `/exec ` 前缀分别请求写入或执行。
- **F2 进行中** 显示工单和验收条件。**F3 需要你** 的派工候选行会列出每条条件能否自动验收，也可以挑设备、补充验收条件或处理审批。支持鼠标、Tab、方向键和 Enter。按第二次 Enter 才会提交决定。请先核对任务、工具及操作内容。看不全时扩大窗口或运行 `kiana work pm status --json`。
- 也可在工作机上执行 `kiana config set pm.location cloud` 后打开 `kiana work`，会看到同一条对话和回执。Ctrl+D 退出终端。已派出的任务继续运行。

PM 优先采用指定的设备，在符合项目、在线状态和权限条件的候选中选出唯一一台。指定的设备离线、能力不足、项目不明确或同名时，先向你确认。不会自行换到另一份项目副本。可以用 `kiana work pm prefer gallery` 设置账号默认项目，传 `-` 清除。

## 用手机或电脑浏览器操作

当终端的 `pm.location` 为 `cloud` 时，运行 `kiana work --web` 获取账号服务的 `/pm` 地址。用同一账号登录。浏览器可以直接打开这个地址，笔记本上的终端可以关闭，负责执行的工作机仍需在线。手机浏览器菜单可将页面添加到主屏幕。

1. 在“对话”中输入目标。在发送框左下角挑项目、设备和权限，填写要检查的内容。提高权限时先核对本次派工，再确认发送。发送成功后恢复只读。
2. 在“进行中”查看项目、执行状态和工单编号。设备无法确定时，进入“需要你”选择一台并确认。
3. 设备发来审批时，先点“允许一次”或“拒绝”。看完确认页里的工具、操作、权限、有效期和请求编号，再点下方确认。内容较长时需要滚动到底。两端同时打开同一请求时，先到的有效决定生效。
4. 在“记录”核对结果。项目端有无法确认的检查时，会在“需要你”中提示复核。点右上角设置按钮可更换默认项目、选择账号的托管对话模型或退出登录。

### 通知和隐私

- 通知默认关闭。服务管理员[配置 Web Push](../../../cloud/README.md#浏览器推送)后，打开管家设置，点“开启浏览器通知”，再允许系统权限。部分手机需要从主屏幕打开工作台才能申请权限。
- 审批、验收通过或需要复核时，通知只显示类别。点通知进入对应列表。浏览器厂商可以获知推送时间。网络不通或系统限制后台通知时，请以登录后的工单清单为准。
- 浏览器会话为八小时，超时后清空页面。订阅绑定这次登录。退出后需要重新选择是否开启通知。公共设备请主动退出。
- 云端页面只连接账号服务的 PM。`pm.location=local` 下的[本机网页工作台](personal-desk-web.md)通过临时链接访问。自托管 PM 的客户端在各自的终端配置服务地址。

## 在脚本里等待和审批

```sh
kiana work pm send "检查项目说明" --project gallery --device Builder \
  --accept "file:README.md exists" --wait --json
kiana work pm status --json
```

`--wait` 和 `work -p` 最多等待 120 秒。需要选择设备、出现审批或任务结束时提前返回。查看 `tickets` 内的 `state`、`attention`、`choices` 和 `approvals` 确定下一步。命令成功代表成功访问了管家。只有 `accepted` 表示已取得执行设备的验收回执。无法自动确认的目标进入 `needs_review`，请回项目复核。

从结果中复制对应的 `taskId` 与 `requestId`，只执行与你的决定相符的一条命令。

```sh
kiana work pm choose TASK_ID Builder gallery
kiana work pm choose TASK_ID Builder gallery --accept "file:README.md exists" --confirm
kiana work pm approve TASK_ID REQUEST_ID --confirm
kiana work pm deny TASK_ID REQUEST_ID "请先说明用途"
kiana work pm cancel TASK_ID
```

`approve` 默认允许一次。仅当卡片明确提供工单级许可时才可以另外传 `--ticket`。决定过期或已被其他客户端处理后，刷新状态。取消无法撤回已经发生的改动。任务默认一小时到期，可用 `--timeout` 指定 30 至 604800 秒。断线后先检查现有工单，重复发送新命令会新建工单。

## 可选的对话模型

在网页的 **管家设置 → 管家规划模型** 选择支持 Chat Completions 的[托管模型](models-and-providers.md#使用账号中的托管模型)，或运行 `kiana work pm model 模型编号`。设置在同一账号内同步。运行 `kiana work pm model -` 可随时关闭。

未选择模型时，PM 保留固定问答和按项目、设备、验收条件派工的规则：

- **只读工单**（默认只读且没有明确的写文件、执行动作）：未填验收条件时自动用 `run_answered:non_empty`（执行成功并给出非空回答），机器可直接验收，满足回执核验后工单自动变为 `accepted`。若回复本身为空或缺少可核验回执，仍会进入 `needs_review`。
- **写入或执行类工单**（`access` 为 `write`/`execute`，或只读指令中明确要求写文件、修改、创建、删除、运行命令等）且未给验收条件：工单停在派工前，进入 `needs_criteria`（`queued`、未派设备、不发派工帧），PM 请你补 1–8 条验收标准。可在网页“需要你”卡片里逐行输入后点“补条件后派给 …”，或在终端 F3 选“补验收标准并派给 …”按 Enter 输入，也可运行 `kiana work pm choose TASK_ID 设备 项目 --accept "条件" --confirm`（每条 `--accept` 一项）。补条件必须带确认（`confirmed`），条件写入后才会派出；派工卡上的 `criteriaAuto`（网页列表项和终端 F3 的“自动验收/需人工核对”标注）会提前告诉你每条条件能否自动通过。

### 一句话交代两个项目

在两台已登录的电脑上分别登记 `gallery` 和 `billing`。启动执行者时可以用 `--project-description` 说明项目用途。这里的别名必须已经登记，简介由你主动填写，请避开密钥、个人信息和本机路径。

```sh
# 相册项目的工作机
kiana work link gallery
kiana daemon --executor --allow-root "$PWD" --project-description "gallery=相册网站"

# 账单项目的工作机，需要能运行测试的沙箱
kiana work link billing
kiana daemon --executor --allow-root "$PWD" --allow-write --allow-execute --project-description "billing=账单服务"
```

启用规划后，直接输入“检查 gallery 的 README，再跑一下 billing 的测试”。管家可以一次提出 1 到 8 张工单。打开 **需要你**，逐张查看目标项目、建议设备、读写与执行权限、联网需求、验收条件和建议理由。先点选设备，再核对确认。终端里用 F3 查看，选择一行后按两次 Enter。命令行也可以操作。

```sh
kiana work pm send "检查 gallery 的 README，再跑一下 billing 的测试" --json
kiana work pm status
kiana work pm choose TASK_ID DEVICE_ID gallery --confirm
kiana work pm choose OTHER_TASK_ID OTHER_DEVICE_ID billing --confirm
```

- 所有模型提案默认都需确认。选择网页里的“只读提案 → 自动派工”或运行 `kiana work pm auto-read on`，可以自动派发目标明确、权限满足的只读任务。用 `kiana work pm auto-read off` 恢复。写入、执行或联网的提案始终先等确认。设备仍可能针对具体操作另发审批。
- 你指定的设备优先。建议的设备离线、未登记该项目或权限不足时，工单会停在“需要你”，保留原因。项目有歧义时只展示匹配候选。确认时会重新核对设备，不能用旧卡绕过权限变化。两份结果分别验收。
- 规划消耗账号额度。模型会收到本次请求、最近 8 条对话的截取、6 项工单摘要以及最多 48 项在线登记信息，包括项目别名、可选简介、设备编号、设备名与可用权限。每项工作的本地模型和工具仍由执行设备配置。
- 显式以 `@项目` 开头、已经给出验收条件或查询内置进度时沿用原来的规则，跳过模型。规划期间账本改变时应先刷新，避免重复派工。

## 自托管 PM

在常驻服务器上登录同一账号，使用专用设备身份。

```sh
kiana login --device-code --name "Personal PM"
kiana host pm --listen 127.0.0.1:8788
```

服务只监听回环地址。来自其他机器的客户端可以通过可信 HTTPS 反向代理转发 `/api/pm` 和 `/api/pm/identity`，保留请求正文和 `X-Kiana-PM-Grant` 请求头，不记录正文和授权头。也可以通过 SSH 将端口转到本机。每个客户端指定同一个地址。

```sh
kiana config set pm.location http://127.0.0.1:8788
kiana work pm status
```

此部署仍使用账号登录和中继。客户端凭据只发往登记时的账号服务，自托管 PM 通过绑定设备和本次请求的短时一次性凭证验证调用。账号服务和自托管服务器都必须可信。仅使用时有效的授权不能让 PM 在服务器本地执行项目命令。

## 数据和切换

- 云端 PM 的对话、偏好、工单和审批由账号服务保存。自托管 PM 使用服务器用户目录下的 `account-pm`。这两种部署各有一份账本，切换地址不会搬迁数据。活跃快照最多包含最近 64 条对话和 48 张工单，同时运行或待选择的工单最多 12 张。Cloud 另保留按行归档的历史；自托管账本仍按容量滚动清理。
- 账号服务可读取派工内容、设备信息、审批摘要和回执。模型密钥、现场文件内容和工具输出留在执行设备。填写目标、验收条件和审批理由时请避免敏感信息。这条链路与[加密会话备份](backup.md)分开。
- `kiana config set pm.location local` 返回默认的[本机 Work](agent-and-work.md)。项目内的设置不能重定向个人管家。`work link`、`work take` 和项目账本命令始终操作本机。切换 PM 不会转换本机档案，也不会停止另一端已发出的任务。

### 云端历史与工单详情

云端管家在发送时立即显示待提交消息。规划尚未提交时可用「停止规划」阻止派工。若确认已进入下一阶段，先查看工单和设备状态。
浏览器可以用当前标签页保留未发送草稿，草稿按登录账号隔离。在共享设备上关闭「本次浏览器会话保留未发送草稿」。

打开「历史与搜索」可按关键词、项目、设备、时间和工单状态查找，有更多记录时可向前加载。
「导出对话」下载 NDJSON，每行是一条历史消息。「清空对话」会停止尚未完成的规划并清除已保存的历史消息。
已经建立的工单、审批和验收证据继续保留。只对尚未分配设备的工单提供批量取消。

工单详情展示宿主记录的时间线和设备提供的验收结果。当时没有记录的步骤会注明缺失。
审批决定历史只显示已记录的来源、设备、工具和决定。执行日志及项目文件仍须在执行设备查看。
在失败、取消或待复核的工单上，可展开「按原要求或编辑后重派」编辑要求和验收条件，再手动选择设备确认派工。
后台刷新（包括工作台版本号变化）时保留未提交的重派草稿、面板展开状态和正在编辑的位置。
原任务或权限变化时会作废已打开的确认并列出差异，草稿保留供核对；「取消编辑」恢复为最新工单内容。
草稿只保存在当前页面内存中，不跨刷新持久化。切换账号、权限被撤销或工单不可见时会清空界面和草稿；提交仍按最新工作台版本校验。
长历史归档已接入 Cloud。旧版本裁剪掉的记录无法恢复，现有本地管家保持原有保留规则。
