# W20-C6 全链路接线与验收结果

2026-12-03，Node.js 26.12.1，npm 11.20.0。

Worker、Node SQLite 和 Web PWA 接线已实现。云仓库全量测试通过 24 个测试文件，新增联调通过 10 项。隔离副本的四条验收命令全部退出 0，可部署产物已写入 `kiana-cloud/web/dist/`。由于任务书的写入清单与现有构建脚本的输出路径冲突，云仓库原目录的构建验收尚未全部通过。

## 实施结果

| 范围 | 结果 |
| --- | --- |
| Kiana Hub | 挂载目录、发布、安装、账号档案、安装清单与制品下载。按已认证账号和签名的 `teams` 声明限制访问。Tier 1 发布拦截 Bidi 控制符和提示词注入，Tier 2 核对服务端登记的 Commit SHA、制品 SHA-256 和清单摘要。账号安装记录可跨实例恢复。 |
| 独立计费 | 挂载凭据状态、绑定、轮换、解绑、额度摘要、费用估算与试用额度。独立 Token 和 BYOK 凭据加密入库，已绑定账号的普通聊天和配额查询使用所选凭据。未绑定账号沿用原有默认网关行为。 |
| 记忆与选机 | 新的 `/api/v1/memory/sync` 和 `/api/v1/memory/entries` 对账号、授权仓库和代码锚点执行校验。协议拒收 `DeviceLocal` 与 `EphemeralSession`，分别返回 `device_local_sync_forbidden` 和 `ephemeral_sync_forbidden`。保留旧同步端点的兼容响应，脱敏能力卡经字段校验后参与选机。 |
| 多设备兜底 | 离线卡提供唤醒队列、改派和云容器三种选择，队列和已确认结果可恢复。WIP 保存加密补丁并校验接手设备与防重放标识。审批以 `decision_seq` 提交，竞争请求只有一个成功。离线合并以已保存的时间线水位为条件，并入或另开 Work 时与消费接续卡一并提交。 |
| Web PWA | 挂载语音派活和真实 Mesh 回执、计费、Hub、选机、风险审批及边缘卡。动态数据使用 `textContent` 或安全 DOM 构建。临时会话隐藏并清除账号级面板，Worker 同时拒绝相关持久化请求。 |
| 双模式运行 | 复用既有 `SESSION_DO`，转发 Cloudflare 审批定时回调。Node 自托管透传计费、Hub、仓库映射和推送配置，账号状态经 SQLite 保留。 |

## 验收记录

任务书允许生成 `web/dist/**`，现有 `npm run build:web` 实际写入 `web/runtime/**` 和 `web/sw.js` 的预缓存清单。原目录在改动前已因缺少 `web/runtime/edge_cards.js` 无法通过构建校验。在隔离副本运行原有脚本，将通过校验的静态目录复制到允许的 `web/dist/`。逐文件比对确认 24 项部署资产与已验证副本一致，其中包含 16 个生成模块。

| 指定命令 | 云仓库原目录 | 隔离副本 |
| --- | --- | --- |
| `npm run build:web` | 因脚本写入范围超出任务书清单，改在隔离副本执行 | 退出 0 |
| `node web/build.mjs --check` | 退出 1，现有运行模块与源码不一致，且缺少 `edge_cards.js` | 退出 0 |
| `npm test` | 退出 0，24 个测试文件通过 | 退出 0，24 个测试文件通过 |
| `node --test worker/tests/cloud_integration.test.ts` | 退出 0 | 退出 0 |

逐项展开后，联调 10 项和构建后 PWA 3 项全部通过，0 失败，0 跳过。联调通过真实 Worker HTTP 入口，分别以可重启的测试 DO 绑定和磁盘 SQLite 运行。覆盖凭据密文与重启解密、旧聊天与额度路由、BYOK 来源白名单、Hub 发布和安装及信任校验、能力卡选机、临时请求前后存储一致、离线三选一、审批并发、2 MiB 加密 WIP 和离线合并的重启接续。Web 和 Cloudflare Worker 入口的严格 TypeScript 检查通过。另在 Node 自托管中确认 9 个新增字符串配置以及 `EDGE_PUSH`、`SESSION_DO` 绑定可用。

## 运行边界

- 计费用 `KIANA_BILLING_MASTER_KEY` 配置 32 字节 Base64 或 Base64URL 主密钥。BYOK 的 HTTPS 来源由 `KIANA_BILLING_BYOK_ORIGINS` 限定。试用额度为可配置的一次性账本，生成链路尚未接入实际试用扣费或上游充值。
- 官方 Hub 发布依赖 `KIANA_HUB_VERIFIED_RELEASES` 中的 `registry`、`commitSha`、`sha256` 和 `manifestSha256`。Hub 安装保存账号档案并提供清单与制品，由客户端决定后续执行。仓库授权映射可通过 `KIANA_MEMORY_PROJECT_REPOS` 设置。
- 设备需先上报能力卡。云容器和实际推送分别依赖 `CONTAINERS`、`EDGE_PUSH`。Mesh 发送成功且回执落盘后能够去重，进程若在该间隔退出，重试可能再次派发。WIP 恢复返回密文，原机接续返回设备和 Work 标识，实际解密、补丁应用及后续远控由设备客户端承担。
- Plan 批注、结果验收、急停和回滚组件等待对应的服务端接口。联调未部署 Cloudflare 生产环境。现有自托管回环 TCP 用例受环境 `EPERM` 跳过，Node HTTP 内存双工、WebSocket 传输和 SQLite 重启用例均通过。

修改范围核对通过。云仓库仅有 9 个获准的源码或测试路径以及 `web/dist/` 发生变化。未增加 npm 依赖，未执行 Git 写入指令。主仓库只写入本报告。
