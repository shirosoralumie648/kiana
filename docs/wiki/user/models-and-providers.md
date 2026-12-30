# 模型与 provider

本页介绍 Kiana 的模型目录、关闭思考和六档推理强度、provider 配置，以及 CLI、原生终端和 VS Code 扩展中的模型选择。

> 版本与平台口径见 [快速开始](getting-started.md#版本说明)。

## 模型请求失败时

会话内切换模型（如 `/model vision`、IDE 或 Desk 的「换一个能看图的模型」）使用 `persist: false`，只改当前会话，不改全局默认 `settings.json`。模型请求失败按真实原因给出一句中文说明和一个能执行的下一步，不直接显示 JSON 或英文错误；原始信息经脱敏并截断到 120 字符后收进折叠的「错误详情」。分类覆盖余额不足、额度用完、上下文太长、内容被拦截、地区限制、模型下线、401/403 密钥无效或权限不足（含 Google 风格 JSON `error.code` 与 Bedrock `AccessDeniedException`/`UnrecognizedClientException` 等错误码识别）、图片能力不支持（排除图片尺寸/像素超限类报错）、图片被 400/415/422 拒绝、声音或文件等附件类型不支持（`file` 按独立单词匹配，`file_id` 不误判）、429 限流、529/过载、5xx 服务出错、网络连接失败或超时。分类文案本身不含 `/login` 或 `/model`；TUI 会按场景额外附上「输入 `/login` 重新填写」（401/403）、「输入 `/model` 换一个」（余额/额度/404/5xx/限流等）、「输入 `/compact` 压缩上下文」（上下文太长）或「输入 `/model vision` 换一个能看图的模型」（图片能力错误/图片拒绝）；Kiana Cloud 额度提示运行 `kiana devices usage` 查看用量或换用自己的上游；`-p` 文本模式不附 `/login`/`/model`。脱敏覆盖 `sk-`、`api_key=`、`token=`、`password=`、`Bearer`、`ghp_`/`gho_`/`ghs_`、`AIzaSy`、`xoxb-` 等形态并截断 JSON 响应体。

等一会儿就好和等也没用的错误分开处理：429 限流或网络断开在重试时显示当前次数和预计等待时间；余额不足、额度用完、模型下线等直接给出充值或换模型的建议，不反复重试。断线重试时只保留一份半截回答，重试进度和后续内容在原处更新，提示「连接断开，正在重试第 2 次，约 X 秒后再请求」；屏幕和会话文件里都只有一份内容。

Agent、Work 窗口和 VS Code 扩展使用同一套中文说明与下一步，错误详情可展开查看。连续 20 秒没有新内容时，Agent 显示「已经 20 秒没有新内容」并提供「继续等」「重试」「换模型」三个动作，Work 在进度行提示可继续等或按 Esc 停止后重试、换模型；不会自动中断请求，`httpIdleTimeoutMs` 默认值保持不变。`kiana -p` 的文本模式把重试进度和最终中文说明写到标准错误，保留标准输出给脚本，退出码保持原有约定（失败仍为 1）；JSON 模式继续输出原有结构。复制错误详情前检查服务端原文里是否有敏感信息。

| 情况 | 说明与下一步 |
| --- | --- |
| 余额不足 | 提示充值或换用其他模型，不重试 |
| 额度用完 | 提示等待额度重置或换用其他模型；Kiana Cloud 额度附查看用量命令，不重试 |
| 上下文太长 | 提示压缩上下文或换用上下文更大的模型，不重试 |
| 内容被拦截 | 提示修改内容后重试或换用其他模型 |
| 地区限制 | 提示换用其他模型或服务地址 |
| 模型下线 | 提示换用其他模型，可立即切换备用模型 |
| 401 或 403 | 用 `/login` 核对密钥及该模型的访问权限 |
| 429 限流 | 显示第几次重试和预计等待时间；仍失败时稍后再试或换模型 |
| 529 或 5xx | 可重试，连续失败后可切换备用模型 |
| 网络、代理或 TLS 出错 | 检查提示中的服务地址、代理和证书；连接时间与等待模型输出的时间分开计算 |

## 模型目录的来源

先用 `kiana --list-models` 看当前账号的可选模型。在 Agent 或 Work 输入 `/model info` 能查看当前会话采用的接口、限制和推理档位，以及哪些信息来自服务端、用户配置和本地参考值。

| 来源 | 作用 |
| --- | --- |
| 用户配置 | `<agentDir>/models.json` 和同级 `<agentDir>/models.d/*.json` 可添加模型、覆盖模型信息，并按条目校验及输出诊断。 |
| 账号模型目录 | 从当前渠道的模型列表接口读取可见 ID 和能力，托管模型由账号服务提供。`discoverModels: false` 可按渠道关闭自动发现。 |
| 签名公共模型目录 | 从 Kiana 账号服务的 `/api/models/catalog/` 获取公开参考资料，核验后补充账号目录缺失的字段。无需登录。 |
| 旧目录接口（SDK 兼容） | 嵌入端显式设置 `ModelRuntimeOptions.catalog_base_url` 时，支持的内置渠道可从 `/api/models/providers/{provider}` 获取参考资料并校验缓存。 |
| 编译内置目录 | 随 Kiana 分发的生成数据，为初始加载和离线回退提供基础目录。 |

即使未设置 `KIANA_API_BASE_URL`，已配置渠道也可以直接查询各自的账号模型列表。使用 `--offline` 会关闭目录网络请求。

### 使用账号中的托管模型

如果你的账号服务提供模型，运行 `kiana login --device-code` 完成[设备登录](cloud.md)，重新打开终端，在 `/model` 里选标有「kiana · 云端目录」的模型。也可以在 `/model add` 里选「kiana · 云端目录」查看。无需在渠道文件里填写设备令牌或上游密钥。管理者尚未提供模型时列表为空。

```sh
kiana --list-models
kiana devices usage
kiana devices usage --json
```

进入对话后，`/model info` 可核对接口、上下文、最大输出和推理强度。`/model refresh kiana` 会带着缓存校验信息重新请求目录。退出账号后，重新打开终端时托管渠道会隐藏。自有渠道仍可单独配置和使用。

每个托管模型使用远端目录里声明的一个协议。选定模型后，终端自动用对应的接口发送请求。供应商的密钥和服务地址只保存在账号服务端。

| 目录中的协议 | 网关路径 | 输出上限字段 |
| --- | --- | --- |
| `openai-completions` | `/v1/chat/completions` | `max_tokens` 或 `max_completion_tokens` |
| `anthropic-messages` | `/v1/messages` | `max_tokens` |
| `openai-responses` | `/v1/responses` | `max_output_tokens` |
| `google-generative-ai` | `/v1beta/models/{模型}:generateContent`，流式使用 `:streamGenerateContent?alt=sse` | `generationConfig.maxOutputTokens` |

四个接口均支持普通回复和流式回复。未指定输出上限时采用目录里的最大输出，超过上限会在转交前被拒绝。Responses 可请求模型支持的推理摘要，网关强制关闭服务端会话存储，续聊时由客户端携带历史。Gemini 的输出统计包含供应商报告的思考 token。

支持模型自带联网搜索的模型会在模型页标出「能联网搜索」和每千次搜索的单价，并可按此筛选。未填写搜索价格的模型不能打开搜索。试用时可为支持的模型打开搜索并查看引用出处。四种协议使用同一份工具清单，只放行搜索及已核对参数（次数上限、网站允许/禁止名单、大致地区）；网页读取、代码执行、文件检索等清单外工具会被拒绝并返回明确原因，上游不会收到请求。带搜索的请求最长可等待 600 秒（普通请求 120 秒），等待期间长时间没有新内容也会保持连接。所有请求共用 8 MiB 的请求大小上限，超过时会提示压缩对话。Claude 的 `pause_turn`、搜索记录和引用会原样传给客户端。

**选择托管模型会把本轮请求交给账号服务和它配置的模型供应商。** 请求里可能包含对话历史、代码片段、工具调用和结果。使用前请确认你信任这个服务。登录只提供选择权，已有的默认模型不会因此自动改成托管模型。使用联网搜索时，搜索词会发送给你所选的模型服务商；Kiana 只记录搜索次数和费用，不保存搜索词、网址和搜索结果。

用量按账号汇总，所有设备共享每日请求限额。账号服务的 `/usage` 页面和终端显示相同的成功次数、输入和输出 token 数。在该页面或 `kiana devices usage` 可查看每种接口的明细，JSON 输出放在 `byProtocol`。上游没有返回用量时，记录该次数并标出缺失数据。遇到额度已用完的提示，可用 `/model` 切换到自有渠道。限额按 UTC 零点重置。

### 账号目录与模型详情

在 Agent 输入 `/model` 默认只列可用渠道的模型，最近用过的三款排在前面。选择「显示全部」或在筛选框输入 `all` 切换到完整目录。未配置的模型会标出渠道，先用 `/model add` 配好连接再切换。选中模型后可以按左右方向键一步步调整思考强度，也可以按 `Home` 或 `End` 选最低或最高档。

没有设置默认模型时，优先按配置顺序使用你在 `models.json` 或 `models.d` 里定义的可用对话模型。多个可用时会提示选中了哪一个，指定思考强度也会显示。窗口未知时会提示补填 `contextWindow`。内置渠道改用自己的地址后仍可使用推荐型号。账号返回的列表顺序不决定默认模型。没有合适的默认项时，终端和 `-p` 会提示可选数量和选择方法。

常规会话在解析默认模型和 `--model` 前尝试读取账号目录，默认最多等 2.5 秒。直接打开 Agent 或 Work 时，五分钟内验证过的账号目录可立即复用。新增渠道、切换凭据、缓存过期或启动参数带有任务、模型或模型范围时，会重新查询相应渠道。指定单一渠道时优先查该渠道。`kiana --list-models` 会主动查询已配置的渠道，最多等 15 秒。首次显式指定渠道和本地尚无资料的模型时，也使用 15 秒的查询时限。自动发现支持 OpenAI 兼容的 Chat Completions 和 Responses、Anthropic Messages 以及 Google Generative AI。需要 OAuth、凭据命令或扩展自管的渠道沿用原本的认证和目录流程。无鉴权的本地服务要显式设置 `"auth": {"kind":"none"}`。OpenRouter 使用 [按账号偏好过滤的模型列表](https://openrouter.ai/docs/client-sdks/typescript/api-reference/models/models)。明确标注为嵌入、语音或其他非对话用途的条目不会作为新对话模型导入。

新会话使用已保存的默认模型时，若该渠道尚未配置，`-p` 会报错退出。交互终端可用 `/model` 选择其他模型，选好前不会发送对话。提示只显示能在内置目录核对的渠道和型号。恢复会话时，即使还没发过消息，已记录的思考档位也优先于默认值。

新会话使用已保存的默认模型时，依次采用 `--thinking`、该型号的思考强度和全局思考强度。三处都没指定且没有正数思考预算时，`alwaysThinkingEnabled: false` 会关闭思考。如果模型要求开启思考，会使用最低支持档位并提示。

启动时，运行时目录中已有的显式型号直接使用，不因缺少账号目录而提示“未能核对这个型号”；`models.json` 和 `models.d` 中已配置且已找到的型号都按此规则处理。运行时目录中没有的显式型号仍按用户提供的 ID 发送，并只提示一次“未能核对这个型号”。帮助和版本只展示信息，不做这项型号核对；不支持所选思考强度的提醒保持不变。默认思考强度由程序选择时，如果用户没有显式设置强度，即使模型不支持该默认档位也不提示；用户通过命令行、设置或会话操作明确选择不支持的强度时仍会提示。

临时提供 `--api-key` 或 `--api-key-stdin` 时，建议同时指定 `--provider 渠道 --model 型号`。这样即使本机还没有这个型号，也能先用该密钥读取指定渠道的列表。如果还不知道型号，可使用 `kiana --provider 渠道 --api-key-stdin --list-models`，从标准输入读取临时密钥。指定 `--provider` 后只查询和展示该渠道。若 `渠道/型号` 同时是另一已配置渠道上的完整模型 ID，临时密钥请求会在发出前停止，请分别传入 `--provider` 和 `--model`。`--ephemeral` 跳过启动时的联网发现。

成功响应决定该账号的模型名单，空列表也有效。已知型号可以用经过签名验证的云端资料和内置资料补足缺失字段。用户的 `mode: "define"` 可以额外加入私有模型，`mode: "override"` 只改命中模型的字段。发现失败时优先使用同一身份的缓存。缺少缓存时，本地参考名单不能保证账号拥有调用权限。

| 操作 | Agent | Work 工作台 |
| --- | --- | --- |
| 打开目录 | `/model` | `/model` |
| 查看选中行 | 点「Ctrl+O 详情」或按 `Ctrl+O` | 点「V 详情」或按 `V` |
| 强制刷新 | 点「Ctrl+R 刷新」或按 `Ctrl+R` | 点「R 刷新」或按 `R` |
| 查看当前模型，或指定一个型号 | `/model info [渠道/型号]` | `/model info [渠道/型号]` |
| 重读本地配置并刷新 | `/model refresh [渠道]` | `/model refresh [渠道]` |
| 选择推理强度 | 在 `/model` 中按 `←→` 或用 `/effort` 聚焦强度 | `/effort` 或 `/effort high` |

Agent 的 `/model` 面板按 `↑↓` 选模型，按 `←→` 选该模型支持的强度，`Enter` 一起应用。默认只应用到本会话。按 `Tab` 切到「设为默认」后确认，Kiana 会一起保存 `defaultProvider`、`defaultModel` 和该模型的 `modelThinkingLevels` 条目。通常写入用户设置。受信任项目已覆盖默认渠道、默认模型或所选模型强度时，写入项目设置。

打开选择器会先显示本地快照，后台检查过期目录或本次启动从磁盘恢复的账号目录。同一运行时成功后五分钟内复用结果，失败后等 30 秒再自动尝试。强制刷新可跳过等待。选中一行并确认，可以让当前会话采用刷新后的参数。刷新不会替你切换到其他型号，也不会修改已保存的偏好。`/model info` 会显示尚未应用的变更提示。如果手动值与服务端声明不同，详情会同时列出生效值和远端原值。

### 按任务选择模型（省钱 / 均衡 / 最好）

Agent 和 Work 工作台的 `/model` 列表最前面都有三档：**省钱**、**均衡**、**最好**。它们不绑定具体模型，而是按当前任务（最后一条用户消息的文本和图片数、会话消息数、是否在长任务中）从当前可用模型里挑一个，并复用切换模型前的费用区间与影响提示。确认后会提示选择原因，例如任务判断、候选数量、价格与上下文和工具能力。

- 三档只在当前会话生效：按 `Tab` 切到「设为默认」后选择三档会被拒绝，要设默认模型请直接选具体模型。
- 推荐是启发式的：按图片输入、工具调用和上下文窗口筛，不保证成功率或费用最优；没有满足条件的候选时保留当前模型并提示。
- 运行中不能切换（会提示本轮仍在运行）；选中后先给出费用区间与影响提示，确认后才换。

暂未提供：启动默认用自动档并跨会话记住档位、回答旁逐条显示实际模型和花费、长任务开始前按历史同类任务估计花费范围、每周省钱小结、本地模型（Ollama / LM Studio）的自动发现和硬件推荐及一键下载、新接模型自动跑 5 个小测试、「只用本地」开关。见 #265 后续。

**如何理解能力数据**

- [OpenAI 的模型列表](https://developers.openai.com/api/reference/resources/models/methods/list/)只提供 ID 等基础信息，[Anthropic 的列表](https://platform.claude.com/docs/en/api/models/list)还可以提供输入、输出限制和能力。Kiana 不按 ID 前缀推断推理能力。账号目录只返回 ID，且用户配置、公共目录和内置资料都没有提供窗口时，`/runtime --json` 的 `model.contextWindow` 为 `null`，`model.profile.origins.contextWindow` 为 `unknown`。如果最大输出也未知，暂用 4,096 个 token 作为本地输出预算。
- `/runtime --json` 的 `model.profile.gateway.declared` 保存渠道声明，`origins` 说明各字段的生效来源，`thinkingLevels` 是当前可选档位。接口优先使用手动设置。只有在未指定接口时，兼容网关才可用明确的协议声明在 Chat Completions 和 Responses 之间选择。目录里的地址、密钥、请求头和请求体不会成为请求配置。
- `model.profile.observed` 记录本次运行成功请求的输入和输出峰值、是否出现过推理内容或工具调用、请求过的思考档位。输入包含缓存命中和写入。请求成功无法证明服务端执行了指定档位，峰值也无法推导最大窗口。观测值不修改模型参数。
- 该统计只存在本地运行时内存中，重载渠道配置、切换凭据或退出会清空相关统计。模型目录刷新只请求列表，不自动发起生成或预检请求。统计不包含提示词、回答、工具参数或密钥，无需打开遥测导出。

VS Code 扩展在集成终端启动 Agent 和 Work。两种模式都可用 `/model` 选择对话模型，并用 `/effort` 调整当前模型支持的思考等级。自定义模型通过 `models.json` 和 `models.d/*.json` 管理。

### 云端资料从哪里来

打包时提供默认账号服务地址和目录公钥的客户端会自动检查[公开模型目录](../reference/model-catalog-data.md)。无需登录。`KIANA_API_BASE_URL` 可替换地址，公钥随发行包固定。客户端只请求清单及按摘要命名的文件，不发送模型名、账号密钥、对话或项目路径。此功能与产品遥测独立。

用户明确设置的字段优先。你的上游决定哪些模型可以调用，也可能返回实际限制。只有缺失的字段才会由签名目录、内置资料依次补充。自建上游只返回名称时，使用完整的渠道和型号，或能唯一匹配的型号。重名且无法确定出处时保留未知值，可在本机手填。目录不会修改本机接口地址或授予访问权限。

`/model info` 显示上下文、价格等字段的来源和已知更新时间。签名目录通常四小时检查一次，`/model refresh` 可立即重查。签名、版本或内容校验失败时会显示原因并继续用上次验证的缓存或内置资料。`--offline` 不发起请求。未配置公钥的私有构建仍可使用账号列表和内置资料。

## 在终端添加上游

首次联网启动 Agent 时，如果没有可用模型，空白会话会打开表单。按 `Esc` 可以先使用本地功能。之后从 `/model` 顶部选择「添加上游…」，也可以直接输入 `/model add`。离线状态会保留普通首页，恢复联网后再测试连接。

1. 选择 OpenAI、Anthropic、Google Gemini、DeepSeek、通义千问、智谱 GLM、Kimi、OpenRouter、本机 Ollama、本机 LM Studio 或「自定义」。预设填入渠道名、地址和协议；云端服务还需粘贴密钥。本机预设使用无密钥认证，并尝试连接默认地址获取模型。自定义可以直接输入渠道名，再填 API 根地址和协议。用 `↑↓` 移动，`←→` 切换协议或认证方式，首尾不会循环。无需密钥时密钥行灰显并跳过。
2. 选择「测试连接并获取模型」。只有上游列出的模型才会出现。按 `空格` 更改勾选，非对话模型默认不勾。按 `Enter` 查看某个模型，修改协议、上下文、最大输出、推理、档位、图片输入和每百万 token 的美元价格。用 `Ctrl+U` 清空输入，`Esc` 返回。
3. 字段旁会注明「上游返回」「参考值」「你改的」或渠道设置。模型列表没有给出上下文时，向导先查找内置目录中的同名模型。仍未知的模型在 `Ctrl+S` 后可选 32K、128K、200K、1M 或自己填写，默认选 128K（131,072 token）。按 `Enter` 或 `Y` 使用所选预算；自填项按 `Enter` 编辑。预算不证明上游实际支持的长度，可用 `/model info` 核对，并在渠道模型详情中修改。
4. `Ctrl+S` 保存到 `<agentDir>/models.d/<名称>.json`，第一项勾选的模型会在当前会话启用。用 `/model info` 核对生效配置。选定的清单使用 `discoverModels: false`，防止刷新自动补回未勾选的项目。密钥单独写入[凭据存储](security.md)。

表单下方可重新打开已保存的同名单渠道文件。选「编辑已保存模型」会读取手工改动，重新测试连接可检查上游当前列表。更改地址后必须重新填写密钥。文件在编辑期间发生变化时，重新打开再保存。删除需按 `Y` 确认。带密钥命令、自定义请求头、模型覆盖、多渠道或注释的复杂文件请继续用编辑器维护。

`/login` 和 `kiana auth login --provider 渠道名 --api-key-stdin` 都会在保存前请求一次模型列表。离线、服务拒绝、超时或返回无效数据时会保留原有凭据。公开的模型列表只能验证列表接口可访问，实际推理的权限取决于上游。若渠道来自环境变量，可在首页或 `/status` 查看变量名。

## 看当前会话实际使用什么

在 Agent 或 Work 交互终端输入 `/runtime`，或在命令行执行 `kiana --app agent -p '/status --runtime --json'`。它会显示渠道、模型 ID、接口、来源和窗口，还可检查遥测内容采集及导出信号。无模型时不会伪造默认模型。详情见[运行时诊断](../05-agent-model-and-tools.md#确认实际模型和遥测)。

网关提示不认识输出上限字段时，先看 `Adapter` 一行。Chat Completions 可以区分 `max_tokens` 与 `max_completion_tokens`，Responses 可以省略 `max_output_tokens`。Messages 显示 `max_tokens`。JSON 中的 `model.adapter` 还能核对严格工具格式、长缓存以及该协议特有的选项。值为 `null` 表示当前诊断尚未覆盖该协议。诊断会读取生效的本机设置，不会调用模型确认服务端能力。

网关发现缓存按渠道、地址、接口和认证请求头隔离。换密钥或租户后要重新获取列表。HTTP 503 等临时故障可以回退到同一身份的缓存。HTTP 401 或 403 会删除该身份的发现缓存，本次刷新只保留手动声明的模型。

## 从本机 OpenCode 目录使用 Go 模型

当 Kiana 的凭据存储已配置 `opencode-go` 的 API key，且没有在 `models.json` 或 `models.d` 明确配置此渠道时，运行时可从 `$XDG_CACHE_HOME/opencode/models.json` 读取已缓存的兼容聊天模型。如果没有绝对路径的 `XDG_CACHE_HOME`，默认查找 `~/.cache/opencode/models.json`。

Kiana 只使用该缓存中的模型标识、名称、工具和输入能力、上下文限制、推理档位及可选价格元数据。该渠道的兼容接口固定为 `https://opencode.ai/inference/go/openai/v1`。不会读取 OpenCode 的认证文件、从缓存复制认证或请求头、自动更新 OpenCode 或改写 Kiana 的默认模型。此导入只覆盖支持工具调用的 Chat Completions 模型，不会把其他协议的条目放入此通道。目录中的参考价格不能视为订阅账单。

```bash
kiana --offline --list-models glm-5.3
kiana --app agent --model opencode-go/glm-5.3
kiana --app work --model opencode-go/glm-5.3
```

若列表中没有对应模型，请检查本机缓存和 Kiana 的渠道凭据。也可以在 `<agentDir>/models.d/opencode-go.json` 自行维护模型元数据。保存的 `opencode-go` 凭据仍由 Kiana 使用，不需要把 API key 写入模型定义。

例如，按渠道文档提供的实际上下文和输出限制填写模型信息：

```jsonc
{
  "providers": {
    "opencode-go": {
      "name": "OpenCode Go",
      "baseUrl": "https://opencode.ai/inference/go/openai/v1",
      "api": "openai-completions",
      "discoverModels": false,
      "models": [
        {
          "id": "your-model-id",
          "name": "Your model",
          "reasoning": true,
          "input": ["text"],
          "contextWindow": 128000,
          "maxTokens": 8192
        }
      ]
    }
  }
}
```

示例里的模型 ID、能力和限制只是格式示范，必须按渠道当前公布的信息填写。若 Kiana 的模型服务尚未发布 OpenCode Go 目录条目，本机缓存或上述用户配置仍可提供模型数据。接入远程目录需要服务端先提供该 provider 的目录记录；客户端目录地址由 `KIANA_API_BASE_URL` 配置。

在[受预算约束的 Work 工作流](agent-and-work.md#怎么看剩余预算)中，原生执行者直连上述接口时会校验最终的目标端点、模型、单份输出及输出上限。纯文本请求按完整 JSON 的 UTF-8 字节数估算输入，另留 4096 个单位及每条消息 64 个单位的余量，最多计到模型上下文上限。估价采用目录中的最高适用档位，并考虑缓存读写和输入余量。启用自定义上游传输、非文本输入或不兼容渠道时，仍按完整上下文与输出限制预留。此策略不调整普通 Agent 的推理档位，也不修改模型目录。

## 快速开始

```bash
# 用 provider + 模型 id
kiana --provider openai --model gpt-4o -p "解释这段代码"

# 直接用 provider/id（不需要 --provider）
kiana --model anthropic/claude-sonnet-4-5

# 模糊匹配 + 指定 thinking 等级
kiana --model sonnet:high

# 列出当前认证就绪的模型（支持模糊搜索）
kiana --list-models
kiana --list-models sonnet

# 检查认证
kiana auth check --provider openai --json

# 打印真实请求会使用的 API key
kiana auth print-api-key --provider openai
```

在 Agent 输入区使用以下命令。

```text
/model                        打开模型选择器
/model info                   查看当前模型的能力与本地请求记录
/model refresh                重读本地配置并更新目录
/model anthropic/claude-sonnet-4-5
```

指定型号的 `/model 渠道/型号` 和指定强度的 `/effort high` 只影响当前会话。保存默认值可用 Agent 面板的「设为默认」或 `kiana config set`。完整 CLI 选项见 [CLI 参考](cli.md)；Agent 会话的操作方式见 [交互模式](interactive-mode.md)。

## 认证：key 从哪里来

三种来源，按优先级从高到低：

1. **显式 `--api-key`**：只用于本次进程，写入运行时，不落盘；也不参与“多个 provider 同名模型”
   的裁决（错误信息会写 `--api-key does not choose a provider.`）。
2. **已保存凭据**由 `kiana auth login` 写入，位置由 `credentials.store` 决定。
3. **环境变量 / 云凭据链**。查找同名环境变量时，优先使用可信 settings `env` 中解析后的非空值，再查进程环境。provider 还可使用 AWS 凭据链、Google ADC 等来源。

关键规则：

- **存储凭据“拥有”该 provider**：存在已保存凭据时，不再回退到环境变量。存储的是 OAuth 但
  provider 没有对应 OAuth 处理器，或 OAuth 刷新失败，结果是“没有可用认证”，不会静默改用
  env key。
- 只有什么都没保存时，才对有 API-key 处理器的 provider 读取环境变量/ambient 凭据。
- 只有可信来源的 settings `env` 能向模型认证提供变量，包括用户、系统、托管、企业、CLI 和会话层。Profile 及其继承条目按定义层确定信任。项目和项目本地变量只在满足限制时进入子进程环境。环境覆盖只在本次会话中使用。
- settings `env` 的空串会回退到进程环境。调用方传入预构建的模型运行时时，认证沿用该运行时已有的配置，并产生一次 `Warning: prebuilt model runtime: settings env not applied to auth`。
- Anthropic 的 `ANTHROPIC_AUTH_TOKEN` 作为 `Authorization: Bearer` 发送，不按普通 API key
  处理；请求 key 的选择会跳过它。Anthropic 的发现顺序是
  `ANTHROPIC_AUTH_TOKEN` → `ANTHROPIC_API_KEY`。这两个入口都拒绝 Claude 订阅令牌。
- `--api-key` 要求先选出模型；没有 `--model` / `--provider --model` / `--models` 时会报
  `--api-key requires a model to be specified via --model, --provider/--model, or --models`。

### 选择凭据后端

| `credentials.store` | 适用方式 |
| --- | --- |
| `file`（默认） | 保留现有的 `<agentDir>/auth.json` 凭据文件 |
| `keyring` | 仅使用系统钥匙串，后端不可用时给出错误 |
| `auto` | 优先使用钥匙串，后端不可用时使用明文文件。成功写入并验证钥匙串时迁移已有明文凭据 |
| `ephemeral` | 只在当前进程内保留凭据 |

通过 `kiana auth status --json` 查看生效的存储。钥匙串、文件权限和恢复规则见 [凭据与执行安全](security.md)。

## 支持的 provider

内置模型目录的 [构建顺序](../../../crates/kiana-ai/build.rs) 共列出 40 个 provider，包含用于清理旧凭据的 `openai-codex`。下表的环境变量来自
`kiana --help` 的 Environment Variables 段；带 `†` 的变量**不在 `--help` 清单里**，但已在
provider 源码中核对。`--help` 清单本身可以在 `kiana --help` 中复查。

| provider id | 显示名 | 认证 | 环境变量 |
| --- | --- | --- | --- |
| `amazon-bedrock` | Amazon Bedrock | AWS 凭据链 / bearer token | `AWS_PROFILE`、`AWS_ACCESS_KEY_ID`、`AWS_SECRET_ACCESS_KEY`、`AWS_BEARER_TOKEN_BEDROCK`、`AWS_REGION`；另见下方 ambient 变量 |
| `ant-ling` | Ant Ling | API key | `ANT_LING_API_KEY` |
| `anthropic` | Anthropic | 开发者 API key / 企业身份联合 | `ANTHROPIC_API_KEY`、`ANTHROPIC_AUTH_TOKEN` |
| `azure` | Azure | Azure 云凭据 | `AZURE_OPENAI_API_KEY`；配合 `AZURE_OPENAI_BASE_URL` 或 `AZURE_OPENAI_RESOURCE_NAME`，可选 `AZURE_OPENAI_API_VERSION`、`AZURE_OPENAI_DEPLOYMENT_NAME_MAP` |
| `baseten` | Baseten | API key | `BASETEN_API_KEY` |
| `cerebras` | Cerebras | API key | `CEREBRAS_API_KEY` |
| `cloudflare-ai-gateway` | Cloudflare AI Gateway | Cloudflare 云凭据 | `CLOUDFLARE_API_KEY` + `CLOUDFLARE_ACCOUNT_ID` + `CLOUDFLARE_GATEWAY_ID` |
| `cloudflare-workers-ai` | Cloudflare Workers AI | Cloudflare 云凭据 | `CLOUDFLARE_API_KEY` + `CLOUDFLARE_ACCOUNT_ID` |
| `deepseek` | DeepSeek | API key | `DEEPSEEK_API_KEY` |
| `fireworks` | Fireworks | API key | `FIREWORKS_API_KEY` |
| `github-copilot` | GitHub Copilot | API key，带独立应用注册时可用设备码 | `COPILOT_GITHUB_TOKEN` † |
| `google` | Google | API key | `GEMINI_API_KEY` |
| `google-vertex` | Google Vertex AI | API key 或 ADC | `GOOGLE_CLOUD_API_KEY` †，或 `GOOGLE_APPLICATION_CREDENTIALS` † + `GOOGLE_CLOUD_PROJECT` †/`GCLOUD_PROJECT` † + `GOOGLE_CLOUD_LOCATION` † |
| `groq` | Groq | API key | `GROQ_API_KEY` |
| `huggingface` | Hugging Face | API key | `HF_TOKEN` † |
| `kimi-coding` | Kimi For Coding | API key | `KIMI_API_KEY` |
| `meta` | Meta | API key | `META_API_KEY` |
| `minimax` | MiniMax | API key | `MINIMAX_API_KEY` |
| `minimax-cn` | MiniMax CN | API key | `MINIMAX_CN_API_KEY` † |
| `mistral` | Mistral | API key | `MISTRAL_API_KEY` |
| `moonshotai` | Moonshot AI | API key | `MOONSHOT_API_KEY` |
| `moonshotai-cn` | Moonshot AI CN | API key | `MOONSHOT_API_KEY` |
| `nvidia` | NVIDIA | API key | `NVIDIA_API_KEY` |
| `openai` | OpenAI | ChatGPT 登录 / API key | `OPENAI_API_KEY` |
| `openai-codex` | OpenAI Codex (legacy) | 仅供清理旧凭据，改用 `openai` | —（没有 API key 变量） |
| `openrouter` | OpenRouter | 浏览器授权 / API key | `OPENROUTER_API_KEY` |
| `qwen-token-plan` | Qwen Token Plan | API key | `QWEN_TOKEN_PLAN_API_KEY` |
| `qwen-token-plan-cn` | Qwen Token Plan CN | API key | `QWEN_TOKEN_PLAN_CN_API_KEY` |
| `qwen-token-plan-individual` | Qwen Token Plan Individual | API key | `QWEN_TOKEN_PLAN_API_KEY` |
| `radius` | Radius | API key | `RADIUS_API_KEY` † |
| `together` | Together | API key | `TOGETHER_API_KEY` |
| `typesafe` | TypeSafe | API key | `TYPESAFE_API_KEY` † |
| `vercel-ai-gateway` | Vercel AI Gateway | API key | `AI_GATEWAY_API_KEY` |
| `xai` | xAI | API key | `XAI_API_KEY` |
| `xiaomi` | Xiaomi | API key | `XIAOMI_API_KEY` |
| `xiaomi-token-plan-ams` | Xiaomi Token Plan AMS | API key | `XIAOMI_TOKEN_PLAN_AMS_API_KEY` |
| `xiaomi-token-plan-cn` | Xiaomi Token Plan CN | API key | `XIAOMI_TOKEN_PLAN_CN_API_KEY` |
| `xiaomi-token-plan-sgp` | Xiaomi Token Plan SGP | API key | `XIAOMI_TOKEN_PLAN_SGP_API_KEY` |
| `zai` | Z.AI | API key | `ZAI_API_KEY` |
| `zai-coding-cn` | Z.AI Coding CN | API key | `ZAI_CODING_CN_API_KEY` |

补充变量（同样未在 `--help` 列出，均已在代码中核对）：

| 变量 | 用途 |
| --- | --- |
| `AWS_CONTAINER_CREDENTIALS_RELATIVE_URI`、`AWS_CONTAINER_CREDENTIALS_FULL_URI`、`AWS_WEB_IDENTITY_TOKEN_FILE` | Amazon Bedrock ambient 凭据链 |
| `ANTHROPIC_FEDERATION_RULE_ID`、`ANTHROPIC_ORGANIZATION_ID`、`ANTHROPIC_SERVICE_ACCOUNT_ID`、`ANTHROPIC_IDENTITY_TOKEN_FILE`、`ANTHROPIC_WORKSPACE_ID` | Anthropic workload identity federation；`FEDERATION_RULE_ID`、`ORGANIZATION_ID`、`IDENTITY_TOKEN_FILE` 必须同时非空，`SERVICE_ACCOUNT_ID` / `WORKSPACE_ID` 可选 |

官方 `anthropic` 渠道（Anthropic Messages 接口）和官方 `openai` 渠道（Responses 接口）默认附带模型服务自带的联网搜索工具，`web.search` 配置了本地搜索引擎凭据或当前会话已有本地 `web_search` 工具时不附带；搜索词会发给对应的模型服务商，不经过本机搜索引擎和权限审批。其它渠道和其它厂商不附带，详见 [Web 工具指南](web.md#模型自带的联网搜索)。

### 渠道登录方式

输入 `/login`，用渠道名筛选后按 Enter，或直接输入 `/login openai`。首次启动的「添加上游」里，选择 OpenAI 或 OpenRouter 也能直接登录。保留预设的名称、协议和服务地址时才显示账号按钮，修改后的私有网关需要自己的凭据。

给自建网关取独立的渠道名，可以同时保留官方账号和网关密钥。如果沿用 `openai` 或 `openrouter` 的名字，Kiana 也会检查实际请求地址。即使用 SDK 直接修改模型的 `base_url`，私有地址也无法继承已保存的官方账号授权。遇到凭据类型冲突时，请给该渠道显式提供密钥。

| 渠道 | 如何连接 |
| --- | --- |
| OpenAI | 选「用 ChatGPT 登录」。Kiana 按 [Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source/sign-in) 为当前安装和账号动态注册客户端。授权需要 `chatgpt.tokens.use.direct`。也可以选 API 密钥。 |
| OpenRouter | 选「浏览器授权」。按 [OpenRouter PKCE 流程](https://openrouter.ai/docs/guides/overview/auth/oauth) 完成授权，Kiana 自动保存换回的密钥。 |
| GitHub Copilot | 只有发行方在构建时通过 `KIANA_GITHUB_COPILOT_CLIENT_ID` 配置[自己的 GitHub OAuth 应用](https://docs.github.com/en/copilot/how-tos/copilot-sdk/setup/github-oauth)才会提供设备码。默认使用 API 凭据。 |
| Anthropic | 申请[开发者 API 密钥](https://platform.claude.com/settings/keys)。按 [Anthropic 凭据规则](https://code.claude.com/docs/en/legal-and-compliance)，不支持 Claude 订阅登录。 |
| Amazon Bedrock、Google Vertex、Azure、Cloudflare | 界面显示云凭据类型和本机检测结果。「已检测到」说明找到了相应配置，仍需确认区域、资源、账号权限及模型访问权限。 |
| 本机 Ollama、LM Studio | 选「无需登录」，通过 `/model add` 指定地址和模型。 |
| Kimi Code、Meta、xAI 等 | 使用 API 密钥。在密钥输入框按 Ctrl+O 或点击申请行可复制已知的申请地址。私有渠道请联系管理员。 |

**在 SSH 中登录**

1. 进入浏览器授权后按 `c` 复制网址，用本机浏览器打开。可用 ↑↓ 滚动查看长链接。设备码界面用 `c` 复制验证码、`u` 复制网址。
2. 如果浏览器无法连接远端回调，在浏览器的地址栏复制最后跳转到的完整本机回调网址，粘回 Kiana 的隐藏输入框并按 Enter。ChatGPT 需要完整网址，OpenRouter 还可以只粘贴授权码。请勿将网址或授权码发到聊天、工单或日志。
3. 如果 ChatGPT 提示授权码过期，Kiana 会沿用刚取得的客户端编号，自动申请一次新链接。请改用新链接授权。等待回调时按 Esc 可以取消。成功后用 `/model` 选模型。浏览器在同一台电脑时，Kiana 会监听本机回调并自动完成。

**检查状态和迁移**

`kiana auth status --provider openai --json` 的 `loginMethod` 描述渠道可选的登录方式，`authMethod` 描述当前凭据类型。`expiresAt` 是服务返回的到期时间，单位为 Unix 毫秒。没有固定有效期的凭据会省略该字段。在线使用会在需要时自动续期，`--offline` 只检查已保存的状态。

旧版保存的凭据会优先于环境变量。使用 `kiana auth logout openai-codex` 后重新登录 `openai`。旧 Anthropic 订阅用户先运行 `kiana auth logout anthropic`，再填入开发者密钥。退出 ChatGPT 会尝试撤销服务端会话，离线时请另行检查账号授权。Kiana 在凭据文件旁的 `chatgpt-accounts` 目录保存本机标识及账号注册信息，便于再次登录。每个渠道同时使用一份凭据，切回已登记的账号时需要重新授权。令牌由所选凭据存储管理。

## 用 CLI 选择模型

### `--provider` 与 `--model`

| 写法 | 含义 |
| --- | --- |
| `--model gpt-4o` | 裸模型 id；大小写不敏感的精确匹配优先，失败后再模糊匹配 |
| `--model openai/gpt-4o` | `provider/id`；斜杠前缀只是提示，仍会尝试完整文本 |
| `--model sonnet:high` | 在模型引用后加 `:<thinking>` |
| `--provider openai --model gpt-4o` | 把候选限制在 provider 内 |
| `--model openai/自定义模型` | 已有账号列表时需先用 `mode: "define"` 添加未列出的型号。渠道没有账号列表时可直接传自定义 ID |

规则：

- 直接启动会话时，`--provider` 需要和 `--model` 一起用。`--list-models` 和 `kiana auth` 可以单独指定渠道。启动会话时只给出 `--provider` 会报
  `--provider requires --model (for example: --provider <provider> --model <pattern>)`。
- provider 名按小写精确匹配；未知 provider 报
  `Unknown provider "<name>". Use --list-models to see available providers/models.`
- `--model` 的解析对象是**全部**模型，不只已认证模型，因此可以用 `--api-key` 首次配置某个
  provider；但真正发起请求仍需要凭据。
- 精确匹配是模型 id（大小写不敏感）。模糊匹配同时看模型 id 和显示名；`-latest`/非日期别名
  优先于带日期版本。
- 完整文本能精确命中某个模型时，不会剥离 `:thinking` 后缀；因此 id 本身含冒号的模型
  （例如某些 OpenRouter 模型）可以正常选择。只有整段不命中时，才把合法的
  `:<thinking>` 后缀当作思考等级。
- 合法 thinking 后缀：`off`、`minimal`、`low`、`medium`、`high`、`xhigh`、`max`。
  非法后缀会作为模型 ID 的一部分继续解析。只有在渠道没有账号目录且已指定 `--provider` 或 `provider/` 时，才可能回退成自定义 ID。

### 歧义与自定义模型回退

同一个裸模型 id 出现在多个 provider 时，解析器用认证状态裁决：

- 命中的候选全在同一个 provider：直接选中，不看认证。
- `provider/id` 指定的 provider 已认证：选中它。
- `provider/id` 指定的 provider 未认证，但其余候选恰好一个已认证：选中那个已认证候选。
- `provider/id` 指定的 provider 未认证，且其余候选都没有可用认证：仍选中 named provider
  （这样 `--api-key` 可以首次配置它）。
- 其余候选中多个已认证，或裸 id 跨多个 provider 且没有可用来裁决的认证：报错：
  `Model "<x>" is ambiguous across providers: <provider/id 列表>. <提示> Use --provider or provider/model.`
  提示可能是 `--api-key does not choose a provider.`、
  `No matching provider is authenticated.` 或 `More than one matching provider is authenticated.`
- 已获取账号模型目录时，显式指定渠道但仍找不到型号会报错。可用 `--list-models` 核对 ID，或在配置中定义私有型号。
- 渠道没有提供账号目录时，显式指定的自定义 ID 仍可沿用该渠道的请求参数，CLI 会打印 `Using custom model id.`。Claude 型号按同族最新已知型号继承请求参数，警告会写明基座型号（例如按 `claude-opus-5-5` 的规则处理）。
- 裸模型 id 在任何 provider 都找不到：报
  `Model "<x>" not found. Use --list-models to see available models.`

### 启动时的模型与思考等级优先级

新会话：

1. `--model`（可带 `--provider`）。
2. `--models` / `settings.enabledModels` 圈定范围的第一个模型；若 settings 里有默认模型且落在
   范围内，优先用默认模型。
3. settings 的 `defaultProvider` + `defaultModel`（要求该 provider 已配置认证）。
4. 优先从默认渠道的账号目录选取，再查其他账号目录。没有适用的账号目录时才使用内置偏好和首个可用模型。
5. 都没有：无模型，交互界面提示先登录。

打开已有会话时，`--model` 仍然优先；没有 CLI 模型时先恢复会话最后一次选择的模型（要求仍在
目录中且已认证），恢复失败才走上面的默认链。

新会话的思考等级优先级：`--thinking`（或 `--model` 的 `:<thinking>` 后缀，两者同时给出时
`--thinking` 覆盖后缀）→ `modelThinkingLevels`（键为精确 `provider/id`）→
`defaultThinkingLevel` → 内置默认 `medium`。打开已有会话时，显式值之后先看会话里的 thinking
条目；没有该条目则直接用 `defaultThinkingLevel`（缺失则 `medium`）。最后都按所选模型支持的
范围收窄；没有模型时强制 `off`。

### `--list-models`

```bash
kiana --list-models
kiana --list-models sonnet
kiana --list-models "openai gpt-4.1"
kiana --provider openai --list-models
```

- 列出**当前认证就绪**的模型。要查看编译目录里的渠道列表，见[支持的 provider](#支持的-provider)。
- 六列：`provider`、`model`、`context`、`max-out`、`thinking`、`images`；上下文/输出用
  `K`/`M` 缩写。账号目录中 `~` 表示本地参考值，`?` 表示未知的窗口或能力。窗口只有估算值时会标出 `(estimated)`，该值仅供参考。
- 可选搜索词按 `"<provider> <id>"` 做模糊匹配；空白或 `/` 分隔的多个 token 必须全部命中。
  搜索词只有不以 `-` 或 `@` 开头时才会被消费。
- 没有可用模型时，CLI 提示 `kiana auth login --provider PROVIDER`。用真实的渠道名代替 `PROVIDER`，登录后重新查询。用同一行前两列拼成 `--model PROVIDER/MODEL_ID`。若只想整理个人待办，见[无模型时可用的操作](personal-desk-web.md#选择对话模型)。
- 搜索无命中时打印 `No models matching "<search>"`。
- `models.json` 加载错误只以 `Warning: errors loading models.json:` 写到 stderr，表格继续输出。
- 命令成功退出 `0`；没有任何可用模型时也打印引导并以 `0` 结束；`get_available` 的认证错误会
  打印 `Error: ...` 并退出 `1`。

### Agent 会话中的模型设置

用 `/model` 打开模型选择器。

- 在输入框键入 `/model` 并选择命令，打开当前 Kiana 会话提供的模型列表。模型标识包含渠道前缀，例如 `opencode-go/glm-5.3`。该列表不会按 `enabledModels` 过滤。
- Agent 在同一面板里选模型和强度，`Tab` 切换保存范围。Work 先选模型，再用 `/effort` 调整当前会话的思考等级。
- 手工切换前先用 `/model info 渠道/型号` 查看参数。调整 `models.json` 或 `models.d/*.json` 后可以直接运行 `/model refresh`。
- VS Code 扩展没有单独的模型设置页面。可在扩展用户设置中填写 `kiana.model` 作为启动模型，也可在终端启动参数中传入 `--model`。

`--models` 与 `enabledModels`：

| 项 | 说明 |
| --- | --- |
| `--models <patterns>` | 逗号分隔；支持 glob（`anthropic/*`、`*sonnet*`）和模糊匹配，也支持 `model:thinking` |
| `settings.enabledModels` | 字符串数组，语义同上；影响 Kiana 新会话默认候选和会话模型循环范围，不过滤当前 Agent 会话的 `/model` 菜单；可通过 `kiana config set` 或编辑设置文件配置 |
| 优先级 | 同一次运行 `--models` 覆盖 `settings.enabledModels` |
| 匹配范围 | 只在认证就绪的模型里匹配；未命中的 pattern 以 `Warning:` 写到 stderr |
| 用途 | 参与 Kiana 运行时默认模型候选和会话模型循环范围；显式 `--model` 覆盖此范围，当前 Agent 会话的 `/model` 列表不按此键过滤 |

## 模型过载与请求选项

`fallbackModels` 接受按优先顺序排列的 `provider/model` 引用。主模型遇到余额不足、额度用完、服务持续出错、连不上、模型下线，或连续三次报告过载（HTTP 529 或 `overloaded_error`）时，Kiana 从列表选择下一个已认证模型；短期 429 限流只重试、不切换。不可解析、重复、缺少凭据，或当前对话带图片但候选不支持图片输入、上下文窗口不够的候选会被跳过并给出中文提示。`fallbackDisabled` 可按原因单独关闭切换，支持 `insufficient_balance`、`quota_exhausted`、`service_error`、`network_error`、`model_offline`、`overloaded`。已经执行过的工具结果不会在切换后重复执行。切换后回答旁和底栏都会写明实际使用的备用模型及原因（如「主模型余额不足，这次由备用模型回答」），花费按实际回答的模型计算。本回合结束后，下一回合从原模型开始。用重复的 `--fallback-model` 可为本次启动替换整个候选列表。

```bash
kiana --model anthropic/claude-sonnet-4-6 \
  --fallback-model anthropic/claude-haiku-4-5 \
  --fallback-model openai/gpt-5.6-mini
```

在 Agent 终端输入 `/fast on` 开启快速模式，`/fast off` 关闭，`/fast status` 查看状态。直接输入 `/fast` 可以切换。在会话空闲并已选择模型时执行这些命令。

- 配置 `fastModel` 后，`/fast on` 临时切到指定模型。`/fast off` 恢复原模型与思考等级。手动切到其他模型后，再用 `/fast` 会以新模型为起点。这些操作只影响当前会话，保留已保存的默认模型。
- 省略 `fastModel` 时，`/fast` 控制当前模型的供应商快速档位。模型必须支持该档位，价格和启用权限由供应商决定。`fastMode` 默认为 `false`，配置 `fastModePerSessionOptIn: true` 会让新会话从关闭状态开始，可用 `/fast on` 显式启用。

从 `kiana --list-models` 选择已配置的型号，在系统终端运行 `kiana config set fastModel 渠道/型号`，或将 `"fastModel": "渠道/型号"` 写入 `settings.json`。Agent 空闲时可用 `/reload` 重新读取设置。

`textVerbosity` 接受 `low`、`medium`、`high`。响应适配器按显式请求值、settings、模型
`compat.defaultVerbosity` 和适配器默认值依次解析。Codex Responses 默认 `low`。其他 Responses
模型根据 `compat.supportsVerbosity` 或模型默认值判定支持，`supportsVerbosity: false` 时省略该参数。

`alwaysThinkingEnabled` 默认为 `true`，保留隐式默认档位 `medium`。设为 `false` 后，
支持关闭思考的模型默认使用 `off`。必需推理的模型使用其最低支持档位。显式思考等级、已有会话的选择
和正数 `thinkingBudgets` 仍按各自的优先级生效。[设置键参考](settings.md#模型与思考)

## 思考等级与预算

### 等级与保守收窄

`--thinking`、`--model ...:<level>` 与 Agent 的 `/effort` 共用 `off` 和六档正向推理等级。选择器只列出当前模型支持的值。Fleet 的 `ultra` 在原生执行器中映射为 `max`，界面显示「最高」，最终值仍受模型支持范围限制。[多方案生成和评审](agent-and-work.md#比较两个方案)可在 Agent 或 Work 中用 `/ultra 目标` 启动。

| 等级 | 含义 | 说明 |
| --- | --- | --- |
| `off` | 关闭思考 | 非推理模型唯一支持的档位 |
| `minimal` | 第 1 档（最小） | 最低延迟轻量思考 |
| `low` | 第 2 档（低） | 常规快速推理 |
| `medium` | 第 3 档（中，内置默认） | 日常编码默认平衡点 |
| `high` | 第 4 档（高） | 复杂问题深度分析 |
| `xhigh` | 第 5 档（超高） | 原生支持超高推理的模型不再被压成 `high` |
| `max` | 第 6 档（最高） | 触发模型支持的最高推理档位或最大预算 |

保守收窄规则（Conservative Clamping）：

- 具体可用等级由模型目录的 `reasoning`、`thinkingLevelMap` 与适配器能力共同决定；非 reasoning 模型只支持 `off`。
- 当请求档位超出当前模型或适配器支持范围时，运行时按能力上限保守收窄。Agent 会话的选择器根据当前模型目录展示可用等级。
- 不能关闭思考的模型（`off` 映射为空）不提供「关闭思考」；最低档在界面和选择器中显示「最少思考」，请求发送最低支持的思考强度，而不是 `disabled`。
- 相反，对于原生支持 `xhigh` 或 `max` 的模型（含自定义 `compat.thinkingBudgets` 覆写），Kiana 会真实下发对应的推理档位或独立预算，不再统一压回 `high`。
- `--thinking` 的值非法时只打印警告 `Invalid thinking level "<x>". Valid values: off, minimal, low, medium, high, xhigh, max`，该值被忽略（不是致命错误）。

### Agent 会话中的思考等级

在 Agent 中，`/effort` 会打开模型面板并聚焦强度。没有可调档位时隐藏强度行。`defaultThinkingLevel` 设置通用默认值，`modelThinkingLevels` 按模型覆盖。可用 `kiana config set` 或直接编辑设置文件持久化这些值。

### `thinkingBudgets`

全局 `settings.json` 的 `thinkingBudgets` 和单模型的 `compat.thinkingBudgets` 都支持覆盖六档预算。适配器逐档优先使用全局设置，再查找单模型设置，最后使用内置默认值。

```json
{
  "thinkingBudgets": {
    "minimal": 1024,
    "low": 2048,
    "medium": 8192,
    "high": 16384,
    "xhigh": 32768,
    "max": 65536
  }
}
```

| 键 | 类型 | 内置默认值 |
| --- | --- | --- |
| `thinkingBudgets.minimal` | number | `1024` |
| `thinkingBudgets.low` | number | `2048` |
| `thinkingBudgets.medium` | number | `8192` |
| `thinkingBudgets.high` | number | `16384` |
| `thinkingBudgets.xhigh` | number | `32768` |
| `thinkingBudgets.max` | number | `65536` |

注意：

- 上述六档默认值来自适配器常量 `DEFAULT_THINKING_BUDGETS`。
- 使用 token budget 的适配器读取预算；使用 reasoning effort 枚举的适配器直接映射对应档位（含 `xhigh` / `max`）。
- 在 thinking 预算与 `maxTokens` 共用上限的适配器里，会为最终回答保留至少 `MIN_ANSWER_TOKENS`（1024）个 token；实际预算可能因此被截断。

## 自定义 provider、`/v1/models` 发现与模型叠加：`models.json` 与 `models.d/*.json`

主配置文件位于 `<agentDir>/models.json`（默认 `~/.kiana/agent/models.json`，受 `KIANA_CODING_AGENT_DIR` 影响）。同目录下的 `<agentDir>/models.d/*.json` 按文件名顺序作为模块化叠加层自动合并，适合拆分团队网关、本机 Ollama 或实验模型而无需编辑主文件。

对支持 `/v1/models` 的 OpenAI 兼容网关，通常只需要 `baseUrl` 和 `apiKey`。省略 `models` 就可直接使用账号目录。需要补充缺失或有误的字段时，将下面的示例放入 `<agentDir>/models.d/gateway.json`，按实际渠道替换地址、环境变量、型号和能力值。

```json
{
  "providers": {
    "my-gateway": {
      "baseUrl": "https://gateway.example.com/v1",
      "api": "openai-completions",
      "apiKey": "$MY_GATEWAY_KEY",
      "discoverModels": true,
      "models": {
        "my-model": {
          "mode": "override",
          "api": "openai-responses",
          "contextWindow": 128000,
          "maxTokens": 8192,
          "capabilities": { "vision": true, "tools": true, "reasoning": true },
          "thinking": { "supportedLevels": ["off", "low", "medium", "high"] }
        }
      }
    }
  }
}
```

保存后执行 `/model refresh my-gateway`，再从 `/model` 选中型号并用 `/model info` 核对参数。

这里渠道的 `api` 指定默认使用 Chat Completions，`my-model` 下的 `api` 单独指定该模型使用 Responses。`capabilities.vision` 设置是否支持图片输入，也可用 `input` 显式指定输入模态。`capabilities.tools: false` 会省略普通对话请求中的工具声明。若网关没有模型列表接口，把 `discoverModels` 设为 `false`，再用 `mode: "define"` 添加模型。

示例（结合本地 Ollama 动态发现、自定义网关数组声明与按 id 映射覆写）：

```jsonc
{
  "providers": {
    "ollama": {
      "name": "Ollama (Local)",
      "baseUrl": "http://127.0.0.1:11434/v1",
      "api": "openai-completions",
      "auth": { "kind": "none" },
      "discoverModels": true
    },
    "my-gateway": {
      "name": "My Gateway",
      "baseUrl": "https://gateway.example.com/v1",
      "api": "openai-completions",
      "apiKey": "$MY_GATEWAY_KEY",
      "discoverModels": true,
      "models": [
        {
          "id": "my-model",
          "name": "My Model",
          "contextWindow": 128000,
          "maxTokens": 8192,
          "reasoning": true,
          "input": ["text", "image"]
        }
      ],
      "modelOverrides": {
        "my-model": {
          "contextWindow": 200000
        }
      }
    }
  }
}
```

对于使用 `openai-completions` 或 `openai-responses` 的兼容网关，可在已有渠道配置中设置以下 provider 字段。只有网关拒绝或不支持 `prompt_cache_key` 时才需要关闭。省略该开关默认允许发送，具体是否缓存仍由上游决定。

```json
{ "compat": { "supportsPromptCacheKey": false } }
```

例如，将它放在上面 `my-gateway` 的 `api` 同级，保存后执行 `/model refresh my-gateway`。此开关只控制请求中的缓存键。缓存时长（TTL）单独配置。`KIANA_CACHE_RETENTION=long` 请求较长保留时间，但适配器和渠道还须支持相应的 retention 参数（`compat.supportsLongCacheRetention` 控制相关兼容行为），实际 TTL 和缓存行为由渠道决定。没有显式覆盖且不设置该环境变量时使用默认的短保留策略。不同渠道可能不提供缓存用量，详见[交互模式中的缓存观察](interactive-mode.md#请求前缀与缓存观察)。

字段（camelCase）：

| provider 字段 | 类型 | 说明 |
| --- | --- | --- |
| `name` | string | 显示名 |
| `baseUrl` | string | API base URL，也会作用于该 provider 的内置模型与 `/v1/models` 发现 |
| `apiKey` | string | 字面量、`$NAME` / `${NAME}` 环境变量模板，或 `!command` 命令输出 |
| `api` | string | 适配器名，例如 `openai-completions`、`anthropic-messages`、`openai-responses` |
| `discoverModels` | bool | 是否查询该渠道的账号模型目录。设为 `false` 会关闭该渠道的远端发现 |
| `oauth` | `"radius"` | 使用内置 Radius OAuth 流程；要求同时提供 `baseUrl` |
| `headers` | object | 额外请求头；值同样支持 `$NAME` / `!command` |
| `authHeader` | bool | 把解析出的 API key 作为 `Authorization: Bearer` 发送 |
| `compat` | object | OpenAI / 思考兼容层开关（含 `thinkingBudgets` 等） |
| `models` | array 或 object | 支持数组和按 ID 索引的模型映射，使用 `define` 定义或 `override` 覆盖 |
| `modelOverrides` | object | 按模型 ID 覆盖 `api`、`name`、`reasoning`、`contextWindow`、`maxTokens` 等字段 |

模型字段至少要有 `id`；常用字段还有 `name`、`api`、`baseUrl`、`reasoning`、`thinkingLevelMap`、`input`、`contextWindow`、`maxTokens`、`cost`、`headers`、`compat`、`samplingParams`。

解析与叠加规则：

- 支持 JSONC：`//` 行注释和尾逗号会被去掉；**不支持** `/* ... */` 块注释。语法错误和字段校验错误都会指出 `models.json`（或对应文件）的路径与行列，`kiana doctor` 显示同一错误。
- `$NAME`、`${NAME}`、`$$`→`$`、`$!`→`!`；裸 `$`、未闭合 `${` 按字面保留。任一变量取不到非空值，整个模板解析失败。
- `!command` 指定凭据辅助程序。仅在受信任的配置来源和允许执行的情况下，按绝对路径和字面参数调用，超时为 10 秒。自动发现会跳过使用这类密钥或请求头的渠道。
- **运行期条目级容错与诊断**：运行期（`ModelConfig::load_overlays`）按顺序合并 `models.json` 与 `models.d/*.json`，同时支持数组与映射覆写；单个损坏条目会被记录为带文件、provider、model 与位置信息的诊断并跳过，**不再拖垮其余有效模型**。`kiana doctor` 使用相同的模型条目校验规则，接受数组与按 ID 映射，并在字段错误或 JSONC 语法错误时指出文件和行列；`--list-models` 也会汇报条目诊断。
- 没有可用模型且叠加配置有错误时，启动入口优先显示配置文件、字段和可定位的位置，引导修复配置；仍保留其他有效模型的条目级容错。
- **在做**（#863 follow-up，最后核对 2026-12-29）：doctor 报字段错误时根据具体字段路径定位行列，不只指出 provider 或 model 条目的起始位置。
- 同 id 的 provider 会覆盖/合并内置 provider；`models` 与 `modelOverrides` 可叠加作用于内置目录和 `/v1/models` 发现的模型。
- `oauth: "radius"` 缺 `baseUrl` 时，加载阶段能通过，合成 provider 时报错。

## `kiana auth` 子命令

`kiana auth --help` 列出所有认证命令。查看认证状态用 `kiana auth status --json`，
从 stdin 保存 API key 用 `kiana auth login --provider <provider> --api-key-stdin`，
删除存储凭据用 `kiana auth logout <provider>`。详情见 [CLI 认证命令](cli.md#kiana-auth)。

下文的检查与凭据输出命令要求提供 `--provider` 或 `--model`。

### `auth check`

```bash
kiana auth check --provider openai
kiana auth check --provider anthropic --no-refresh
kiana auth check --model gpt-4o --json --credentials
```

| 选项 | 作用 |
| --- | --- |
| `--provider <id>` | 直接检查该 provider |
| `--model <ref>` | 先解析模型，再检查其 provider；可和 `--provider` 同用 |
| `--json` | 输出 JSON；字段顺序 `status`、`provider`、`reason`、`authType`、`credentials` |
| `--credentials` | 额外输出凭据；JSON 中放在 `credentials` 字段 |
| `--no-refresh` | 不刷新 OAuth；使用只读凭据存储，不会创建 `auth.json` |

行为：

- 默认会刷新快过期的 OAuth，并把刷新后的 token 写回存储。
- 非 JSON 输出通常只有 `ready` / `not_ready` / `invalid`；带 `--credentials` 且凭据可用时打印
  凭据本身，否则仍打印状态。
- `--json` 的 `status` 取值：`ready`、`not_ready`、`invalid`。
- `reason` 取值：`provider_not_found`、`credentials_not_configured`、`credential_not_available`、
  `invalid_state`。`credential_not_available` 只在 `--credentials` 取不到非空凭据时出现。
- `authType` 取值：`api_key`、`oauth`。
- 退出码：`0` = ready，`1` = not_ready，`2` = invalid；`check` 执行阶段的参数/运行时错误
  通常也映射为 `2`，而更早发生的未知选项解析可能返回 `1`。
- `--no-refresh --credentials` 会直接返回存储里的 OAuth `access`，**即使它已经过期**，也不会
  触发刷新。需要有效 token 时不要加 `--no-refresh`。

示例：

```bash
kiana auth check --provider openai --json
# {"status":"ready","provider":"openai","authType":"api_key"}

kiana auth check --provider anthropic --no-refresh --json
# {"status":"not_ready","provider":"anthropic","reason":"credentials_not_configured"}
```

### `auth print-api-key`

```bash
kiana auth print-api-key --provider openai
kiana auth print-api-key --provider openai --model gpt-4o
```

- 打印真实请求会使用的 API key，只输出 key 本身（末尾换行）。
- 显式 `--provider` 时，即使没有已保存凭据，也可以从环境变量解析并打印。
- 如果该 provider 已保存的是 OAuth 凭据，会报
  `Provider "<id>" is configured with OAuth, not an API key`。
- 只给 `--model` 时，候选 provider 仅限在当前凭据存储中有记录的 provider；纯环境变量
  认证的 provider 不会被考虑。多个 provider 命中时报
  `Multiple configured providers matched (...). Specify --provider.`。
- 成功退出 `0`；参数/解析/凭据错误退出 `1`，stderr 前缀 `Error:`。

### `auth print-bearer-token`

以下示例使用通过 ChatGPT 登录的 `openai` 渠道。

```bash
kiana auth print-bearer-token --provider openai
kiana auth print-bearer-token --provider openai --min-expiry 1h
```

- 只打印**已保存 OAuth 凭据**的 bearer token；环境变量中的 OAuth token 不会被它导出。
- provider 只有 API key 存储时，报
  `Provider "<id>" is not configured with an OAuth bearer token`。
- `--min-expiry <duration>`：默认 `30m`。取值形如 `1h`、`30m`、`90s`、`500ms`；token 剩余
  有效期低于该值时先刷新，刷新后仍不足则报错。
- 单位比较沿用上游实现的特殊行为：正则接受大小写，但只有小写的 `ms`/`s`/`m` 被识别，其它
  （包括大写 `M`/`S`/`H`）一律按小时计算。建议只使用小写单位。
- `--min-expiry` 只允许用于本子命令；`--json` / `--credentials` / `--no-refresh` 只允许用于
  `auth check`。
- 只给 `--model` 时同样只考虑有存储凭据的 provider。

### 管理存储凭据

Agent 里可用 `/login` 和 `/logout` 管理渠道凭据。使用 `kiana auth login` 保存凭据，使用 `kiana auth logout <provider>` 删除存储凭据。两条命令都不会修改环境变量或 `models.json` 中的认证信息。完整参数见 [CLI 认证命令](cli.md#kiana-auth)。

## 参考

### CLI flags

| Flag | 说明 |
| --- | --- |
| `--provider <name>` | 限制 `--model` 的搜索范围；必须与 `--model` 同用 |
| `--model <pattern>` | 模型 id、`provider/id`，可带 `:<thinking>` |
| `--models <patterns>` | 逗号分隔的循环范围；覆盖 `settings.enabledModels` |
| `--thinking <level>` | 7 个等级之一；非法值只警告并使用默认 |
| `--api-key <key>` | 本次运行使用的 API key；不落盘，不参与 provider 歧义裁决 |
| `--list-models [search]` | 列出认证就绪的模型，可选模糊搜索 |

### settings 键

| 键 | 类型 | 说明 |
| --- | --- | --- |
| `defaultProvider` | string | 默认 provider；与 `defaultModel` 配对 |
| `defaultModel` | string | 默认模型 id；通过 `kiana config set` 或设置文件持久化 |
| `defaultThinkingLevel` | 7 个等级之一 | 全局默认思考等级 |
| `modelThinkingLevels` | record<string, 等级> | 按精确 `provider/id` 覆盖思考等级，不做 glob |
| `enabledModels` | string[] | Kiana 运行时模型范围和初始候选；当前 Agent 会话的 `/model` 列表不按此键过滤 |
| `thinkingBudgets` | object | `minimal`、`low`、`medium`、`high`、`xhigh`、`max` 六档 token 预算 |
| `fastModel` | string | `/fast` 临时使用的 `provider/model` |

settings 的分层与写入方式见 [设置（settings）](settings.md)。

### 其他 `KIANA_*` 环境变量

这些不是 provider key，但会影响模型配置、凭据与会话路径：

| 变量 | 说明 |
| --- | --- |
| `KIANA_CODING_AGENT_DIR` | agent 配置目录；默认 `~/.kiana/agent`，`models.json`、`auth.json` 与 settings 都在其下 |
| `KIANA_CODING_AGENT_SESSION_DIR` | 会话存储目录；被 `--session-dir` 覆盖，详见 [会话、分支与恢复](sessions.md) |
| `KIANA_HTTP_CONNECT_TIMEOUT_MS` | 原生模型 HTTP 连接时限，默认 15000 毫秒。单次 <code>-p</code> 调用从默认预算中给启动、报错和退出预留 2 秒。显式设置时使用完整指定值，接受 1 到 300000 的整数。无效值使用默认时限 |
| `KIANA_API_BASE_URL` | Kiana 托管服务的基础 URL。未设置时设备登录可使用发行包的默认[账号地址](cloud.md#从零部署) |
| `KIANA_INSTALLER_API_BASE` | 托管更新的 release API；默认 `KIANA_API_BASE_URL + /api/installer/releases` |
| `KIANA_PACKAGE_DIR` | 覆盖包目录（用于 Nix/Guix store 路径） |
| `KIANA_OFFLINE` | 设为 `1`/`true`/`yes` 时关闭启动期网络操作 |
| `KIANA_TELEMETRY` | 已定义时覆盖安装遥测设置。`1`/`true`/`yes`/`on` 开启（忽略大小写，保留空白），其他值关闭。未设置时读取 `enableInstallTelemetry` |

### 终端中的模型入口

| 命令 | 说明 |
| --- | --- |
| `/model [provider/model]` | 选择当前会话的模型 |
| `/model info [渠道/型号]` | 查看模型详情和本地观测 |
| `/model refresh [渠道]` | 重读配置和刷新模型目录 |
| `/effort [level]` | 在当前模型支持的范围内调整思考等级 |
| `/fast`、`/fast on`、`/fast off`、`/fast status` | 在 Agent 会话切换或查看快速模式 |

默认模型、默认思考等级和逐模型思考覆盖可通过 `kiana config set` 或设置文件持久化。provider 凭据使用 `kiana auth login` / `kiana auth logout` 管理。

## 限制与排查

### 当前限制

- **`--list-models` 不是完整目录**：只显示认证就绪的模型；没有可用认证时只打印登录引导。
- **`--model` 可以解析到未认证模型**：候选集中在单个 provider（或显式指定 provider）时不看认证，
  真正请求时才可能报没有 API key；用 `--list-models` 先确认。
- **`--api-key` 不持久化**：不会写 `auth.json`；也不会帮助在多个 provider 的同名模型之间做
  选择。
- **旧登录迁移**。若保存了 `openai-codex` 或 Anthropic 订阅凭据，先对原渠道执行 `kiana auth logout`，再按下方登录方式重新配置。
- **打印 bearer token 只认存储的 OAuth**。环境变量不会被导出，
  只给 `--model` 时也只遍历有存储凭据的 provider。
- **退出登录**只清理所选渠道的存储凭据，保留环境变量和 `models.json`。联网退出 OpenAI 时还会尝试撤销当前 ChatGPT 会话。
- **OAuth 刷新依赖网络**：默认 15 秒刷新超时；刷新失败不会静默回退环境变量。CI 里检查认证
  建议加 `--no-refresh`。
- 使用 reasoning effort 的适配器直接映射 6 档枚举（含 `xhigh` / `max`）。需要显式 token budget 的适配器依次查找 `thinkingBudgets`、模型级 `compat.thinkingBudgets` 和内置默认值。
- **`--thinking` 拼错不报错**：只警告并忽略。
- **`models.json` / `models.d/*.json` 注释语法**：只支持 `//` 行注释与尾逗号，不支持 `/* ... */` 块注释；运行期会跳过坏条目并输出诊断。
- **`oauth: "radius"` 依赖 `baseUrl`**：缺了会在合成 provider 阶段报错。
- **CLI 登录与登出**：使用 `kiana auth login` / `kiana auth logout` 管理存储凭据；`kiana login --ephemeral --device-code` 可进行临时设备码配对。

### 常见错误

| 现象 | 原因 | 处理 |
| --- | --- | --- |
| `No models available. ...` | 没有任何认证就绪的模型 | 设置环境变量或使用 `kiana auth login`；再跑 `--list-models` |
| `No API key found for <provider>.` | 选中的 provider 没有 key | 设置对应环境变量、`--api-key`，或使用 `kiana auth login` |
| `Unknown provider "<x>"` | provider id 拼错 | 对照本页表格或运行 `kiana auth status` |
| `Model "<x>" not found` | 裸模型 id 不存在 | `kiana --list-models <x>` 模糊查找 |
| `Model "<x>" is ambiguous across providers: ...` | 同名模型跨多个 provider | 加 `--provider`，或写成 `provider/id` |
| `... Using custom model id.` | 模型不在目录但 provider 存在 | 确认 id 正确；这是警告，按自定义模型继续 |
| `--provider requires --model ...` | 只给了 `--provider` | 补 `--model`，或直接用 `--model provider/id` |
| `Provider "<id>" is configured with OAuth, not an API key` | 用 print-api-key 打印 OAuth provider | 改用 `auth print-bearer-token`，或检查存储凭据 |
| `Provider "<id>" is not configured with an OAuth bearer token` | 用 print-bearer-token 打印非 OAuth provider | 用 `auth print-api-key`，或运行 `kiana auth login` |
| `Multiple configured providers matched (...)` | 只给 `--model` 且多个存储 provider 命中 | 加 `--provider` 收窄 |
| `No usable API key is configured` | 没有存储或环境 key | 配置对应环境变量或运行 `kiana auth login` |
| `Invalid thinking level "<x>". Valid values: ...` | `--thinking` 拼错 | 使用 7 个合法值；注意这只是警告 |
| `Unknown thinking level "<x>". Available levels: ...` | 传入的 thinking 等级不受当前模型支持 | 使用模型目录中声明的等级；非 reasoning 模型只有 `off` |
| `Current model does not support thinking` | 为非 reasoning 模型设置了思考等级 | 换支持 thinking 的模型，或使用 `off` |
| `Warning: errors loading models.json:` | `models.json` 解析/校验失败 | 修正 JSON/字段；`models.json` 是整份拒绝 |
| `Failed to parse models.json: ... (line L column C)` / `Invalid models.json schema: ... (line L column C)` | `models.json` 语法或字段错误 | 按报错中的 `File:` 与行列修正；`kiana doctor` 也会报告同一问题 |
| `Error: Failed to resolve credential` | 凭据存储读取、OAuth 刷新或网络失败 | 检查 `auth.json` 与网络；或 `--no-refresh` 避免刷新 |
| `auth check` 退出 `1` | `not_ready`：provider 未注册或没凭据 | 看 `--json` 的 `reason` 字段 |
| `auth check` 退出 `2` | `invalid`：运行时/读取失败，或执行期参数错误 | 检查 agent 目录权限、models.json 与参数 |
| `kiana auth logout` 后请求仍成功 | 环境变量或 models.json 仍提供 key | 清掉环境变量或修改 models.json；`auth logout` 只管存储凭据 |

更多启动与网络问题见 [故障排查](troubleshooting.md) 和
[遥测与离线](telemetry-and-offline.md)。

## 相关页面

- [快速开始](getting-started.md)：首次认证、`auth check` 与 `--api-key`
- [CLI 参考](cli.md)：完整 flag、子命令、环境变量与退出码
- [交互模式](interactive-mode.md)介绍 `/model`、`/effort` 和 Agent、Work 的入口
- [设置（settings）](settings.md)：`defaultProvider`、`enabledModels`、`thinkingBudgets` 等
- [会话、分支与恢复](sessions.md)：会话里保存的模型选择与 thinking 记录
- [故障排查](troubleshooting.md)：通用启动、网络与凭据问题
