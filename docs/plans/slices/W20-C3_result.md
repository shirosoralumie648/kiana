# W20-C3 Kiana Hub 清单、三级信任与注册中心

2026-12-03，Linux x86_64，Node.js 26.12.1，npm 11.20.0。

**两条指定验收命令均退出 `0`。** 全量运行通过 21 个测试文件，Hub 专项展开后 12 项通过。

## 实现与验证

| 项目 | 实现与证据 |
| --- | --- |
| 清单与激活 | `manifest.ts` 校验 `skill`、`prompt`、`mcp_connector`、`agent_profile`、`extension`、`theme_rule_pack` 和 `workflow_bundle`。接受扁平 Hub 清单，以及在 `extensions["ai.kiana.hub"]` 中声明 Hub 字段的 Agent Plugins 1.0.0 `plugin.json`。Hub 发布要求提供版本和资产类型。清单声明工具、网络主机和 `KIANA_MCP_*` 环境变量名，扩展入口须匹配 JS、TS 或 WASM 运行时。默认按关键词或相对路径 glob 激活，支持显式 `alwaysOn`。测试验证 55 个未匹配资产全部保持未激活。 |
| Tier 1 | `trust.ts` 对 `skill`、`prompt`、`theme_rule_pack` 的 UTF-8 载荷和清单字符串进行特征扫描。命中指定 Unicode Bidi 或 Tag 控制字符、常见指令劫持或越权数据外泄指令时拒绝发布。风险报告包含类别和字段，Unicode 命中同时给出码点与位置。扫描依据内置特征，实际覆盖以测试中的样例为准。 |
| Tier 2 | Verified 来源由受信服务端解析器确认，解析器接收本次发布的清单、载荷和完整性声明。发布必须提供 40 位十六进制 `commitSha` 和 64 位小写十六进制 `sha256`，服务端以实际载荷字节计算摘要。缺字段、格式错误或摘要不符均拒绝写入。默认投影冻结可执行能力，直到设备完成 Verified 执行确认。 |
| Tier 3 与企业策略 | Tier 3 标记 `requiresExplicitTrust`，Hooks、MCP 和扩展默认冻结，设备通过 `projectHubTrust` 传入显式信任后可解除该层冻结。企业锁定模式只接受官方 Verified 或管理员精确列入白名单的私有注册源。发布、搜索、安装、下载及安装列表同步均应用来源策略。 |
| 发布、检索与组合包 | `registry.ts` 以不可变发布 ID 存储清单和独立载荷，元数据和载荷以同一批次写入。支持按类别、关键词和等级检索。私有包仅发布账号可读，团队包要求当前团队成员身份，公开包可匿名读取。组合包以 ID 和类型固定成员，发布时检查成员覆盖组合包的发布范围，读取时重新检查权限与策略，并返回每个成员独立的安装元数据和信任投影。 |
| PortableProfile | `routes.ts` 导出 `handleHubRequest(request, store, policy)`。安装列表按已认证账号存储，逐项安装和移除。同一账号的设备共享安装记录，列表读取时过滤已失去访问权或不符合当前策略的条目。设备的显式信任和 Verified 确认保留在客户端。 |

清单结构参考 [Agent Plugins 1.0.0 规范 §5、§8](https://agent-plugins.org/specification)。

## 接入边界

路由使用 `/api/v1/hub` 前缀。`/packages` 提供发布和检索，`/packages/:id/install` 返回清单、信任投影及 SHA-256 元数据，`/packages/:id/artifact` 返回原始载荷。`/profile` 读取账号安装列表，`PUT` 或 `DELETE /profile/:id` 更新单项记录。发布支持 UTF-8 和 base64 载荷，解码后上限为 1 MiB，JSON 请求体上限为 2 MiB。

本切片交付独立路由与可注入存储，默认实现使用内存。生产接入需要提供账号、团队成员关系、官方来源证明与持久存储绑定。Worker 入口挂载、Web 界面和真实设备安装属于后续批次。此次写入范围限于 `worker/src/hub/**`、`worker/tests/hub_registry.test.ts` 和本报告。Git 仅用于读取状态，运行时使用仓库原有 Node/Web API。

## 验收记录

```bash
cd /home/ctyun/code/kiana-cloud && npm test
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/hub_registry.test.ts
```

| 命令 | 最终退出码 | 结果 |
| --- | ---: | --- |
| `npm test` | 0 | 通过 21 个测试文件，0 个失败。实施期间一次并行工作区运行的 `self_host.test.ts` 文件失败，随后直接复验与两次全量运行通过。 |
| `node --test worker/tests/hub_registry.test.ts` | 0 | Hub 测试文件通过。使用 `--test-isolation=none` 展开后 12 项通过，0 项失败，0 项跳过。 |

补充验证中，Hub 及其直接依赖通过独立的严格 TypeScript 检查。现有 SQLite 适配器的内存数据库冒烟测试通过，两个注册中心实例可以共享账号安装记录，并读回完全一致的载荷。额外执行完整 Worker 类型检查仍退出 `2`。使用仓库默认配置时，`self_host/**` 缺少 Node 类型定义。临时从现有本地缓存传入 Node 类型后，仍在 `self_host/server.ts` 和 `self_host/websocket.ts` 分别报 Web Stream 和 Buffer 类型不匹配。
