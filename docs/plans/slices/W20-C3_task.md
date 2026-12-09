# Slice `W20-C3`: `kiana-cloud` Phase 4A — Kiana Hub 清单规范、三级信任引擎与防投毒注册中心

## 1. 严格边界与禁令
- **工作仓库**：`/home/ctyun/code/kiana-cloud`（独立零 npm 依赖 TypeScript/Node 仓库，**禁止修改 `/home/ctyun/code/kiana` 内任何代码文件**，仅将最终中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C3_result.md`）。
- **唯一可修改路径**：
  - `/home/ctyun/code/kiana-cloud/worker/src/hub/**`（新建）
  - `/home/ctyun/code/kiana-cloud/worker/tests/hub_registry.test.ts`（新建）
  - `/home/ctyun/code/kiana/docs/plans/slices/W20-C3_result.md`
- **绝对禁止修改**：`worker/src/index.ts`、`worker/src/upstream_gateway.ts`、`worker/src/self_host/**`、`web/**`、`deploy/**`；禁止引入任何 npm 依赖；禁止任何 `git` 写操作。
- **权威参考**：阅读 `/home/ctyun/code/kiana/docs/specs/KIANA_MASTER_PRD_v2.md` §10.5（Kiana Hub 应用市场）与 `/home/ctyun/code/kiana-cloud/docs/ARCHITECTURE_AND_PRD.md`。

## 2. 核心设计清单
1. **统一资产清单与 Workflow Bundles 规范（`worker/src/hub/manifest.ts`）**：
   - 兼容 `agent-plugins.org` `plugin.json` 结构，严格校验 6 类资产：`skill`、`prompt`、`mcp_connector`、`agent_profile`、`extension`（TS/JS 或 WASM）、`theme_rule_pack`，以及 **`workflow_bundle`（场景组合包）**；
   - 支持 **懒加载触发器**（`activation: { keywords: string[], pathGlobs: string[], alwaysOn?: boolean }`），默认按关键词/文件路径 glob 激活，防安装 50+ 包撑爆上下文窗口；
   - 明确声明权限与网络访问清单（`permissions`: `allowedTools`, `networkHosts`, `mcpEnvVars` 仅允许 `KIANA_MCP_*` 命名空间）。
2. **三级安全信任分层与供应链防投毒校验器（`worker/src/hub/trust.ts`）**：
   - **Tier 1（纯文本资产：`skill`/`prompt`/`theme_rule_pack`）**：内建提示词注入特征扫描（检测常见指令劫持、隐形 Unicode Bidi `U+202A..U+202E`/`U+2066..U+2069`/Tag block `U+E0000..U+E007F`、越权外泄诱导），返回结构化风险报告；
   - **Tier 2（官方认证 / Verified，含 MCP/Hooks/TS·WASM 扩展）**：**强制校验 40 位十六进制 `commitSha` + 64 位小写 `sha256` 完整性摘要**（缺任一或内容哈希不匹配立即硬拒绝！）；
   - **Tier 3（社区未认证 / 团队私有源）**：默认标记 `requiresExplicitTrust: true` 并在客户端策略投影中强制冻结可执行 Hooks/MCP/扩展直至显式 `--trust`；支持企业级 `EnterpriseHubPolicy { allowOfficialVerifiedOnly: boolean, allowedPrivateRegistries: string[] }` 锁死准入。
3. **注册中心存储与路由处理器（`worker/src/hub/registry.ts`、`worker/src/hub/routes.ts`）**：
   - 支持 `visibility: "private" | "team" | "public"` 发布（对应 `kiana publish [--private|--team|--public]`）、按分类/关键词/信任等级检索、获取安装清单与 SHA-256 校验元数据、按用户 `PortableProfile` 同步已安装列表；
   - 导出干净的 `handleHubRequest(request, store, policy)` 路由器供下一批接入 `worker/src/index.ts` 与 `web/` UI。
4. **全面安全与红队测试（`worker/tests/hub_registry.test.ts`）**：
   - 覆盖 6 类资源 + Workflow Bundle 懒加载校验、Tier 1 隐形 Bidi/Tag 与提示注入拦截、Tier 2 缺 Commit SHA 或篡改载荷哈希必拒、Tier 3 默认冻结可执行能力、企业仅白名单策略阻断未认证包、`private`/`team`/`public` 可见性隔离。

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana-cloud && npm test
cd /home/ctyun/code/kiana-cloud && node --test worker/tests/hub_registry.test.ts
```
- 完成后将中文结果报告写入 `/home/ctyun/code/kiana/docs/plans/slices/W20-C3_result.md`。
