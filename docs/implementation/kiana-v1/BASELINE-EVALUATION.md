# Kiana V1.1 — 产品效果 Baseline Evaluation

- 状态：设计；未执行任何测量；**不宣称任何提升数字**
- 原则：先基线、后目标；确定性 harness 与真实模型指标分开报告

## 1. 三个用户场景

| ID | 场景 | 关键动作 |
|---|---|---|
| J1 | 连续管理多个软件开发任务 | 创建 A/B；分别委派；切换；验收；重启继续 |
| J2 | 开发中途切到研究再返回 | A 实现 → R 检索 → 返回 A；A 事实可用；R 独有内容不进入 A |
| J3 | 长期后台中断后恢复交付 | 后台 Worker → 进程崩溃 → 重启 → 审批/恢复 → 验证 |

## 2. 三个对照臂

| 臂 | 构造 | 目的 |
|---|---|---|
| B1 线性会话 | 全量历史，不压缩 | 上限基线（污染/成本） |
| B2 线性+压缩 | 现有全局 compaction | 常见 coding agent 基线 |
| B3 Work-Centric | active Work + Context Compiler + scoped checkpoint | 目标设计 |

同一模型/任务集/预算；B3 不得使用额外信息（只允许 scoped 证据）。

## 3. 指标定义

| 指标 | 定义 | 采集 |
|---|---|---|
| 完成率 | 场景断言全部通过的运行比例 | harness |
| 上下文污染率 | 捕获请求中出现其它 Work 独有 canary 的运行比例 | mock 请求 body |
| 必需信息遗漏率 | 当前 Work 必需 canary 未出现在请求中的运行比例 | mock 请求 body |
| Token 总消耗 | 每场景所有请求 input+output（faux 估算/真实 usage） | run collector / usage |
| 延迟 | 用户消息 → 首次有用响应；总运行时长 | telemetry span |
| 每成功 Work 成本 | 总 cost / 成功 Work 数 | usage breakdown |
| 中断恢复正确率 | SIGKILL 后状态/证据/验收正确的比例 | recovery harness |

## 4. Harness（确定性）

- 位置：`crates/kiana-session/tests/product_effectiveness.rs` + `fixtures/effectiveness/`。
- 复用 `common::create_harness` + `FauxCore`；不新增 Runtime/Store。
- 每个 session 注册统一 `FauxResponseStep::factory` 作为 wiretap：
  - 按请求内容分类（summarizer / main / child）；
  - 保存完整 context、usage、latency；
  - 注入 canary 任务脚本（含必需事实与干扰事实）。
- 评分在测试进程内完成，输出 JSON：
  ```json
  {"scenario":"J1","arm":"B3","runs":N,"completion":0.0,
   "contamination":0.0,"omission":0.0,"tokens":0,"latencyMs":0,
   "cost":0.0,"recovery":0.0,"deterministic":true}
  ```
- J3 的 SIGKILL 用子进程 + 真实会话文件；确定性 mock 提供协议。

## 5. 真实模型评测（可选，需授权）

- 需要用户明确授权 Provider、隔离数据、预算与模型版本。
- 报告必须包含：模型/provider、版本、日期、tokenizer、温度/参数、费用、置信区间
  （多次运行的均值/方差）。
- 未授权或未运行时，真实模型列标 `UNVERIFIED`，不得用 faux 结果替代。

## 6. 报告纪律

1. 先提交基线数字，再讨论目标；不得先写“提升 X%”。
2. 污染/遗漏以捕获 payload 为唯一 oracle；`context_report` 不参与评分。
3. 已知限制必须列出：压缩摘要跨 Work、faux token 非真实 tokenizer、脚本化完成率
   只证明上下文正确性。
4. 每次报告绑定 commit/tree 与 harness 版本。
