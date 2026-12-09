# Slice `W26-C2`: `kiana-cloud` 企微 / 飞书 / 钉钉免公网 IP 长连接适配器、交互式审批卡片路由与 `/gateway` 扫码配对契约

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（独立零 npm 依赖 TypeScript/Node 仓库，**禁止修改 `/home/ctyun/code/kiana` 内任何代码文件**，仅将最终中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W26-C2_result.md`）。
- **唯一可修改路径**：
  - `/home/ctyun/code/kiana-cloud/worker/src/im_long_conn.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/worker/tests/im_long_conn.test.ts`（新建）
  - `/home/ctyun/code/kiana/docs/plans/slices/W26-C2_result.md`
- **绝对禁止修改**：`worker/src/index.ts`、`worker/src/im_bot.ts`、`worker/src/im_routes.ts`、`worker/src/cloud_pm_timeline.ts`、`web/**`、`deploy/**`；禁止引入任何 npm 依赖；禁止任何 `git` 写操作。
- **权威参考**：阅读 `/home/ctyun/code/kiana/docs/specs/KIANA_MASTER_PRD_v2.md` §9.5（企微/飞书/钉钉免公网 IP 长连接与 `/gateway` 扫码）及现有 `/home/ctyun/code/kiana-cloud/worker/src/im_bot.ts`、`worker/src/im_nonce.ts`、`worker/src/edge_fallbacks.ts`。

## 2. 核心设计清单
1. **三大国产办公 IM 免公网 IP 长连接状态机（`worker/src/im_long_conn.ts`）**：
   - 支持 **企业微信（WeCom）**、**飞书（Feishu/Lark WS 长连接事件框架）** 与 **钉钉（DingTalk Stream Mode 长连接）** 三类出站长连接适配器抽象（不依赖公网回调 IP，兼容出站 443 WSS）：
     - 统一连接生命周期状态机（`disconnected` / `connecting` / `connected` / `reconnecting` / `auth_failed`），带抖动指数退避重连、心跳超时探测与优雅断开；
     - 收到平台推送帧后自动校验签名/时间戳防重放（复核时间窗 ≤ 300s + nonce 去重）、并在处理前按平台协议回发 ACK 帧避免平台反复重推！
2. **结构化交互式审批卡片构建与回调 CAS 路由**：
   - 为企微、飞书（Interactive Card 2.0）、钉钉（ActionCard / Interactive Card）构建统一的红/黄/绿三级风险审批卡片载荷（含 Work 摘要、设备标签、操作命令/路径安全截断、一键“批准 / 拒绝”回调动作与绑定的 `approval_id` + `decision_seq` + `nonce`）；
   - 接收 IM 交互点击回调后执行严格身份校验（绑定已授权的 `user_id` + 渠道外部账号 ID，拒绝未绑定或伪造操作人）并产出标准化 `ApprovalDecisionInput` 对接 `decision_seq` CAS 仲裁，处理完成后自动生成**卡片就地更新载荷（置灰/标注 `✓ 已由某某在桌面端/IM 处理`）**防止重复点击！
3. **`/gateway` 局域网 / 隧道一次性扫码配对令牌契约**：
   - 定义并实现 `/gateway` 扫码配对短生命周期二维码载荷生成与核销（`kiana://pair?...` / HTTPS 通用配对 URL，携带一次性高熵令牌、TTL ≤ 180s、设备指纹与可选直连/中继端点提示，严格一次性消费防重放，严禁在 URL 中携带长期主令牌或明文密钥！）。
4. **全面单元测试（`worker/tests/im_long_conn.test.ts`）**：
   - 使用注入式模拟 WebSocket / 帧通道测试企微/飞书/钉钉长连接握手、心跳、断线指数退避重连、重放拦截、三平台审批卡片生成与已处理更新、未授权操作人拦截，以及 `/gateway` 扫码令牌一次性消费与过期拒绝！

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/im_long_conn.test.ts
cd /home/ctyun/code/kiana-cloud && npm test
```
