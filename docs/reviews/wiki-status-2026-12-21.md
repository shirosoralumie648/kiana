# Work 生命周期和 Wiki 状态核对记录

对应 [#30](https://github.com/shirosoralumie648/kiana/issues/30)，核对日期为 2026-12-21。以 [901c34e1](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/00-README.md) 为修订前基线。下表中的行号固定到该提交，后续增删段落不影响定位。

## 核对结果

- 扫描 68 个有命中的页面，共 135 个段落，含 4 行代码示例。修订 16 项，保留 119 项。没有改动历史快照目录 `reference/implementation/`。
- 合一终端、进行中列表、派工卡和主动汇报可用。单张工单可查回执，完整证据和独立验收仍在项目。统一查看计划、预算、运行和证据的界面仍需补齐。
- 一并校正 ACP 会话恢复、账号 PM、权限卡按键、导出入口、子代理思考档位、交互审批和嵌套工具的说明。权限相关源码只改注释。
- [扫描脚本](https://github.com/shirosoralumie648/kiana/blob/integration-hardening/scripts/check_wiki_status.py) 使用 `--inventory` 时输出原段落、文件名和行号。对比基线时将同一脚本用于基线的 Wiki。修订后命中 125 项，实际计划标签 1 项。CI 产出 `wiki-plans.md`。日期超过 30 天会提醒维护者复核。

## 逐项核对

记录按脚本输出顺序排列。普通描述中的时间条件与历史实验记录单独判断，代码示例只做清点。

### 00-README.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 1 | [L12](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/00-README.md#L12) | 保留 | 主页界定文档证据等级，防止将目标视作交付。 |

### 04-runtime-flow.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 2 | [L94](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/04-runtime-flow.md#L94) | 保留 | 监听任务尚未调度是脚本取消测试里的竞态条件。 |

### 05-agent-model-and-tools.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 3 | [L42](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/05-agent-model-and-tools.md#L42) | 保留 | 排队工具在启动前取消仍须补齐协议结果。 |
| 4 | [L76](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/05-agent-model-and-tools.md#L76) | 保留 | OpenCode Go 适配器从本机缓存导入，未发现专用远程刷新源。 |

### 06-work-pm-lifecycle.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 5 | [L8](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/06-work-pm-lifecycle.md#L8) | 修订 | 删除重复的状态标签，把具体目标和日期放在对应条目里。 |
| 6 | [L17](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/06-work-pm-lifecycle.md#L17) | 修订 | 用用户还需切换到现场完成的步骤界定部分实现。 |
| 7 | [L18](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/06-work-pm-lifecycle.md#L18) | 修订 | 区分口径定义和带日期的实际计划，避免重复计数。 |
| 8 | [L236](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/06-work-pm-lifecycle.md#L236) | 修订 | 补入合一终端、派工卡、进行中和汇报。按工单和项目分别说明时间线、预算与验收。 |

### 08-data-and-memory.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 9 | [L99](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/08-data-and-memory.md#L99) | 保留 | 说明跨设备能力以可用路径为准，防止以类型定义代替实现。 |

### 09-terminal-ui.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 10 | [L82](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/09-terminal-ui.md#L82) | 保留 | 窗口尺寸变化会中止未完成的点击，属于输入状态。 |

### 12-validation.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 11 | [L55](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/12-validation.md#L55) | 保留 | 回环接口初始化失败时，隔离环境内的修复命令确实不会启动。 |

### 13-release-and-compatibility.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 12 | [L101](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/13-release-and-compatibility.md#L101) | 保留 | 不复用公开版本号是发布操作的前提。 |
| 13 | [L148](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/13-release-and-compatibility.md#L148) | 保留 | 默认分支缺少工作流是手动触发的条件分支。 |
| 14 | [L171](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/13-release-and-compatibility.md#L171) | 保留 | 附件列表可能延迟可见，保留只读重查的时序。 |

### 14-glossary.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 15 | [L22](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/14-glossary.md#L22) | 保留 | 取消无法推断外部操作是否已经生效。 |

### 15-personal-pm-and-work-architecture.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 16 | [L114](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/15-personal-pm-and-work-architecture.md#L114) | 保留 | 存在进行中的受影响委派时，登记和章程修改仍有约束。 |

### 16-work-teams.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 17 | [L123](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/16-work-teams.md#L123) | 保留 | 待认领和已接单的派工有不同的停止语义。 |

### decisions/ADR-W02.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 18 | [L39](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/decisions/ADR-W02.md#L39) | 保留 | 存储锁未经验证时的只读约束属于 ADR 的兼容条件。 |

### decisions/ADR-W04.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 19 | [L16](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/decisions/ADR-W04.md#L16) | 保留 | 未应用的项目授权会在拒绝或撤销时丢弃。 |

### decisions/ADR-W11.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 20 | [L52](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/decisions/ADR-W11.md#L52) | 修订 | ACP v2 已支持会话列表、恢复与关闭，写明目录、活动状态和回放范围。 |

### decisions/work-orchestration.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 21 | [L181](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/decisions/work-orchestration.md#L181) | 保留 | 跨会话工作树清理需要考虑未恢复的工作记录。 |
| 22 | [L550](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/decisions/work-orchestration.md#L550) | 保留 | Context Shadow 的 is_enforced() 仍返回 false。 |

### maintainer/common-pitfalls.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 23 | [L147](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/maintainer/common-pitfalls.md#L147) | 保留 | 要求维护者为未验证的结论给出证据和核对路径。 |

### maintainer/execution-deep-dive.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 24 | [L51](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/maintainer/execution-deep-dive.md#L51) | 保留 | 建立启动期设置时还未授予项目信任，防止提前加载项目配置。 |

### product/acceptance.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 25 | [L17](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/product/acceptance.md#L17) | 修订 | 标清旧版未覆盖的界面，补上本轮 GNOME 键盘测试及当前功能入口。 |
| 26 | [L19](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/product/acceptance.md#L19) | 修订 | 指明是当次 OpenCode Go 构建，避免与后续目录刷新混淆。 |
| 27 | [L29](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/product/acceptance.md#L29) | 保留 | 当轮取消键缺少真实终端记录，本轮标签切换不能补证取消。 |
| 28 | [L31](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/product/acceptance.md#L31) | 保留 | 历史验收边界的标题用于区分当时的失败和未测项目。 |
| 29 | [L37](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/product/acceptance.md#L37) | 保留 | 长命令取消的副作用与账本没有该轮实测记录。 |
| 30 | [L106](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/product/acceptance.md#L106) | 保留 | 迁移前的 G0 至 G4 与平台证据不能用今天的结果倒填。 |

### product/agent-and-work-contract.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 31 | [L81](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/product/agent-and-work-contract.md#L81) | 修订 | 分开早期自报和账号 PM 测试，注明同机隔离审批与实体设备验证的差别。 |

### reference/ARCHITECTURE.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 32 | [L2125](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/ARCHITECTURE.md#L2125) | 保留 | 旧版 TypeScript 移植报告记录了当时 OAuth 取消覆盖范围，页首已注明历史性质。 |

### reference/agent-paper-index.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 33 | [L73](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/agent-paper-index.md#L73) | 保留 | 研究建议是在计划内写同步点，属于普通句子。 |
| 34 | [L148](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/agent-paper-index.md#L148) | 保留 | 研究建议保留进行中的工具调用与结果配对。 |

### reference/desk-model-probe.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 35 | [L42](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/desk-model-probe.md#L42) | 保留 | 探测时第一轮只入队、第二轮接单，属于当次观测。 |
| 36 | [L86](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/desk-model-probe.md#L86) | 保留 | 相册首次派工时未开工，需与后续执行结果分开记录。 |
| 37 | [L108](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/desk-model-probe.md#L108) | 保留 | 轮数耗尽且未通过验收是实测反例。 |

### reference/research-agent-work.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 38 | [L19](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/research-agent-work.md#L19) | 修订 | 区分消息时间线和账号 PM 派工，继续注明缺少完整 A2A 协议。 |
| 39 | [L58](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/research-agent-work.md#L58) | 保留 | 依赖失效可暂停下游，未找到自动重写或跨设备重排实现。 |
| 40 | [L153](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/research-agent-work.md#L153) | 保留 | 参考项目审查模板要求记录未采纳理由。 |

### reference/spec/GAPS.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 41 | [L92](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/GAPS.md#L92) | 修订 | 保留当时的依赖建议，补记根清单已固定 x11rb 和 objc2-app-kit，未声明 arboard。 |

### reference/spec/README.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 42 | [L24](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/README.md#L24) | 保留 | 技术规格目录说明提醒读者按历史材料使用。 |

### reference/spec/ai-api-anthropic-openai.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 43 | [L740](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-api-anthropic-openai.md#L740) | 保留 | 流式属性还未输出起始片段时须补前缀，属于格式边界。 |
| 44 | [L5600](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-api-anthropic-openai.md#L5600) | 保留 | 旧适配器移植规格要求复现模板变量缺失时的原行为。 |

### reference/spec/ai-api-other.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 45 | [L84](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-api-other.md#L84) | 保留 | 为未结束且无时长的消息补计时是旧流实现的条件。 |

### reference/spec/ai-auth.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 46 | [L857](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-auth.md#L857) | 保留 | OAuth 服务在回调前关闭需结束等待，属于异常路径。 |
| 47 | [L1315](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-auth.md#L1315) | 保留 | OAuth 先校验配置再发送请求，保留无请求断言。 |
| 48 | [L2220](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-auth.md#L2220) | 保留 | 关闭回调服务器时仍在等待的请求要得到错误。 |
| 49 | [L2401](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-auth.md#L2401) | 保留 | 写入开始前和开始后的取消策略不同，避免丢写。 |

### reference/spec/ai-core.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 50 | [L817](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-core.md#L817) | 保留 | 模块未加载是当时 Node 和浏览器启动竞态的分支。 |
| 51 | [L1618](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-core.md#L1618) | 保留 | push 和 done 的先后顺序用于复现结束事件时序。 |
| 52 | [L1661](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-core.md#L1661) | 保留 | 增量 JSON 会省略未开始的键值对。 |
| 53 | [L2619](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ai-core.md#L2619) | 保留 | 手工补充的 Copilot 模型属于当时的目录生成规格，不能作为当前远端目录。 |

### reference/spec/ca-builtin-extensions.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 54 | [L203](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-builtin-extensions.md#L203) | 保留 | BM25 检索的候选是未向模型声明的工具。 |
| 55 | [L2199](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-builtin-extensions.md#L2199) | 保留 | 连接建立前仍需渲染历史 MCP 调用。 |
| 56 | [L4579](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-builtin-extensions.md#L4579) | 保留 | 工具激活前的候选过滤规则。 |
| 57 | [L7059](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-builtin-extensions.md#L7059) | 保留 | 当前 MCP 协商常量最高为 2025-11-25。解析部分新字段不代表整版协议可用。 |

### reference/spec/ca-cli.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 58 | [L81](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-cli.md#L81) | 保留 | CLI 的移植先后顺序说明规范缺失时应参考哪份历史接口。 |
| 59 | [L2081](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-cli.md#L2081) | 保留 | 跨单元依赖在规范编写期间的临时约定。 |

### reference/spec/ca-config-models.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 60 | [L611](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-config-models.md#L611) | 保留 | 保存设置前按持锁状态决定是否加锁。 |
| 61 | [L2754](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-config-models.md#L2754) | 保留 | 模型清单尚未保存时需要空列表回退。 |
| 62 | [L4059](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-config-models.md#L4059) | 保留 | 旧站点路由缺失是当时的测试输入，未声称当前部署状态。 |
| 63 | [L4197](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-config-models.md#L4197) | 保留 | 防止全局 fetch 重复安装的初始条件。 |

### reference/spec/ca-extensions.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 64 | [L584](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-extensions.md#L584) | 保留 | MCP 工具声明前 renderer 可返回空值。 |
| 65 | [L2919](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-extensions.md#L2919) | 保留 | 内置页头构建前忽略回调，是旧 UI 初始化约束。 |
| 66 | [L4752](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-extensions.md#L4752) | 保留 | 记录加载阶段声明提交时序的历史问题。 |
| 67 | [L5058](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-extensions.md#L5058) | 保留 | 仅在新工作目录缓存未命中时发出提示。 |
| 68 | [L5143](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-extensions.md#L5143) | 保留 | MCP 服务器变化监听器的首次通知需去重。 |

### reference/spec/ca-interactive-components.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 69 | [L860](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-interactive-components.md#L860) | 保留 | 未落盘消息与历史消息的渲染上下文不同。 |

### reference/spec/ca-interactive-mode.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 70 | [L4126](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-interactive-mode.md#L4126) | 保留 | 旧交互模式的页头初始化顺序及资源释放规则。 |
| 71 | [L7380](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-interactive-mode.md#L7380) | 保留 | 早期调用时滚动视图可以为空。 |

### reference/spec/ca-resources.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 72 | [L4393](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-resources.md#L4393) | 保留 | 依赖安装完成前保留标记，用于故障恢复。 |

### reference/spec/ca-rpc-print.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 73 | [L1417](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-rpc-print.md#L1417) | 保留 | 无持久文件时分支请求应提示先保存。 |

### reference/spec/ca-session.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 74 | [L2614](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-session.md#L2614) | 保留 | 尾部超长行处理取决于是否已有完整行。 |

### reference/spec/ca-tools-compaction-export.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 75 | [L242](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-tools-compaction-export.md#L242) | 保留 | 截断首行的条件与普通按行截断不同。 |
| 76 | [L4403](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/ca-tools-compaction-export.md#L4403) | 保留 | 工具结果到达前即可预渲染调用。 |

### reference/spec/chord-core.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 77 | [示例 L539](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/chord-core.md#L539) | 保留 | 代码示例标记尚未提交的工厂执行。 |
| 78 | [示例 L1941](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/chord-core.md#L1941) | 保留 | 连接建立前的错误文本有专门的格式断言。 |

### reference/spec/chord-rest.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 79 | [示例 L1139](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/chord-rest.md#L1139) | 保留 | 示例声明集合在工厂安装前独立存在。 |

### reference/spec/design-extension-runtime-risk-first.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 80 | [L1122](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/design-extension-runtime-risk-first.md#L1122) | 保留 | 旧 QuickJS 试验只覆盖模拟 fetch，不能用其他传输测试代替真实网络验证。 |

### reference/spec/design-extension-runtime-rquickjs-native-bindings.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 81 | [L1887](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/design-extension-runtime-rquickjs-native-bindings.md#L1887) | 保留 | 旧版本 shim 在注入全局对象前访问会报错，属于版本记录。 |

### reference/spec/durable-harness.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 82 | [示例 L1576](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/durable-harness.md#L1576) | 保留 | 接口示例注明何时没有顺序任务标识。 |

### reference/spec/durable-rest.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 83 | [L2197](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/durable-rest.md#L2197) | 保留 | 提交失败且状态未接管时需要清理。 |
| 84 | [L2803](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/durable-rest.md#L2803) | 保留 | 尚未写入溢出区时才累计当前块的字节数。 |
| 85 | [L4409](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/durable-rest.md#L4409) | 保留 | 旧设计为另一 crate 未就绪时预留 trait，属于移植顺序。 |

### reference/spec/env-evals-durable-testing.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 86 | [L816](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/env-evals-durable-testing.md#L816) | 保留 | 写入器接手前的缓冲字节是流量控制的口径。 |
| 87 | [L1189](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/env-evals-durable-testing.md#L1189) | 保留 | 选择区域未设置结束位置时使用默认值。 |
| 88 | [L2904](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/env-evals-durable-testing.md#L2904) | 保留 | 溢出开始前累计行数，属于历史测试条件。 |

### reference/spec/telemetry-mcp.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 89 | [L3200](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/telemetry-mcp.md#L3200) | 保留 | 遍历期间删除未访问元素的行为是迭代契约。 |
| 90 | [L3225](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/telemetry-mcp.md#L3225) | 保留 | 未连接和已连接但没有工具是两种状态。 |
| 91 | [L3342](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/telemetry-mcp.md#L3342) | 保留 | 进程已退出而 close 事件仍在等待分派，需防止重复通知。 |

### reference/spec/tui-core.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 92 | [L6834](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/tui-core.md#L6834) | 保留 | Unreleased 指上游变更日志中的原始分组，不描述 Kiana 发布状态。 |

### reference/spec/tui-text.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 93 | [L5298](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/spec/tui-text.md#L5298) | 保留 | 旧补全提供方缺少触发字符属性时走默认路径。 |

### reference/work-command-matrix.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 94 | [L403](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/work-command-matrix.md#L403) | 保留 | 在项目计划里标注 WP22 复用路径是旧验收动作，未声明功能进度。 |
| 95 | [L441](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/work-command-matrix.md#L441) | 保留 | 缺少 hook 是 doctor 异常场景的输入条件。 |
| 96 | [L704](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/reference/work-command-matrix.md#L704) | 保留 | 标题说明旧计划保留了哪些工程工作项。 |

### user/agent-and-work.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 97 | [L154](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/agent-and-work.md#L154) | 保留 | 取消派工仍受未接单状态限制。 |
| 98 | [L264](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/agent-and-work.md#L264) | 保留 | 无审批通道时权限检查会停止，不能凭命令文本认定验证通过。 |
| 99 | [L359](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/agent-and-work.md#L359) | 保留 | waitingFor 只包含没有满足条件的依赖。 |
| 100 | [L512](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/agent-and-work.md#L512) | 保留 | 计划中的执行者是分配预算时的计数对象。 |
| 101 | [L518](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/agent-and-work.md#L518) | 保留 | 用量或价格无法确认时预留额度不能直接释放。 |
| 102 | [L520](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/agent-and-work.md#L520) | 保留 | 异常退出后的检查点与未结算预算有关，不能原地重启。 |

### user/cli.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 103 | [L481](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/cli.md#L481) | 保留 | 事件服务启动与模型凭据是否已配置相互独立。 |
| 104 | [L764](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/cli.md#L764) | 保留 | 连接计划是权限配置对象，此处在说明命令行参数。 |

### user/daemon.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 105 | [L31](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/daemon.md#L31) | 保留 | 进程中断会停止仍在执行的任务，需回项目核对。 |

### user/getting-started.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 106 | [L7](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/getting-started.md#L7) | 保留 | 本地二进制缺失时先构建，属于体验流程前提。 |

### user/interactive-mode.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 107 | [L109](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/interactive-mode.md#L109) | 保留 | 未发送的草稿和队列只在当前进程保留。 |
| 108 | [L158](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/interactive-mode.md#L158) | 保留 | 退出选择面板时可以放弃待确认的模型设置。 |

### user/kiana-ide.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 109 | [L22](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/kiana-ide.md#L22) | 保留 | Windows 发布者签名及 macOS Developer ID、公证仍需证书。 |
| 110 | [L47](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/kiana-ide.md#L47) | 保留 | 拒绝审批只阻止待执行操作，不会撤销已发生的改动。 |

### user/models-and-providers.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 111 | [L33](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/models-and-providers.md#L33) | 保留 | 未配置托管模型时服务端可返回空目录。 |
| 112 | [L77](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/models-and-providers.md#L77) | 保留 | 模型刷新结果可以与尚未应用的本地设置并存。 |
| 113 | [L105](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/models-and-providers.md#L105) | 保留 | 诊断为空表明该协议没有对应诊断，不能据此推断模型能力。 |
| 114 | [L148](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/models-and-providers.md#L148) | 保留 | OpenCode Go 的缓存与手工配置是没有服务端目录时的有效途径。 |

### user/permissions.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 115 | [L144](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/permissions.md#L144) | 修订 | 按默认终端代码更正风险提示、选择与提交按键、会话授权及 RPC 列表回退。 |
| 116 | [L435](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/permissions.md#L435) | 修订 | 区分会话初始化的规则诊断与权限报告，doctor 仍不直接列出逐条诊断。 |

### user/personal-desk-web.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 117 | [L41](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/personal-desk-web.md#L41) | 保留 | 没有选模型时仍可查看工作进度，是页面的空状态。 |
| 118 | [L75](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/personal-desk-web.md#L75) | 保留 | 未运行的测试不能从文件检查通过推导为已验收。 |

### user/project-instructions.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 119 | [L89](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/project-instructions.md#L89) | 保留 | 按路径逐层载入项目指令需要跳过已处理的目录。 |

### user/sessions.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 120 | [L38](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/sessions.md#L38) | 修订 | /export 只提供命令行提示，补充分支入口与实际导出方式。 |
| 121 | [L412](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/sessions.md#L412) | 保留 | 现有回退入口为 /rewind 和 /undo，未找到三个旧命令的分派。 |

### user/skills-and-extensions.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 122 | [L93](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/skills-and-extensions.md#L93) | 保留 | 资源解析器接受 fork，未发现技能激活时启动子代理的分支。 |
| 123 | [L94](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/skills-and-extensions.md#L94) | 保留 | hooks 作为元数据保留，未发现激活作用域安装逻辑。 |

### user/subagents.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 124 | [L25](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/subagents.md#L25) | 保留 | 离线检查点里的在途执行者只投影为暂停。 |
| 125 | [L169](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/subagents.md#L169) | 修订 | 枚举 effort 已参与档位选择，说明覆盖次序、模型限制与数值预算的差别。 |
| 126 | [L311](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/subagents.md#L311) | 修订 | 交互模式已等待审批代理返回决定，补充授权绑定失效与无代理时的行为。 |
| 127 | [L314](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/subagents.md#L314) | 修订 | 嵌套工具调用受子代理权限和可见工具集约束，删去借用父权限的旧限制。 |
| 128 | [L391](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/subagents.md#L391) | 保留 | Shadow 的强制裁剪开关仍不可用。 |

### user/telemetry-and-offline.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 129 | [L67](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/telemetry-and-offline.md#L67) | 保留 | 成功上报标记用于判断当前版本是否需要再次上报。 |

### user/tools.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 130 | [L307](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/tools.md#L307) | 保留 | apply_patch 的 freeform 开关仍会报告不支持，实际 schema 不变。 |

### user/troubleshooting.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 131 | [L642](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/troubleshooting.md#L642) | 保留 | E_NOT_IMPLEMENTED 是宿主的能力错误码。 |
| 132 | [L654](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/troubleshooting.md#L654) | 保留 | 交接缺项是 E_HANDOFF_INCOMPLETE 的排障条件。 |

### user/web.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 133 | [L37](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/web.md#L37) | 保留 | 常规会话权限入口没有读取 web.fetch.preapprovedHosts。 |

### user/work-teams.md

| 序号 | 原段落 | 处理 | 理由 |
| --- | --- | --- | --- |
| 134 | [L76](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/work-teams.md#L76) | 保留 | 团队摘要按待交付分工筛选。 |
| 135 | [L181](https://github.com/shirosoralumie648/kiana/blob/901c34e12100c7b718b69685d59f6a0f7f43260c/docs/wiki/user/work-teams.md#L181) | 保留 | 停止后只会尝试取消未接单的派工，已认领工作留在现场。 |

## 2026-12-22 增量复核

从首次修订到 [1570fa37](https://github.com/shirosoralumie648/kiana/commit/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211)，再次按文件名和段落内容比对。原有 125 项中 121 项未变，3 项经修订后不再命中，1 项更新后仍命中，另外新增 2 项。当前共 124 项，其中 1 项标为计划中，最后核对日期为 2026-12-21。

| 页面 | 处理 | 理由 |
| --- | --- | --- |
| [decisions/work-orchestration.md L550](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/docs/wiki/decisions/work-orchestration.md#L550) | 更新原说明 | 快照仍然只读。PM 编辑有独立开关和撤销流程，旧文中“未实现”的限制已经过时。 |
| [user/subagents.md L427](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/docs/wiki/user/subagents.md#L427) | 更新原说明 | 文档现在区分捕获、预览和实际发送给模型的上下文。仅生成预览不会把编辑记为已应用。 |
| [user/sessions.md L42](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/docs/wiki/user/sessions.md#L42) | 更新原说明 | `/tree` 已能切换分支，`/name` 是 `/rename` 的别名。独立副本使用 `--fork`，导出使用 `/export`。 |
| [user/work-teams.md L76](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/docs/wiki/user/work-teams.md#L76) | 更新命中段落 | [内置技能表](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/crates/kiana-resources/src/system_prompt/pmp.rs#L39) 已从四项扩展到九项。“尚未交付”描述任务筛选条件，仍需保留。 |
| [reference/control-protocol-v3.md L51](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/docs/wiki/reference/control-protocol-v3.md#L51) | 保留新增说明 | [协议清单](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/protocol/manifest.json#L404) 已登记 `portfolio.list`，[实时适配器](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/crates/kiana-server/src/v3_control/live_adapter.rs) 仍缺对应列表投影。 |
| [reference/handoff-trials.md L9](https://github.com/shirosoralumie648/kiana/blob/1570fa376fdbc8e3a0e80f6605a3155f9e2a0211/docs/wiki/reference/handoff-trials.md#L9) | 保留新增说明 | 这组实验只覆盖受限选择和真实宿主交接。自由生成补丁和多轮返工仍在这组实验的验证范围之外。 |
