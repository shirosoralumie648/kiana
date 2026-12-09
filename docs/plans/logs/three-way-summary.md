# Kiana、Codex CLI 与 Claude Code 三方评测

正式快照 2026-12-09T08:27:55.748098+00:00。900 个正式席位中，711 个已收到终态，189 个待终结。已终结席位中，681 个可判按时交付，523 个按时通过，30 个交付结果不可判。三条轨道分别衡量仓库修复、任务切换和跨阶段工程交付，未预设跨轨总榜权重。

三款产品均使用其原生 CLI，在相同的网关模型及主控 high 档位下比较。结果反映产品、工具、会话管理与指定模型的组合。

| 轨道 | 同一网关模型 | 产品 | 按时通过 / 可判 / 计划 | 终态 | 网关估价（美元） | 逻辑 token |
|---|---|---|---:|---:|---:|---:|
| 仓库编程 | DeepSeek V4.1 Flash | Kiana | 27 / 28 / 60 | 29 | ≥4.8612 | ≥40,923,119 |
| 仓库编程 | DeepSeek V4.1 Flash | Codex CLI | 28 / 29 / 60 | 29 | 5.9835 | 61,519,893 |
| 仓库编程 | DeepSeek V4.1 Flash | Claude Code | 20 / 21 / 60 | 29 | ≥4.8176 | ≥51,913,793 |
| 仓库编程 | GLM 5.3 Flash | Kiana | 24 / 27 / 60 | 28 | ≥1.5760 | ≥38,407,630 |
| 仓库编程 | GLM 5.3 Flash | Codex CLI | 20 / 27 / 60 | 28 | ≥5.2280 | ≥143,138,445 |
| 仓库编程 | GLM 5.3 Flash | Claude Code | 17 / 23 / 60 | 28 | ≥3.2284 | ≥74,883,896 |
| 任务切换 | DeepSeek V4.1 Flash | Kiana | 59 / 72 / 72 | 72 | 3.5435 | 10,072,067 |
| 任务切换 | DeepSeek V4.1 Flash | Codex CLI | 54 / 72 / 72 | 72 | 3.8319 | 17,302,285 |
| 任务切换 | DeepSeek V4.1 Flash | Claude Code | 64 / 72 / 72 | 72 | 3.0155 | 17,593,659 |
| 任务切换 | GLM 5.3 Flash | Kiana | 60 / 72 / 72 | 72 | 0.4909 | 6,101,405 |
| 任务切换 | GLM 5.3 Flash | Codex CLI | 48 / 72 / 72 | 72 | ≥0.6590 | ≥13,470,443 |
| 任务切换 | GLM 5.3 Flash | Claude Code | 58 / 72 / 72 | 72 | 0.7003 | 13,191,783 |
| 大型工程 | DeepSeek V4.1 Flash | Kiana | 11 / 17 / 18 | 18 | 37.1766 | 103,021,429 |
| 大型工程 | DeepSeek V4.1 Flash | Codex CLI | 10 / 18 / 18 | 18 | ≥13.6891 | ≥190,292,839 |
| 大型工程 | DeepSeek V4.1 Flash | Claude Code | 7 / 14 / 18 | 18 | ≥12.4129 | ≥214,644,366 |
| 大型工程 | GLM 5.3 Flash | Kiana | 9 / 17 / 18 | 18 | 4.1988 | 83,726,064 |
| 大型工程 | GLM 5.3 Flash | Codex CLI | 4 / 15 / 18 | 18 | ≥6.6450 | ≥178,897,239 |
| 大型工程 | GLM 5.3 Flash | Claude Code | 3 / 13 / 18 | 18 | ≥12.0997 | ≥325,340,875 |

可判包括通过、失败、超时、产品错误及预算耗尽。未核实配置和基础设施错误另列终态。计量仅覆盖已有终态，含失败尝试。完整金额按已录请求的网关价估算。≥ 表示只有下界，现有证据无法给出上界。逻辑 token 的缓存与推理均只计一次。有实付凭据的席位为 0/711。 [正式快照原表](<three-way-formal-live.md>) · [逐格账本](</data/kiana-evals/reports/formal-900-live.json>) · [用量原表](<three-way-formal-usage.md>) · [用量 JSON](</data/kiana-evals/reports/formal-900-usage.json>)

仓库修复有 186 个席位暂缺回执，另有 0 个席位因评分器对照未通过而未派发。镜像下载超时当前影响 0 个席位。准备阶段故障单独对账。

## 同题配对

各格给出完整配对题数 / 计划题数，括号内为左列产品减右列产品的按题等权通过率差（百分点）。仓库每题一轮，切换与工程每题三轮，双方规定轮次均可判才入样。切换分别比较串行和交错。

