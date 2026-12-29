# 加密备份与跨设备恢复

Kiana 默认关闭备份。打开后，持久终端在会话运行中约每分钟检查一次，正常退出时也尝试保存。第一次会检查已有的持久会话。只想带走某个项目时，请先设置范围，再启用。

## 第一次保存

在[登录账号](cloud.md)的设备上操作。先确认服务地址和账号正确，随后运行以下命令。

```sh
kiana config set backup.enabled true
kiana backup now
kiana backup status
kiana backup key export /安全目录/kiana-recovery.key
```

**离开原设备前，先保管好恢复文件。** 每个账号和服务地址使用独立密钥。恢复文件相当于解密权限，请放到受保护的离线介质或密码管理器里。不要提交到 Git、放进项目产物或粘贴给模型。Unix 上文件权限须为 0600 或更严格。导出不会覆盖现有文件。丢失所有密钥副本后，服务端无法恢复内容。登录令牌不能用来解密。

- `kiana backup status --json` 查看备份 ID、上传分片数、已完整保存的分片数和大小。`--offline` 只显示本机状态。网页控制台的 `/backups` 显示每份完整备份的时间，标题和文件名已加密。
- `kiana backup now` 立即补传。连接中断后可以重复运行。已写入云端但本机没收到确认的分片也能识别。会话追加内容时只上传后续部分。改写旧内容会另存一个版本。
- `kiana config set backup.enabled false` 停止后续上传。已经保存的内容仍可恢复。关闭备份和撤销设备都不会删除云端副本。

## 选择范围

在用户目录的 `settings.json` 中配置。仅全局用户文件可以授权备份。项目配置、远端指令和对话里的提示不能开启备份。离线、临时会话、禁用配置和不保存会话的模式不触发自动上传。

| `backup.scope` | 纳入内容 |
| --- | --- |
| `sessions` | 默认范围。标准会话目录和 Work 工作区中的持久会话，内容由下表决定 |
| `sessionsAndArtifacts` | 上述会话，以及已登记项目与个人工作台的交付文件 |
| `projects` | 只处理 `backup.projects` 中已登记项目的会话与交付文件 |

例如，在项目根目录用 `kiana work link atlas` 登记项目，再将以下内容合并到用户设置中。没有要单独纳入的报告时可以省略 `artifacts`。

```json
{
  "backup": {
    "enabled": true,
    "scope": "projects",
    "projects": ["atlas"],
    "artifacts": ["atlas:docs/report.md"]
  }
}
```

允许产物时，Kiana 收集项目根目录 `deliverables/` 下直接存放的常见文档、图片和源码文件。个人工作台的交付目录在 `<agentDir>/http-daemon/personal-pm/deliverables/`。用 `别名:相对路径` 补充具体文件。工具会拒绝隐藏路径、目录穿越和符号链接等不安全来源。仓库、工作树、凭据、设置、内存中的临时状态、日志和 Work 的审批权限均不整体备份。

## 选择会话内容

`backup.scope` 决定收集哪些会话与产物，`backup.content` 决定每个会话里保留哪些记录。可在启用前分别设置。

| 设置 | 加密前保留的内容 |
| --- | --- |
| `backup.content = text` | 默认保留用户与助手文字、时间、分支关系。已有文本备份可以直接恢复 |
| `backup.content = full` | 另含能配对的工具调用参数、工具返回的文字、成功或失败标记、压缩和分支摘要。每个工具结果最多保留 64 KiB，截断时会标明 |
| `backup.includeThinking = true` | 在任一模式下额外保存模型已经输出且未被隐藏的思考正文。默认关闭，开启 `full` 不会自动开启此项 |

例如，只需要跨设备继续开发时可以这样设置。

```sh
kiana config set backup.content full
kiana config set backup.includeThinking false
kiana config set backup.enabled true
kiana backup now
kiana backup status --json
```

若要连同会话归档一起备份，请将 `backup.content` 设为 `full`，将 `backup.scope` 设为 `sessionsAndArtifacts` 或 `projects`，并选中对应项目。默认的 `text` 或 `sessions` 只传输对应范围内的会话内容。

