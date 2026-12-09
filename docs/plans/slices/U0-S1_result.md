# U0-S1 实施与验收结果

## 协议契约

- `protocol/ide-local-v1.schema.json` 使用 JSON Schema Draft 2020-12，按协议分组固定键序。含 87 个带描述的 `$defs`，涵盖任务要求的全部 39 个定义及配套的查询、响应、事件和嵌套类型。文档根校验 `ReadyFrame`。其他载荷按对应 `$defs` 校验。
- 启动帧固定 `ok: true`、`protocol: "kiana-local-http-v1"` 和 `protocol_schema: 3`。限定回环 HTTP/WS 地址和有效端口，携带正整数 PID 和能力列表。监听端口的一致性由宿主检查，凭据由启动方单独传递。
- IDE 路由采用 UI/UX 规格 §12.2 的 `/api/v1/spaces`。工作区契约覆盖目录、文件、搜索和替换，包含 ETag 冲突的 HTTP 409 主体、重命名目标路径和批量替换撤回令牌。Git 契约覆盖状态、分组 Diff、Hunk 级审查与撤回、Blame，以及要求启用 Secret Shield 的提交。终端契约覆盖 JSON 控制帧、文本 I/O 和退出状态，原始 PTY 字节通过二进制帧传输。LSP 首帧支持显式语言路由或从 URI 推断，后续透传标准 LSP JSON-RPC 2.0。
- 四种 `cockpit.*` 事件沿用 `/events` 的 `seq`，并定义 `workspace.fs_changed`、`fleet.tree_updated`、`workflow.node_updated`、`charter.issued` 和 `model.effort_applied`。`steer` 支持可选的 decision、plan_step、diff_hunk 和 file_range 锚点。
- 模型配置支持逐字段 patch、Provider 和模型扩展字段、合并来源、发现结果及 Preflight 探针。思考档位区分请求值与生效值，`ultra` 是请求值，`model.effort_applied` 回报实际档位和调整原因。
- Agent 契约覆盖角色定义、单发及批量派发、集群树、运行期 patch、移交、启停和共享任务。Workflow 契约覆盖 6 类节点、带修订号的热编辑与检查点重放。规格未给出完整 JSON 样例的部分在本切片确定了最小载荷，例如逐项返回的 Preflight 探针、`expected_graph_revision` 和带类型的 DAG 编辑，以及附带证据和批准修订号的 `ChangeRequest`。
- `RoleCharter` 保留规格 §4.4 的扁平结构，强制六个内容字段，并以 `x-kiana-max-tokens: 400` 标记总预算。Draft 2020-12 校验结构，实际 token 数由宿主 tokenizer 在派发前校验。权限收窄、验收官独立性、路径归属、ETag 原子性及 DAG 引用完整性也属于宿主校验。

依据 [UI/UX 与 IDE 规格 §2、§6、§10、§12](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) 和 [模型、Agent、工作流与提示词规格 §2、§3、§4、§6](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md)。

## 第三方归属

根 `NOTICE` 保留 Pi、oh-my-pi 及 `reference_project/` 非发行声明，补充 OpenCode、Monaco Editor、`@pierre/diffs`、`@pierre/trees`、ghostty-web、OpenAI Codex CLI 和 Orca 的用途、版权和许可证。OpenCode 和 Codex CLI 的许可证取自本地参考项目。 [OpenCode LICENSE](../../../reference_project/opencode/LICENSE)、[Codex CLI LICENSE](../../../reference_project/codex/LICENSE)

任务清单将两项 Pierre 依赖列为 MIT。OpenCode 参考锁文件中的 `@pierre/diffs` 1.6.1 和 `@pierre/trees` 1.0.0-beta.6 均由发布方标为 Apache-2.0，`NOTICE` 采用发行版本的实际许可证。ghostty-web 仍按上游 MIT 归属。 [OpenCode 锁文件](../../../reference_project/opencode/bun.lock)、[Diffs 1.6.1 清单](https://github.com/pierrecomputer/pierre/blob/diffs-v1.6.1/packages/diffs/package.json)、[Trees npm 发布页](https://www.npmjs.com/package/%40pierre/trees)、[ghostty-web LICENSE](https://github.com/coder/ghostty-web/blob/main/LICENSE)

## 验收

| 检查 | 退出码 | 结果 |
| --- | --- | --- |
| 任务书 JSON 加载及必需定义检查 | 0 | `OK: 87 $defs validated.` |
| `python3 scripts/check_architecture.py --check-docs` | 0 | `[PASS] docs`，`Architecture checks: PASS (1/1)` |
| Draft 2020-12 元模式及引用校验 | 0 | 全部 39 个必需定义和 32 个不同的本地引用通过，JSON 往返字节一致且无重复键 |
| 载荷正反例 | 0 | 接受 36 个正例，拒绝 27 个反例。覆盖规格中的握手、四种驾驶舱事件、带锚点 `steer`、Provider 和 `RoleCharter` 样例，以及工作区、终端、集群和 DAG 约束 |
| `NOTICE` 空白及内容检查 | 0 | 原有内容逐字节保留，七项归属均存在 |

本切片验收覆盖静态契约和文档。写入范围为 Schema、根 `NOTICE` 和本结果文件。Git 命令均为只读。
