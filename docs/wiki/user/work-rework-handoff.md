# Work 返工交接

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 本地 Work 返工时的只读交接、交付后的实际使用反馈与本地检查样例 |
| 负责维护者 | `crates/kiana-session/src/work_engine/` |
| 最后核对 | 2026-12-27 |
| 权威性 | 交接材料、反馈记录和检查样例以 Work 实现和本地回归为准 |

当本会话拥有的 Work 收到用户的修改要求时，下一次 Work 请求会附上只读交接材料。既有回执和验收策略继续生效。接手者能先看到待处理条件、需要重新核对的旧结果及用户本次修改意见，再决定是否重做某一步。

清单按验收条件逐项核对。确定失败和未检查的项目优先展示，每类在提示中最多显示十项并附总数。完整清单可在当前本地对话通过 `/work rework-brief <work>` 查看。成员报告的旧通过项需要验收证明和对应版本；即使历史证明仍匹配，也不能使新 Run 通过。跨 Work、跨会话或无法找到相应旧 Run 时不继承结果。

绑定同一运行、已核验且版本一致的本地测试失败，可附一个明确引用。回执含命令、序号、调用编号、工作区版本和退出状态。长原文只在同一会话范围按已有存档规则读取。可定位的断言会附一行脱敏文字及日志行号，证据原件若以 JSON 保存，则另标原件物理行号。仅有取消、冲突回执、版本变化或原文缺失时保留重查原因。宿主不会重放命令。

账号管家的人工退回也生成 `<rework-handoff source="user_data">` 块，附在返工子单目标后。返工要求在交接数据中完整编码一次，包括换行；目标空间不足时优先用原单编号引用替代完整回执，再缩短验收项摘要。原单保留回执，子单通过 `reworkOf` 关联原单。该路径在 `kiana-pm-core` 内单独实现，不复用本地 Work 的秘密脱敏。网页按 512 字节检查要求；交接材料超出目标上限时说明是哪部分超限，提交失败时保留输入以便修改或复制。见[人工验收与返工](../17-account-pm.md#人工验收与返工)。

## 交付后的实际使用反馈

交付通过后才发现用不了时，可以指着某次运行和交付版本记录“实际使用遇到问题”。反馈保存在本地 Work 账本目录，不修改 Work 的验收记录和交付结构；原验收结果会作为快照保留在反馈里。

- 反馈关联 `runId` 和可选的 `deliveryVersion`，并写出预期结果 `expected` 与实际结果 `actual`。
- `kind` 区分 `delivery_defect`（交付缺陷，例如列顺序本来有约定却做错）和 `requirement_change`（需求变更，例如用户今天才改了要求），两类分别记录。
- `handling` 选择 `record_only`（只记录，不启动任务）或 `request_rework`（记录并请求返工）。
- 对旧稿提交前先预览有没有更新版；提交时仍关联旧稿，并在结果里标出“旧稿是否有更新版”。
- 同一 Work、运行、交付版本、问题类型和预期/实际重复提交时返回已有记录，不创建第二次返工。先只记录的问题之后改为请求返工，会复用同一条记录并触发一次返工。
- 请求返工后，一旦出现更晚的终态运行，反馈会标出“原问题对应新交付”的运行和交付版本，保留原问题与新交付的对应关系。
- 没有反馈的交付维持“未知（不计为满意）”，不会被计成满意；反馈过的交付目前也不自动计成满意。

命令：

```text
/work rework-brief <work> usage
/work rework-brief <work> usage <run> [delivery-version]
/work run-annotate <work> usage <JSON feedback>
```

反馈 JSON 字段为 `runId`、`deliveryVersion`（可选）、`kind`、`expected`、`actual`、`handling`。第一条查看反馈总览、交付状态和未知计数；第二条预览旧稿是否有更新版；第三条提交反馈。`run-annotate` 在严格无头模式下保持拒绝写入。

## 本地检查样例

用户另行同意后，可把列名、预期顺序和虚构数据存为本地检查样例，供下次同类交付复测。保存前先预览并说明边界；样例只保存在本地 Work 账本目录，不上传原表，不自动修改长期规则。样例可以列出、删除，删除后文件为空时会移除本地文件。

```text
/work run-annotate <work> sample preview <JSON draft>
/work run-annotate <work> sample save <JSON request>
/work rework-brief <work> samples
/work run-annotate <work> sample delete <sample-id>
/work run-annotate <work> sample retest <sample-id> <JSON candidate>
```

草稿 JSON 字段为 `name`、`columns`、`expectedOrder`、`fictionalData`（可选，虚构行数组）、`sourceRunId` 和 `sourceDeliveryVersion`（可选）。保存请求为 `{ "sample": <草稿>, "consent": true }`；未明确同意时拒绝保存。复测候选为 `{ "columns": [...], "rows": [...] }`：错误列顺序、缺列或多列都会失败并给出原因，正确顺序通过。

```sh
cargo test --locked --offline -j 2 -p kiana-session --lib work_engine::rework_handoff::tests -- --nocapture
```

离线夹具用宿主签发的真实回执与归档，覆盖第 2,000 行断言、原件缺失、版本变化、冲突与成功/取消，以及第十二项附件漏查。它验证可定位性和错误通过项不会继承。同一组测试也覆盖两类实际使用反馈分别记录、未知不计满意、旧稿更新提示、重复提交幂等、只记录升级为请求返工、修复后原问题与新交付对应，以及本地检查样例的预览、同意保存、删除和错误/正确顺序复测。定位耗时或模型调用节省仍需实际任务评测。

实测从一次已有的执行回执引用第 2,000 行断言，没有调用原测试命令。缺少归档、版本不明和两条冲突回执时均未把失败归到某条断言。
