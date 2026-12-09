# Slice `W20-C5`: `kiana-cloud` Phase 3B/4B — 移动端 4 大碎片交互模块 + Kiana Hub 前端浏览与 3 分钟 Aha Moment 组件

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（独立零 npm 依赖 TypeScript/Node 仓库，**禁止修改 `/home/ctyun/code/kiana` 内任何代码文件**，仅将最终中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C5_result.md`）。
- **唯一可修改路径**：
  - `/home/ctyun/code/kiana-cloud/web/src/mobile_voice_work.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/web/src/edge_cards.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/web/src/hub_ui.ts`（新建）
  - `/home/ctyun/code/kiana-cloud/web/tests/mobile_and_hub_ui.test.ts`（新建）
  - `/home/ctyun/code/kiana/docs/plans/slices/W20-C5_result.md`
- **绝对禁止修改**：`worker/**`、`web/src/app.ts`、`web/src/api.ts`、`web/runtime/**`、`web/sw.js`、`deploy/**`（避免与并行云端切片冲突，下一批 `W20-C6` 统一挂载至 `app.ts` 并执行 `npm run build:web`）；禁止引入任何 npm 依赖；禁止使用 `innerHTML` 渲染未转义文本（必须全部使用 DOM textContent / 安全构建防 XSS）；禁止任何 `git` 写操作。
- **权威参考**：阅读 `/home/ctyun/code/kiana/docs/specs/KIANA_MASTER_PRD_v2.md` §9.4–9.5 & §10.5、`/home/ctyun/code/kiana-cloud/web/src/dom.ts` 与 `web/src/catalog.ts`。

## 2. 核心设计清单
1. **移动端 4 大专属碎片交互（`web/src/mobile_voice_work.ts`）**：
   - **按住语音派活（Voice-to-Work）**：状态机支持按住录音/转写回调（兼容 Web Speech API 或可注入转写器）、将口语转写结合当前设备上下文胶囊整理为**可勾选需求卡（Checklist Draft）**，经用户确认勾选后再触发 `onDispatch`；
   - **10 秒秒懂 Lakeview 进度流**：默认折叠原始终端日志，仅高信噪比呈现阶段标题（≤10 词）+ 细节 + 语义图标（`READ`/`EDIT`/`TEST`/`VERIFY`/`BLOCKED`）+ 设备与通道来源角标（如 `[🖥️ 公司Linux ⚡P2P]` / `[☁️ 云端中继]`）；
   - **拇指友好三类审阅卡**：Plan 要点行内批注卡、红/黄/绿三级风险审批卡（支持附语音/文本拒绝原因 + 防并发双提交锁）、结果验收卡（前端展示 Playwright 截图预览元数据、后端展示测试通过率与逻辑分组 Diff 导览）；
   - **顶部常驻「急停 & 回滚」控制条**：1 秒止损（支持二次误触防抖或明确回滚确认）+ **3 分钟 Aha Moment 引导条**（第 1 分钟本机开干 → 第 2 分钟手机扫码同频 → 第 3 分钟第二台电脑 P2P 发现）。
2. **多设备边缘兜底前端交互卡（`web/src/edge_cards.ts`）**：
   - 渲染与处理 4 类状态卡（零 `innerHTML` 注入风险）：目标设备离线三选一卡（唤醒队列 / 改派在线设备 / 按需云容器并展示预估费用）、Auto-Park `WIP Patch Bundle` 换机恢复二选一卡、多端已处理 CAS 收起横幅（`✓ 已在某端批准`）、离线重连合并三选一卡。
3. **Kiana Hub 市场浏览与三级信任前端模块（`web/src/hub_ui.ts`）**：
   - 支持按 6 类资源 + `workflow_bundle` 过滤、关键词搜索、展示懒加载激活触发器（`keywords` / `pathGlobs`）、清晰展示三级信任徽章（Tier 1 纯文本 / Tier 2 Official Verified + SHA-256 / Tier 3 社区需显式 `--trust` 警告）与企业白名单限制态，支持安装/卸载回调同步账号 `PortableProfile`。
4. **全面无头 DOM 单测与 XSS 红队测试（`web/tests/mobile_and_hub_ui.test.ts`）**：
   - 复用 `web/tests/` 现有 DOM 模拟工具，验证语音需求卡勾选派单、Lakeview 默认折叠与设备角标、三类审阅卡防双提交与带原因拒绝、急停控制、4 类边缘兜底卡、Kiana Hub 三级徽章与全部 XSS 载荷（`<img onerror=...>`）字面量安全渲染！

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && npm test
cd /home/ctyun/code/kiana-cloud && node --test web/tests/mobile_and_hub_ui.test.ts
```
- 完成后将中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C5_result.md`。
