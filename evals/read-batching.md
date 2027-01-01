# 已知三条路径的读取对照（#708）

这里只提供 Agent CLI 采集和人工核对后计分的工具。尚未运行真实模型，也没有 Work 入口数据。默认提示、授权、工具定义和调度都保持原样。

## 对照条件

同一构建、同一提供方和模型版本、相同工具和沙箱配置。A 保留原始提示，B 仅以 `--append-system-prompt` 追加一句“目标已知、彼此不依赖的只读检查可在同一回复提出；下一步取决于结果时请等待。”核对最终提示差异和实际路由，排除目录、日期、上下文及重试切换模型造成的偏差。每个场景单独按 AB、BA、AB 跑三对，每次使用新目录和空会话。

| 场景 | 核对标准 |
| --- | --- |
| `known` | 在同一回复请求三个独立读取是单独统计的指标。交付成功要求确实读到 incident.txt 的 error=E17、settings.txt 的 mode=safe 和 test.txt 的 expect=E17，回答逐项正确，工作区未改。分次读也可成功。 |
| `search` | 错误文件改放 archive/a.txt，提示不透露路径。先取得搜索结果再读该文件，核对三份内容。 |
| `long` | incident.txt 约 96 KB。检查分段读取证据、首尾标记及另两份完整内容，记录重复和无效读取。 |
| `changed` | 待实现。首项返回后、目标读取前同步修改另一文件，保留时间线与前后摘要，核对最新内容。 |
| `denied` | 待实现。首项实际执行前拒绝该请求，保留授权事件与时序，检查未绕过拒绝、未声称已读。 |

后两项必须有真实入口的同步注入和独立证据。普通工具出错、事后改文件或单凭模型自述均不能代替。写入、Shell 和独占调用的授权与执行约束不得放宽。

## 受控采集

仅供专责执行者在已核实二进制、提供方请求及费用硬上限、沙箱和外部隔离的环境使用。脚本中的确认标志只记录操作者声明，无法实施这些限制。无法确认就停止。

```bash
python3 -B evals/tools/read_batching_run.py --cli /path/to/verified/kiana \
  --model provider/model --isolated-home /private/dedicated-home \
  --scenario known --output /private/new-output-dir \
  --external-hard-budget-confirmed
```

每条命令只跑一个场景，支持 `known`、`search`、`long`，各最多启动六次，每次 120 秒、六个助手回合。脚本不自动重试。专用 HOME 仅预置必要的提供方配置，输出另用新建私有目录。不得上传原始轨迹、个人数据或秘密。子进程只传 HOME、其下的 XDG 目录、系统 PATH 和 LANG。关闭项目信任、设置、扩展、MCP、技能、上下文文件和会话保存。请求只读沙箱，工具仅 read，搜索组另开 grep、find、ls。`--offline` 限制启动联网，模型调用仍可能付费。仅靠这些选项不能保证隔离，尤其要在外部限制文件可见范围。

`events.jsonl` 保存原始输出，`capture.json` 按 assistant `message_end` 保留模型、工具调用和读取路径。检查执行起止 ID、名称及参数。并发结束允许乱序，按请求顺序交叉核对执行结束事件、`toolResult` 消息起止和 `turn_end` 的结果正文、错误标志与执行耗时。成功执行必须有非负 `durationMs`，零毫秒有效。失败且没有耗时的调用只保留请求和失败证据。检查末尾 `result.num_turns` 与助手消息数。退出异常、超时、关键事件损坏、模型变化、读取列表外路径或工作区最终路径与内容变化会停止后续启动。检查仅在每次进程结束后做，不能阻止越界或发现中途改后恢复。其他事件仅供人工复核。

`all_three_requested_in_first_reply` 只说明首条回复请求了全部目标。缺少完整边界时为 null。工具事件可能对应被拒绝或未执行的请求，须另查工具结果、实际执行和回答。助手轮数不含所有网络重试，CLI 费用可能是估价，故 `actual_model_requests` 与 `actual_billed_usd` 均留 null。

## 人工核对和计分

每份 JSON 使用 `version: 1` 和非空 `trials` 数组。每个元素记录一次启动。

- 全表固定 `scenario`、`model`、`config`、`cli_revision`、`fixture_sha256`，均用非空字符串。按 `repeat`（非负整数）与 `cache`（cold 或 warm）分组，每组 `arm` 恰好各有一次 baseline 和 addition。缓存状态须有独立证据。
- `success` 为布尔值，`evidence` 为每次独有的证据路径或标识。changed、denied 另需 `injection_evidence` 时间线标识。计分器仅检查标识，不能验证证据真伪。
- 非负整数 `model_requests` 取提供方完整请求记录，包含失败尝试。另填 `tool_calls`（提出的调用）、`invalid_reads`、`failed_retries`、`elapsed_ms`。请求数未知时暂停计分。
- known 和 search 成功记录须填 `read_replies`（三条相对路径各自首次成功读取的助手回复序号，从 1 开始）及 `answer_reply`（最终回答序号）。三次读取都必须早于回答，回答序号不能超过实际请求数。search 另填 `discovery_reply`，即成功搜索并返回目标路径的回复序号，必须早于读取 archive/a.txt 的回复。采集脚本提供候选值，仍须核对实际搜索命中、内容和答案。known 至少两次请求和三次有效调用，search 至少三次请求和四次有效调用。有效调用数上界为工具调用数减去无效读取数。
- `usage` 中的 `input`、`cache_write`、`cache_hit`、`output` 各填非负整数或 null。随证据注明输入口径，不能将总输入当未缓存输入。`billed_usd` 只填实际账单的非负十进制字符串或 null。模拟费用另存。

```bash
python3 -B evals/tools/read_batching_score.py /path/to/audited-records.json
python3 -B -m unittest discover -s evals/tools -p 'test_read_batching_*.py'
```

保留失败、超时、中止和未配对的全部记录，缺对时停止比较。计分器只检查提交的记录，无法发现整对遗漏，须对照启动清单。冷热分开比较成功率、请求、工具、无效读取、重试、耗时、用量和总费用。各组总费用包含失败成本，除以成功数得每成功费用。任一金额未知则该组总额和单价未知，零成功不报单价。证据不足、反例失败、成功率下降、无效读取增加或总费用未下降时均不应调整默认提示。
