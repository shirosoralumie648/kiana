# W2-S8 验收报告

## 交付结果

新增 `web/` 移动端优先 PWA，包含对话、设备与远控、配置与记忆、产品与安装四个视图。前端使用原生 ES Modules 和浏览器 DOM。发布目录可直接静态托管，`node web/build.mjs` 仅用于源码变更后更新随目录交付的 `runtime/`。本切片的工作区写入范围是 `web/` 和本报告，Git 命令均为只读，验收过程使用本地现有环境。

| 模块 | 实现与交付 |
| --- | --- |
| 页面和安装 | `index.html`、`styles/mobile.css`、`manifest.webmanifest`、`sw.js`、`icons/` 和 `README.md`。样式覆盖 375–1440 px、系统及手动深浅主题、四边安全区、键盘焦点和触屏操作。离线缓存只包含公开静态壳。 |
| 对话 | `src/chat_store.ts` 实现多会话切换、SSE 增量拼接和停止生成。后端要求执行位置确认时，分别展示按需云容器和绑定设备及其延迟、隐私说明。访客会话、令牌和输入保留在页面内存中，关闭会话、退出或离开页面时清理，并尝试请求 Worker 清理远端临时会话。 |
| 配置与记忆 | `src/config_center.ts` 实现便携配置同步开关、机器本地只读设备摘要、四层记忆开关与可信项目选择。四档遥测默认 `essential`，可一键关闭，常规模式同步账号遥测档位。按网关显示 `new-api` 和 `sub2api` 返回的额度、无限额或暂无数据。 |
| 设备与审批 | `src/device_mesh.ts` 实现在线状态、本地权限提示、可选 E2EE 能力标识以及移动端 Step-up。审批显示设备、路径信息、命令摘要和倒计时。批准或拒绝只提交一次，过期后拒绝提交。 |
| 契约与渲染 | `src/types.ts`、`src/api.ts`、`src/app.ts`、`src/dom.ts`、`src/panels.ts` 对接当前 W2-S7 Worker 的身份、对话、升级、配额、同步和 Mesh 路由。对话、设备和审批等外部数据通过文本节点进入 DOM。 |
| 自动化测试 | `tests/` 下的 6 个文件覆盖状态机、HTTP 契约、访客清理、XSS 文本渲染、Manifest 及 Service Worker 缓存隔离。 |

## 验收范围

- Worker API 需要部署方签发的访问令牌。访客令牌限定单个服务端会话，主控使用常规模式接收并处理待审批请求。前端可在当前页面保存不同会话各自的临时令牌。
- 记忆开关控制本页的读取范围和项目选择。当前 Worker 自动向常规对话注入账号全局记忆，因此全局开关的作用域为 Web 视图。机器本地分区展示 Worker 提供的设备策略摘要。当前审批接口提供请求摘要，Web 发起的请求在摘要中附上请求方填写的路径，其他请求缺少路径字段时会明确显示该状态。
- 已用本地预装 TypeScript 编译器通过严格类型检查，并通过 `node web/build.mjs --check` 核对静态模块与源码。沙箱限制本地网络套接字，真实浏览器、手机安装和线上部署仍待实测。本次分别使用模拟 DOM、模拟 Service Worker 和进程内真实 Worker 验证交互、缓存和协议，Worker 的模型网关、容器及设备为受控替身。

## 任务指定命令及原始输出

四条命令按任务顺序执行，退出码均为 0。

```bash
node -v
```

```text
v26.12.1
```

```bash
node --test web/tests/*.test.ts
```

```text
✔ web/tests/api.test.ts (330.747038ms)
✔ web/tests/chat_store.test.ts (272.581383ms)
✔ web/tests/config_center.test.ts (261.342093ms)
✔ web/tests/device_mesh.test.ts (264.620764ms)
✔ web/tests/dom.test.ts (254.076554ms)
✔ web/tests/pwa.test.ts (318.509661ms)
ℹ tests 6
ℹ suites 0
ℹ pass 6
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 369.310262
```

```bash
wc -l web/src/*.ts web/tests/*.test.ts web/styles/*.css web/index.html
```

```text
   291 web/src/api.ts
   623 web/src/app.ts
   391 web/src/chat_store.ts
   237 web/src/config_center.ts
   126 web/src/device_mesh.ts
    28 web/src/dom.ts
   131 web/src/panels.ts
    56 web/src/types.ts
   107 web/tests/api.test.ts
   224 web/tests/chat_store.test.ts
   128 web/tests/config_center.test.ts
    92 web/tests/device_mesh.test.ts
    45 web/tests/dom.test.ts
   165 web/tests/pwa.test.ts
  1067 web/styles/mobile.css
   256 web/index.html
  3967 总计
```

```bash
git status --short -- web/
```

```text
?? web/
```

## 补充验收

Node 的默认输出按测试文件列出结果。使用 `node --test --test-isolation=none web/tests/*.test.ts` 展开后，27 项用例全部通过。模拟 DOM 和进程内 Worker 联调也已通过，覆盖实际静态入口的四视图挂载、访客离页清理、SSE 完成后保留多轮上下文、两种升级路由、Step-up 防重放、配额和远端临时会话清理。

```text
PASS static ESM mount across four real HTML views, native DOM text rendering sink, and guest pagehide cleanup (mock DOM)
PASS real Worker streaming, persistence at EOF, multi-turn context, isolated conversation IDs
PASS real Worker cloud-container escalation and explicit decision
PASS real Worker bound-device escalation, pending Step-up and one-time approval
PASS real Worker direct guest dispatch summaries, gateway quota, and ephemeral end cleanup
```