| 轨道及条件 | 模型 | Kiana − Codex CLI | Kiana − Claude Code | Codex CLI − Claude Code |
|---|---|---:|---:|---:|
| 仓库编程 | DeepSeek V4.1 Flash | 28/60 (+0.0) | 20/60 (+0.0) | 21/60 (+0.0) |
| 仓库编程 | GLM 5.3 Flash | 27/60 (+14.8) | 23/60 (+17.4) | 23/60 (+0.0) |
| 任务切换 · 串行 | DeepSeek V4.1 Flash | 12/12 (+8.3) | 12/12 (+2.8) | 12/12 (-5.6) |
| 任务切换 · 交错 | DeepSeek V4.1 Flash | 12/12 (+5.6) | 12/12 (-16.7) | 12/12 (-22.2) |
| 任务切换 · 串行 | GLM 5.3 Flash | 12/12 (+16.7) | 12/12 (+5.6) | 12/12 (-11.1) |
| 任务切换 · 交错 | GLM 5.3 Flash | 12/12 (+16.7) | 12/12 (+0.0) | 12/12 (-16.7) |
| 大型工程 | DeepSeek V4.1 Flash | 5/6 (+13.3) | 3/6 (+0.0) | 4/6 (-8.3) |
| 大型工程 | GLM 5.3 Flash | 4/6 (+41.7) | 2/6 (+16.7) | 1/6 (-33.3) |

不同产品对可能有不同的完整题集。小样本差值易受单题影响。配对原表列出各家同题三轮全过的题数、含不可判轮次的任务、逐题胜平负、任务级配对 bootstrap 区间与串行减交错的差之差。 [配对原表](<../../../reports/evaluations/formal-900-paired-2026-12-01.md>) · [逐题 JSON](<../../../reports/evaluations/formal-900-paired-2026-12-01.json>)

## 阶段、工件与校准

- **工程工件**　独立分项快照 2026-12-09T08:24:55.542749+00:00。已评分的 101 件中，52 件完整通过。可逐项比较四个保留工程的 24 项功能、DVC/Dask 的目标与回归测试，以及超时工件。 [原表](<../../../reports/evaluations/formal-engineering-deliverables-2026-12-01.md>) · [逐试次证据](<../../../reports/evaluations/formal-engineering-deliverables-2026-12-01.json>)
- **切换阶段**　独立阶段快照 2026-12-09T08:14:19.676081+00:00。345 格进入并完成独立终验，87 格在中间检查失败后停止。 [原表](<three-way-work-stages.md>) · [逐试次证据](</data/kiana-evals/reports/work-switch-formal-stages.json>)
- **校准**　独立校准快照 2026-12-09T08:27:29.167962+00:00。high 校准已派发 96/96 格，通过 84，失败 6，超时 5，待核实 1，对照无效 0。校准用于检验题目和运行环境，单独统计。 [原表](<three-way-calibration-live.md>) · [逐试次证据](</data/kiana-evals/reports/calibration-96-live.json>)
- **大型工程委派**　逐席核对原生创建工具、调用返回、子会话及能归属的模型请求。[工程委派证据](<three-way-engineering-delegation.md>)
- **工程交付声明**　将用户可见终答与原席独立验收逐一对照。[四个保留工程的 72 席](<three-way-heldout-delivery-claims.md>) · [DVC 与 Dask 的 36 席最终对照](<three-way-public-delivery-final.md>)
- **仓库补丁**　逐题列出金补丁、空补丁和六个候选的官方验收，另列按时交付与生成档位复核。[360 格 SWE 工件成绩](<three-way-swe-results.md>)
- **思考强度**　Pydantic 版本升级逐格列出 low、high、Ultra 的目标与回归分、交付期限、实际请求档位与费用。每种配置一轮。[Pydantic 18 格](<three-way-pydantic-effort.md>) · [持久队列三档的 18 格交付、耗时与费用](<three-way-calibration-live.md>)
- **全轮用量**　正式运行、校准、推理档位和历史试跑按实际请求录制去重，列出已观测 token、网关估价下界和计量缺口。[全轮用量与计费覆盖](<three-way-campaign-usage.md>)
- **预算校准**　按产品、模型和轨道列出 96 席实耗，再按 900 席的计划构成折算排期情景。[校准实耗与正式规模情景](<three-way-calibration-budget.md>)

六个大型工程的 108 席已封存。公开版本升级与四个保留工程分别列出按时交付、工件完整和同题三轮通过情况。[大型工程正式对照](<three-way-engineering-final.md>)

全部 432 格切换结果已封存，含各产品串行减交错的差值、置信区间、切回原 A 的身份核验与 B 交付后的回退。[Work 正式对照](<three-way-work-final.md>) · [四类切换场景与逐题三轮结果](<three-way-work-families.md>)

Kiana Work 消融另有 360 个登记席位，已有 0 个原始派发记录，0 个收到可核对身份的终态回执。 [消融登记](<../../../evals/suites/engineering/heldout/ablation/registration.json>)

正式账本 SHA-256 为 `3d1eaaa43fb5bd5dc8782a60f85cb378d995dedd8fdc5855879b4314ab13ce57`。配对和用量由同次发布核验，链接的文件会随后续运行滚动更新。 [发布记录](</data/kiana-evals/reports/formal-900-usage.refresh.json>)
