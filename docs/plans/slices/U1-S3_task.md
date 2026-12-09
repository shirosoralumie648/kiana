# Slice `U1-S3`: 接通 `KianaDaemonClient`、首屏选目录直聊、实时透明驾驶舱与 Diff/终端真连闭环

## 上位依据
- [docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) §2、§3、§6、§7、§11、§12
- [protocol/ide-local-v1.schema.json](../../../protocol/ide-local-v1.schema.json)
- 前置已完成：`U1-S1`（`kiana-host --protocol http` 真实回环服务）与 `U1-S2`（`desktop/ui/` OpenCode MIT + JetBrains Islands 壳与 7 组件 Lab）。

## 精确可写路径（严格边界）
- `desktop/ui/src/api/**`
- `desktop/ui/src/state/**`
- `desktop/ui/src/cockpit/**`
- `desktop/ui/src/ide/**`
- `desktop/ui/src/session/**`
- `desktop/ui/src/i18n/{en,zh-CN}.json`
- `desktop/ui/src/main.tsx`
- `desktop/ui/tests/**`
- `docs/plans/slices/U1-S3_result.md`

**严禁修改**：任意 Rust 文件、`desktop/src-tauri/**`、根 `Cargo.toml`/`Cargo.lock`、`reference_project/**`；严禁执行 git 写命令。

## 核心交付要求
1. **双入口自动连接 `KianaDaemonClient`（`desktop/ui/src/api/kianaClient.ts`）**：
   - 自动探测 Tauri 运行时（`invoke("get_daemon_endpoint")`）或浏览器独立开发模式（`VITE_KIANA_DAEMON_URL` + `VITE_KIANA_HOST_TOKEN`）；
   - 实现 `GET /healthz`、`POST /rpc`、`POST /events/ticket` → `WS /events?ticket=...&from_seq=...` 订阅（含指数退避重连、`last_seq` 水位补洞与 `resnapshot_required` 自动重拉快照）；
   - 实现 `kiana-host` 强杀/断连时的只读保活模式（保留编辑器草稿、批注缓存与历史消息，**仅在顶部脉搏条显示统一温和重连条，避免在右侧多张空白卡片内重复堆叠“Disconnected · Read-only”告警框**，宿主机恢复后自动解除只读）。
   - 完整接通 IDE API v1 客户端封装：`/api/v1/spaces`、`open`、`tree`、`file (GET/PUT + ETag)`、`file-ops`、`git/status`、`git/diff`、`terminals (POST + WS)`。
2. **首屏零摩擦直聊（彻底消灭 `Choose or create Work` 拦路与 `seq 0` 假死）**：
   - 启动即可选择/打开任意本地目录（`POST /api/v1/spaces/open`），直接发消息开始真实对话；
   - 无可用模型/Key 时原地弹出非阻塞引导（直连本机 Ollama/自定义网关或配置 Key），零强制退出；
   - 明确展示当前 `Agent Mode`（精确执行）与 `Work Mode`（PMP 治理）切换器，以及状态栏 `requested → effective` 档位回显位。
3. **四层透明驾驶舱真实数据接线**：
   - 顶部 `MissionPulseBar` 订阅真实 `seq` 水位与会话/Work 投影（支持普通单 Agent 轻量隐形投影，永不卡 `seq 0`）；
   - 主流消费 `cockpit.exec_cell`（连续探索折叠）、`cockpit.decision`（思路/决策卡 + `[STALE]` 标记 + 行内纠偏调用 `POST /rpc` `steer` 携带 `anchors`）；
   - `InlineApprovalCard` 真实对接 `decision_seq` CAS 审批（支持批准/带意见拒绝/风险徽标，绝不在前端日志打印脱敏参数）；
   - 右侧/底部接通真实 `@pierre/diffs` Diff 视图与 `ghostty-web` 多标签终端（连 `POST/WS /api/v1/spaces/:id/terminals`）。
4. **真实二进制联调验证**：
   - 在本切片测试中启动真实 `kiana-host --protocol http --listen 127.0.0.1:0 --token-env KIANA_HOST_TOKEN --print-ready-json`（如已编译或通过测试 harness 编译运行），跑通前端客户端对真实 `kiana-host` 的 `open space → tree → file → git/status → events WS → terminal WS` 全链路集成测试；
   - 保持 `scripts/check_desktop_isolation.py`、`scripts/check_i18n_catalog.py` 与零 OpenCode 品牌/遥测扫描全部通过。

## 验收命令与证据输出
1. `(cd desktop/ui && npm run build && npm test)` 退出 0；
2. `python3 scripts/check_desktop_isolation.py && python3 scripts/check_i18n_catalog.py` 退出 0；
3. 品牌扫描确认 `desktop/ui/src` 与 `desktop/ui/dist` 零 `opencode.ai`/`@opencode/`/`sentry.io`/`OpenCode` 残留；
4. 将完整实施清单、真实联调日志与验证结果写入 `docs/plans/slices/U1-S3_result.md`。