完整备份只收录该会话已引用且可访问的归档。恢复到新目录或另存副本后，仍能在匹配的会话和 Work 范围内使用原编号。再次备份也会保留已恢复的归属信息。恢复不会授权另一个 Work 或重新启用原项目权限。敏感信息过滤、大小上限和本地文件缺失都可能影响可恢复内容。详见[找回已归档内容](sessions.md#找回已归档内容)。

**完整模式可能包含源代码、命令输出、文件名和摘要中的个人信息。** 上传前会过滤已知密钥、认证头与凭据字段。识别到凭据的文本交付文件会被跳过。二进制文件、非标准格式的秘密和一般个人数据无法保证被识别。完整历史恢复后还可能作为上下文发给新设备选用的模型服务，请先核对数据范围和上游。关闭选项不会删除已上传的版本。

两种模式都排除系统提示、工具授权、未配对的工具调用、模型私有签名、扩展状态、设备层和临时记录。工具历史中的项目路径保存为相对位置，恢复时以运行恢复命令的目录为项目根。恢复不会重跑命令、读取旧文件或创建工作树。源文件和依赖请通过版本控制等方式另行同步。

## 先试还原

换机或正式恢复前，可以先运行试还原。它在隔离临时目录里用真实读取、解密和解析路径检查备份，不改动现有会话、工作目录和正式恢复目录，也不占用正式恢复锁。

```sh
kiana backup restore --dry-run
kiana backup restore --dry-run atlas
kiana backup restore --dry-run <完整会话 ID 或备份 ID>
kiana backup restore --dry-run --json
kiana backup restore --dry-run --map=<备份ID一>=/新电脑/atlas --map=<备份ID二>=/新电脑/garden
```

报告逐项列出每份备份的状态、说明和下一步，并按备份 ID 列出来源项目、拟进入的当前项目目录和会话数。去向是计划，不代表已成功恢复；交付文件仍进入下面说明的恢复目录：

| 状态 | 含义 |
| --- | --- |
| 可恢复 | 已在隔离临时目录中成功读取、解密并解析 |
| 冲突 | 本机已有同名会话或交付文件；正式恢复仍按原规则询问、`--copy` 另存或 `--skip-existing` 跳过 |
| 缺失 | 会话引用的归档未包含在备份中，无法从这份备份找回 |
| 版本不兼容 | 备份由更新版本的 Kiana 写入，当前版本读不了；请先升级 Kiana |
| 无法打开 | 备份损坏或分片不完整，可查看其他完整备份或回到原设备重新备份 |

报告同时列出这份备份未包含的内容（例如只备了文字、没有工具记录、没有会话归档或交付文件，以及始终不备份的定时任务、审批权限、登录凭据、设置与仓库/工作树）和临时文件是否已清理。`--json` 输出 `items`、`destinations`、`notIncluded`、`hints`、`tempCleaned`、`notes`；`destinations` 的 `stream` 是备份 ID，`directory` 是项目目录，`sessions` 是计划会话数。

- 只备了文字：报告提示把 `backup.content` 设为 `full`、`backup.scope` 设为 `sessionsAndArtifacts` 或 `projects` 后在原设备重新执行 `kiana backup now`。
- 本机没有恢复密钥：按提示在原设备执行 `kiana backup key export <新文件>`，通过私密渠道传到本机后执行 `kiana backup key import <新文件>`，再重跑试还原。
- 旧版读不了新数据：按提示升级 Kiana，不要用当前版本直接恢复。

试还原目前会在检查期间同时保留已读取的备份内容，大量大型备份可能占用较多内存；可按备份 ID 分次检查。

试还原不执行历史命令、不启动定时任务、不重发外部请求。即使文件能打开，也不能据此推断外部动作曾经成功，或任务可以直接续跑；正式恢复后仍需自行核对并重新选择。确认报告后，再另行运行 `kiana backup restore` 正式恢复，冲突处理与原来一致。

## 在另一台设备继续

1. 在新设备登录同一服务和同一账号，用私密渠道转移恢复文件。Unix 文件权限过宽时先收紧权限。
2. 进入打算继续对话的项目目录，运行以下命令。

```sh
kiana backup key import /安全目录/kiana-recovery.key
kiana backup status
kiana backup restore --dry-run
kiana backup restore
kiana --app agent
```

`--dry-run` 只检查和报告，不改动本机目录；确认后再运行正式恢复。多个会话备份可能来自不同的同名项目，因此正式恢复在写入前要求选择：终端可选只恢复一个备份、逐项指定已有项目目录，或有意合并到当前目录；取消不会新增会话。项目别名不会自动与本机目录配对。

脚本可按试还原列出的备份 ID 指定每个会话的绝对项目目录，或明确合并：

```sh
kiana backup restore --map=<备份ID一>=/新电脑/atlas --map=<备份ID二>=/新电脑/garden --skip-existing
kiana backup restore --merge --skip-existing
```

`--map` 需覆盖选中的每条会话备份，目录必须已经存在；多条会话指向同一目录表示有意合并。非交互运行未指定去向或合并时会在写入前失败。每条会话备份按备份 ID 分开列出，可能包含同一会话的历史版本；请选择需要的版本，冲突仍按原规则处理。 指定准确备份 ID 时，只读取该备份；按项目别名或会话 ID 筛选时，若其他备份的首片损坏、无法判断其归属，命令会在写入前说明并停止，可改用备份 ID 单独恢复。正式恢复逐条写入；若中途失败，错误会列出已恢复的文件，重试前可先核对这些文件。恢复文件内用已有的自定义会话条目记录来源项目别名和备份 ID；它不会进入模型上下文，重新备份会话时该条来源记录不会随之导出。

3. 输入 `/resume` 选择恢复的会话。新设备独立选择模型、信任目录和批准工具操作。
4. 在 Agent 输入 `/context` 查看当前上下文中的工具名、次数和结果数。`/context all` 可查看分段。已归档内容只有在备份条件满足并成功恢复时才能按引用取回。其他压缩内容以摘要为准。

可用 `kiana backup restore atlas` 恢复一个项目，也可指定完整会话 ID 或 `status` 给出的备份 ID。可通过备份 ID 选择所需的完整版本。同名时终端询问是否创建副本，默认跳过。脚本可显式选择 `--copy` 或 `--skip-existing`。交付文件恢复到 `<agentDir>/restored/<项目别名>/`，可先检查再手动放入项目。恢复不会覆盖现有文件。新设备如需继续上传，要在该设备上单独开启备份。
