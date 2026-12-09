# W20-C5 实施与验收报告

移动端碎片交互、四类多设备兜底卡与 Kiana Hub 浏览组件均已实现。两条指定验收命令的最终退出码均为 0，专项测试逐项统计 17 项通过。

## 实现

| 文件 | 交付内容 |
| --- | --- |
| `kiana-cloud/web/src/mobile_voice_work.ts` | 语音派活、Lakeview 进度流、三类审阅卡、常驻急停与回滚控制、3 分钟上手引导。 |
| `kiana-cloud/web/src/edge_cards.ts` | 四类设备边缘兜底卡、选择回调及异步提交防重。 |
| `kiana-cloud/web/src/hub_ui.ts` | 资源浏览、懒加载触发器、信任与企业白名单展示、账号 `PortableProfile` 安装和卸载回执。 |
| `kiana-cloud/web/tests/mobile_and_hub_ui.test.ts` | 17 项无头 DOM 专项测试。沿用现有测试的 `EventTarget` 模拟方式，给 HTML 解析入口加断言，验证 `<img onerror=...>` 等标记形态输入在各组件按字面量显示。 |

- **语音派活**支持按住触屏按钮或键盘录音，兼容 Web Speech API 及注入转写器。录音开始时固定设备和项目上下文。需求草稿默认全不勾选，确认后只把勾选条目和上下文交给派单回调。取消后忽略迟到的转写或草稿结果。
- **Lakeview**呈现 READ、EDIT、TEST、VERIFY、BLOCKED 五类阶段。标题限制为 10 词以内，并显示阶段细节、语义图标、设备及 P2P 或云端中继等通道。原始终端日志默认折叠。
- **移动审阅**支持逐条批注 Plan、按红黄绿查看风险、以文字或语音转写附拒绝原因。结果验收展示 Playwright 截图元数据、测试通过率和分组 Diff。批注、审批与验收提交都防止重复触发，审批回调携带 `decisionSeq`。
- **急停与引导**采用顶部粘性控制条。首次点击立即调用急停回调，回执等待期间禁用回滚，回滚另需明确确认。Aha 引导按本机开工、手机扫码同频、第二台电脑 P2P 发现三个里程碑推进，由宿主根据已完成步骤更新。
- **设备兜底**覆盖离线设备排入唤醒队列、指定在线设备改派、显示费用后启动按需云容器，支持从 `WIP Patch Bundle` 恢复到本地 Worktree 或继续遥控原设备，接收已处理状态后可展示跨端 CAS 收起横幅，重连时可合并、保留离线分支或沿用云端主线。
- **Kiana Hub**支持六类资源及 `workflow_bundle` 的类型筛选和关键词搜索，展示 `keywords`、`pathGlobs`、权限和企业白名单限制。Tier 1 展示纯文本标记，Tier 2 展示 Official Verified、SHA-256 和 Commit SHA 并要求确认，Tier 3 显示 `--trust` 警告并要求显式同意。安装和卸载依据回调返回的账号档案更新。

## 验收

运行环境为 Node.js v26.12.1。

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cd /home/ctyun/code/kiana-cloud && npm test` | 0 | 23 个测试文件通过，0 失败。 |
| `cd /home/ctyun/code/kiana-cloud && node --test web/tests/mobile_and_hub_ui.test.ts` | 0 | 专项测试文件通过。 |
| `node --test --test-isolation=none web/tests/mobile_and_hub_ui.test.ts` | 0 | 17 项通过，0 失败，0 跳过。 |
| `node /home/ctyun/code/kiana/desktop/ui/node_modules/typescript/bin/tsc --project web/tsconfig.json` | 0 | 严格 TypeScript 检查通过。 |

## 交付边界

本次只写入四个云端新增文件和本报告，保持零 npm 依赖。页面挂载与 `build:web` 由任务单指定的 W20-C6 执行。实际麦克风权限、真机触屏、扫码、P2P 发现及远端急停耗时待挂载后联测。本切片已验证组件同步触发急停回调、回滚确认和防重行为。
