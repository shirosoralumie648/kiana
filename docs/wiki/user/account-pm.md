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
- **F2 进行中** 显示工单和验收条件。**F3 需要你** 可以挑设备或处理审批。支持鼠标、Tab、方向键和 Enter。按第二次 Enter 才会提交决定。请先核对任务、工具及操作内容。看不全时扩大窗口或运行 `kiana work pm status --json`。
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
kiana work pm approve TASK_ID REQUEST_ID --confirm
kiana work pm deny TASK_ID REQUEST_ID "请先说明用途"
kiana work pm cancel TASK_ID
```

`approve` 默认允许一次。仅当卡片明确提供工单级许可时才可以另外传 `--ticket`。决定过期或已被其他客户端处理后，刷新状态。取消无法撤回已经发生的改动。任务默认一小时到期，可用 `--timeout` 指定 30 至 604800 秒。断线后先检查现有工单，重复发送新命令会新建工单。

## 可选的对话模型

默认按项目、设备、验收条件和内置问答处理，不调用云端模型做规划。项目执行仍使用工作机自己的模型。要开放自由对话，可以从[账号的托管模型列表](models-and-providers.md#使用账号中的托管模型)选择支持 Chat Completions 的模型，运行 `kiana work pm model 模型编号`。该选择对使用这份管家的所有客户端生效，消耗账号额度。运行 `kiana work pm model -` 关闭。

规划会把本次问题、最多八条近期对话的截取、六项工单摘要及在线项目别名交给所选模型。明确使用 `@项目`、提供验收条件或查询内置进度时跳过规划。模型只能建议答复或验收条件。设备、权限、审批和验收结果由服务与实际执行者校验。规划期间状态变动时可能要求刷新。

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

- 云端 PM 的对话、偏好、工单和审批由账号服务保存。自托管 PM 使用服务器用户目录下的 `account-pm`。这两种部署各有一份账本，切换地址不会搬迁数据。对话最多保留最近 64 条，工单最多 48 张，同时运行或待选择的工单最多 12 张。历史还会按容量滚动清理。
- 账号服务可读取派工内容、设备信息、审批摘要和回执。模型密钥、现场文件内容和工具输出留在执行设备。填写目标、验收条件和审批理由时请避免敏感信息。这条链路与[加密会话备份](backup.md)分开。
- `kiana config set pm.location local` 返回默认的[本机 Work](agent-and-work.md)。项目内的设置不能重定向个人管家。`work link`、`work take` 和项目账本命令始终操作本机。切换 PM 不会转换本机档案，也不会停止另一端已发出的任务。
