# Kiana Work 消融的派发和恢复

登记时已有部分三方主测结果，360 个消融身份均在首次消融试次之前冻结。切换 288 席，工程 72 席。工程三臂分别为普通会话禁委派、Work 禁委派、Work 允许按需委派。每组沿用登记的题、模型、重复、臂序和主测身份。完整设计及登记材料见[消融方案](../ablation-design.md)与[机器清单](registration.json)。

## 离线核验

从仓库根目录执行。第一条重新核验两轨原始计划、输入、基础镜像登记、原生 CLI 文件及 360 个身份，并列出本次执行代码 SHA-256。第二条运行不调用 Docker、模型或网关的回归。可加 `--track switch` 或 `--track engineering` 查看单轨数量。

```sh
python3 -B evals/suites/engineering/heldout/ablation/execute.py --dry-run
python3 -B -m unittest discover -s evals/suites/engineering/heldout/ablation -p 'test_*.py'
```

## 主测封存包

`--primary-seal` 指向封存包的入口 JSON。封存发布器负责登记不可变的主账快照，可将入口、快照与复核决定存于同一个封存目录。入口中的相对路径从入口所在目录解析，排除决定中的相对路径从决定文件所在目录解析。主账保留正式报告原有的来源路径和 SHA-256，执行机须能读取这些原始证据。滚动报告与“当天未见新回执”均无法单独满足启动条件。

```json
{
  "schema": 1,
  "status": "sealed",
  "sealed_at": "<带时区的 ISO 8601 时间>",
  "ledger": {"path": "ledger.json", "sha256": "<原始字节的 SHA-256>"},
  "exclusions": []
}
```

执行入口从正式 SWE、切换、内部工程和两个公开工程的原计划、原回执独立重建身份和处置。封存包须包含可复现的 900 个原 ID，三轨分别为 360、432、108。已终结但无法判产品得分的席位可以保留原状态，须有匹配的终态回执。运行中、仅提交待评分、普通缺失、单侧控制及未复核的矛盾控制都不足以封存。执行前还要复核 DVC 和 Dask 各 18 个原身份的独立评分终表，涵盖原生 actor 已超时但官方仍待评分的情况。发布器在 `seal.json` 的 `public_matrices` 内存档两份终表及摘要，执行入口同时核验其与原始文件一致。兼容无此字段的旧格式时，仍须从两份原始独立终表完成相同核验。

对原题客观无法验收的情况，发布者可在 `exclusions` 中列出逐份决定的 `path` 和 `sha256`。每份决定须有 `schema: 1`、`decision: "technically_excluded"`、`track`、`task`、原始 `trial_ids` 数组、`reviewer`、`reviewed_at`、`rationale`，以及 `controls.oracle` 和 `controls.nop` 的 `path`、`sha256`。两条控制须由原账绑定到同一题、同一尝试、同一镜像和评分协议，至少一条可信原始验收与对照预期相反。技术排除仍占原分母。格式示意中的占位文字不能用于放行。

## 封存后执行

先将 `seal` 设为已发布封存包的实际入口路径。第一条验证主测及消融登记，第二条在通过封存、冻结镜像与内部网络预检后启动一个新工程席位。最后一条按登记顺序继续全部剩余席位。缺少封存时，正式命令在接触网关凭据或启动容器前退出。

```sh
seal=/path/to/immutable-primary-900/seal.json
python3 -B evals/suites/engineering/heldout/ablation/execute.py --dry-run --primary-seal "$seal"
python3 -B evals/suites/engineering/heldout/ablation/execute.py --execute --primary-seal "$seal" --track engineering --limit 1
python3 -B evals/suites/engineering/heldout/ablation/execute.py --execute --primary-seal "$seal"
```

首次派发在 `/data/kiana-evals/counterfactuals/kiana-work-ablation-v1/` 建立 `execution-protocol.json`、实际执行源文件副本 `execution-code/` 和协调锁。协议绑定主测封存与快照摘要、原消融登记摘要、运行镜像和容器内 CLI 版本及 SHA-256、旁路目录和执行文件摘要。恢复使用相同树、登记与 seal，运行时摘要变化会阻止沿用原账。

每席持久记录位于 `{switch,engineering}/<trial_id>/`。先独占声明目录并写 `dispatch.json`，关联原主测身份、臂、顺序、协议和专属 `kiana__<trial_id>` 旁路。完成后写入分轨原始结果、`evidence.json` 及最终 `receipt.json`。切换保留严格检查点和 A 恢复证据。工程保留 `actor-outcome.json` 与项目的原独立 grader 结果 `external_grade.json`，分别计量执行和评分时间。超时仍可独立评分可用工作区。原始成绩 `reward`、按时终点 `on_time_full` 与通过协议核验后的终点 `profile_reviewed_on_time_full` 分列。旁路实付无凭据时为 `null`。

重复执行只消费通过摘要校验的终态。同一身份已有旁路、仅有派发标记、回执缺失或摘要改变时，保留该席，暂停其同组后续臂，并继续其他完整独立组。恢复者可以到原目录审查已有证据，原身份的自动派发次数上限始终为一。

执行机上的 `kiana-eval-primary-release-dec01.service` 每四分钟从原始工件检查封存条件。条件齐备后，它调用上面的正式执行入口。`kiana-eval-ablation-observe-dec01.service` 在出现第一份回执后独立统计，直至 360 份终态核验完毕。两者分别使用独占锁，状态保存在 [运行状态目录](</data/kiana-evals/jobs/formal-then-work-ablation-dec01>)。在同一台评测机可用 `systemctl --user status` 加服务名查询进程。手动恢复命令分别为 `python3 -B evals/suites/engineering/heldout/ablation/supervise.py release` 与 `python3 -B evals/suites/engineering/heldout/ablation/supervise.py observe`。
