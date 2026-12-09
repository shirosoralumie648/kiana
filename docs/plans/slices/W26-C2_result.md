# W26-C2 实施与核验结果

核验时间：2026-12-03，运行环境：Node.js v26.12.1，TypeScript 6.0.3（零 npm 依赖）。

企微 / 飞书 / 钉钉三大国产办公 IM 免公网 IP 出站长连接状态机、红/黄/绿三级交互式审批卡片构建与回调 CAS 路由以及 `/gateway` 一次性扫码配对令牌契约均已完成并核验通过。

## 交付清单

| 文件 | 核验内容 |
| --- | --- |
| `/home/ctyun/code/kiana-cloud/worker/src/im_long_conn.ts` | 1) 三平台免公网 IP 出站 WSS 长连接状态机 `ImLongConnection`（`disconnected` / `connecting` / `connected` / `reconnecting` / `auth_failed`），支持企微 `openws.work.weixin.qq.com` 订阅握手、飞书 `pbbp2` Protobuf 帧与分片重组、钉钉 Stream Mode 网关发现与系统心跳；内置抖动指数退避重连、心跳超时探测、300s 时间窗防重放与 nonce 去重、HMAC-SHA256 签名校验与处理前协议 ACK 回发；<br>2) 三平台红/黄/绿三级风险交互式审批卡片构建器 `buildImApprovalCard`（自动脱敏截断命令与路径，绑定 `approval_id`、`decision_seq`、`nonce`）、严格绑定操作人与租户校验的 CAS 回调路由器 `routeImApprovalCallback` 以及就地更新置灰载荷生成器 `buildImApprovalCardUpdate`（`✓ 已由某某在桌面端/IM处理`）；<br>3) `/gateway` 扫码一次性高熵配对令牌 `GatewayPairingTokens` 与解析器 `parseGatewayPairingUrl`（支持 `kiana://pair?...` 与 `https://<origin>/gateway#...`、256-bit 一次性令牌、TTL ≤ 180s、设备指纹绑定、严格一次性消费防重放，禁止在端点提示中携带凭据或查询参数）。 |
| `/home/ctyun/code/kiana-cloud/worker/tests/im_long_conn.test.ts` | 30 项专项单测：企微/飞书/钉钉出站 WSS 握手与心跳、心跳超时自动重连、签名与新鲜度验证 + 先 ACK 后派发 + 防重放、飞书原生 Protobuf 分片重组、钉钉原生 Stream EVENT ACK、抖动指数退避与重连复位、企微鉴权失败终态 `auth_failed`、企微原生 5 秒内原位卡片更新、三平台三级风险审批卡片脱敏截断与操作人防伪造拦截、CAS 并发仲裁与桌面端优先胜者卡片更新、以及 `/gateway` 256-bit 一次性扫码配对并发消费/精确过期边界/恶意端点拒绝验证。 |

## 实测验收记录

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cd /home/ctyun/code/kiana-cloud && node --test --test-isolation=none worker/tests/im_long_conn.test.ts` | 0 | 30/30 通过，0 失败，0 跳过 |
| `cd /home/ctyun/code/kiana-cloud && npm test` | 0 | 223/223 全量测试通过（含 26 个测试文件） |
| `tsc --noEmit --strict --target ES2024 --module NodeNext --lib ES2024,DOM,DOM.Iterable --allowImportingTsExtensions --erasableSyntaxOnly --verbatimModuleSyntax worker/src/im_long_conn.ts` | 0 | 严格 TypeScript 校验 0 报错 |

## 边界说明

- 本切片保持零 npm 依赖，未修改 `/home/ctyun/code/kiana` 内任何代码文件，未执行任何 `git` 写操作。
- 路由挂载、Durable Object / Node SQLite 双模持久化接入与 Web PWA 接线由合拢切片 `W26-C3` 完成。
