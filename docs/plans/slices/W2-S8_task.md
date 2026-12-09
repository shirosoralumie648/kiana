# W2-S8 任务书（CLOUD-W5/W5.5/W6）：构建移动端优先 PWA 对话前端、官网入口与配置/设备控制中心 `web/`

## 目标
本切片是纯 Web / TypeScript / CSS 工作区（**零 Rust 改动、零 Cargo 锁竞争、零外部 npm 网络安装**），为 Kiana 构建面向最终用户的移动端开箱即用 PWA 聊天入口、轻量官网产品页、Web 配置中心与免 SSH 设备远控面板 `web/`，并用本机 Node v26.12.1 原生 `node --test` 跑通完整状态机与渲染逻辑测试！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- NEW `web/**`（所有 HTML、CSS、Manifest、Service Worker、TypeScript 源码、测试与 README）
- NEW `docs/plans/slices/W2-S8_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **零外部网络依赖**：严禁运行 `npm install` 联网下载！采用现代浏览器原生 ES Modules + Node 26 可剥离 TypeScript（不使用 TS `enum`/parameter properties）编写零构建阻断、可直接静态托管到 Cloudflare Pages / 任意 CDN 的清晰代码。
3. **严禁触碰 `crates/`、`Cargo.toml`、`desktop/`、`cloud/`、`docs/plans/plan/`**。

## 必须交付的完整模块与功能（`web/`）
1. `web/index.html`、`web/manifest.webmanifest`、`web/sw.js`、`web/styles/mobile.css`、`web/README.md`：
   - 移动端优先（Mobile-First，375px–1440px 自适应，支持安全区 `env(safe-area-inset-*)`、深色/浅色主题、PWA 安装、离线壳缓存）；
   - 四大核心视图切换：**对话（开箱即用移动端 ChatGPT 体验）**、**设备与远控（免 SSH 已绑定设备列表 + 在线状态 + 手机 Step-up 审批弹窗）**、**配置与记忆中心（四层记忆与双层配置共享范围/权限开关 + 遥测 4 档位滑块默认 `essential`）**、**产品首页/快速安装（CLI / Desktop / `kiana connect` / 临时零残留登录指引）**。
2. `web/src/types.ts`：与 `cloud/kiana-worker` 对齐的前端契约类型（ChatMessage、EscalationPrompt、DeviceNode、StepUpChallenge、SharingPolicy、TelemetryTier、LoginMode）。
3. `web/src/chat_store.ts`：
   - 移动端对话状态机：支持多会话切换、SSE 增量拼接、**访客临时模式（`ephemeral`）强制零 `localStorage`/`IndexedDB` 落盘**（关闭/登出即清内存）、当后端返回 `EscalationPrompt` 时弹出明确二选一确认（① 按需拉起云容器 vs ② 路由到已绑定本机设备，附带延迟/隐私提示）。
4. `web/src/config_center.ts`：
   - Web 配置与共享权限状态机：严格区分 `PortableProfile`（可跨设备同步）与 `MachineLocal`（只读展示设备级隔离，禁止误同步）；四层记忆共享策略切换；四管道遥测隐私档位（默认 `essential`，一键切换 `off`）与 `new-api`/`sub2api` 配额余量展示。
5. `web/src/device_mesh.ts`：
   - 免 SSH 设备远控与 Step-up 审批面板状态机：展示绑定设备在线状态、本地策略天花板提示、可选 E2EE 锁标识、待审批的访客远控写操作请求（展示目标设备/路径/命令摘要、倒计时、一次性批准/拒绝）。
6. `web/src/app.ts`：浏览器 DOM 挂载入口与无障碍键盘/触屏交互逻辑（安全转义防 XSS，严禁拼接未转义用户输入进 `innerHTML`！）。
7. `web/tests/*.test.ts`：
   - 使用 `node:test` + `node:assert/strict` 覆盖：`chat_store` SSE 拼接与升级二选一、`ephemeral` 零本地存储不变量、`config_center` 双层隔离与遥测默认 `essential`、`device_mesh` Step-up 审批与过期拒绝、HTML 转义防 XSS 检查。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W2-S8_result.md`）
```bash
node -v
node --test web/tests/*.test.ts
wc -l web/src/*.ts web/tests/*.test.ts web/styles/*.css web/index.html
git status --short -- web/
```

完成后将中文结果报告写入 `docs/plans/slices/W2-S8_result.md`。
