# W20-C1 实施与验收报告

按用户计费模块、上游网关入口和专项测试已完成。任务指定的两条验收命令均退出 0。

## 实现

| 改动文件 | 交付内容 |
| --- | --- |
| `kiana-cloud/worker/src/user_billing.ts` | 加密凭据存储、计费轨道切换、体验金、费用预估、Work 预算硬帽和账单归因。 |
| `kiana-cloud/worker/src/upstream_gateway.ts` | 新增 `gatewayFromEnvForUser`，以认证用户 ID 选择凭据，支持生成和配额查询。 |
| `kiana-cloud/worker/tests/user_billing.test.ts` | 10 个专项用例，覆盖凭据生命周期、隔离与篡改检测、体验金并发与过期、预算阈值、账单归因和网关回归。 |

- 每个用户可绑定、轮换和解绑独立的原版 `new-api` Token，也可设置或移除个人 BYOK 配置，并显式切换 `official_pool` 与 `byok`。凭据以从 32 字节服务端主密钥经 HKDF-SHA-256 派生的 AES-256-GCM 密钥加密，每次使用随机 96-bit IV，认证数据绑定用户与凭据用途。状态接口仅返回绑定标志和额度信息，解密后的凭据由服务端网关使用。
- 官方模式只访问原版 `new-api` 主通道，并用用户自己的 Token 查询和生成。BYOK 模式只访问用户配置的上游。凭据缺失时返回 402，凭据读取失败时返回脱敏的 503。新入口默认单次尝试，避免重复发起付费请求。
- 启用体验金策略后，`initializeUser` 为经服务端验证的新用户办理一次额度签发，并可在同一事务中绑定已签发的独立 Token。单人金额、有效期和签发总数可配置。跨账号按已验证主体去重，过期后保留签发记录，并发扣减使用事务，余额不足或过期时拒绝扣减。
- `estimateWorkCost` 根据各步骤输入与输出 Token 区间及单价计算美元和人民币估价范围。人民币默认采用可覆盖的固定参考值 7.2 CNY/USD。 `WorkBudgetGuard` 默认硬帽为 1 美元，用户和策略可收紧。派发前预留费用上限，计入已结算费用和在途预留。达到 80% 时发出一次 `budget_warning`，达到 100% 或下一笔预留将越限时返回 `budget_hard_cap_reached` 与 `final_summary_only: true`，拒绝继续派发。
- `summarizeBilling` 输出 `raw_cost_usd`、`actual_cost_usd`、`prompt_cache_saved_usd` 和 `ptc_saved_usd`，并校验原始费用等于实付费用与两项互不重叠的节省额之和。

## 验收

运行环境为 Node.js v26.12.1。

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cd /home/ctyun/code/kiana-cloud && npm test` | 0 | 21 个测试文件通过，其中包括既有网关和会话测试。 |
| `cd /home/ctyun/code/kiana-cloud && node --test worker/tests/user_billing.test.ts` | 0 | 计费专项测试文件通过。 |
| `node --test --test-isolation=none worker/tests/*.test.ts web/tests/*.test.ts`（在云仓库根目录补充运行） | 0 | 逐项统计为 131 通过、1 跳过、0 失败。计费专项 10 项全部通过。跳过项是并行自托管切片的回环 TCP 测试，当前环境拒绝监听。 |

## 接线边界

本切片交付可注入的服务模块。注册与生产路由在后续统一接线时调用这些入口。体验金目前记入本地额度账本，原版 `new-api` 的独立账号开户、Token 签发和余额注入由接线侧负责。体验金去重与签发总数要求账号共用同一事务存储。实际 Work 派发需要为同一 Work 共用预算实例，并提供可执行的单次费用上限。测试使用模拟上游验证计费凭据和响应脱敏。
