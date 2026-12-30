# 三方评测现状与可追溯结论

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 三方原生评测（900 席）与 Kiana Work 消融对照（360 席）的设计口径、冻结身份、本机原始证据现状、不可比边界与离线复算方法 |
| 维护责任 | `evals/` 与 Wiki 维护者 |
| 最后核对 | 2026-12-26 |
| 核对提交 | afe42b5e7ed263180b22c0a6871bd44de33e6727（本次核对时的工作树 HEAD；提交前核对基准提交） |

本页只整理可复核的评测设计与证据现状，不替代 [Kiana 工程 Wiki](../00-README.md) 的工程入口。相关验证口径见 [验证矩阵与产品验收](../12-validation.md)，本地评测产物存放约定见 [工程与运维](../10-engineering-operations.md)。

## 1. 第一屏结论：现在能说什么、不能说什么

三方评测的设计规模是 **900 个原生正式席位**（三方产品对比）加上 **360 个 Kiana Work 消融对照席位**。正式三方对比跑的是 Kiana `0.1.0` **开发构建**二进制，不是今天 `dev` 分支现编出来的程序。本次（2026-12-26）在这台机器上没有找到可复核的完整原始封存证据，所以现在对「哪家通过率高」「串行与交错哪个更好」「Kiana Work 更好还是更费」都不下结论。历史 Markdown 报告里的数字只是二手快照（Views），原始账本和回执（Evidence）不在本机、无法复核。

| 评测 / 对比项 | 设计规模 | 本机证据现状（2026-12-26 实测） | 当前结论 |
| --- | --- | --- | --- |
| 900 席总体及分轨道通过率与产品配对差值 | SWE 360（60 题 × 1 轮 × 2 模型 × 3 产品）+ switch 432（12 题 × 2 条件 `serial`/`switch` × 3 轮 × 2 模型 × 3 产品）+ engineering 108（6 题 × 3 轮 × 2 模型 × 3 产品）= 900 | 无 `/data/kiana-evals`；可检索范围内未找到 `formal-900-sealed/seal.json` 或 `ledger.json`；脚本 B `--only primary` 对 `/data/kiana-evals` 退出码 3（`reason: primary_seal_missing`） | 无完整结果，不可比，不给结论 |
| 差分回归榜（`triage_engine.py`） | 按 `--agent name=dir` 输入的各产品 Harbor 试次（至少主评 + 参照两组，需同题可配） | 可检索范围内 Harbor 试次回执 `result.json`（含 `task_name` 与 `verifier_result`）命中 0 个；仅有 2 个同名非 Harbor 文件（见 §5） | 缺原始结果，不可比，不下结论 |
| 360 席 Kiana Work 消融（含「更好还是更费」） | switch 288（12 题 × 2 条件 × 3 轮 × 2 模型 × 2 臂）+ engineering 72（4 个保留项目 × 3 轮 × 2 模型 × 3 臂）= 360；对应 168 个不同主评坐标 | 未找到 `execution-protocol.json`、Work `receipt.json` 或 `work-analysis.json`；脚本 B `--only work` 退出码 3（`reason: work_analysis_not_supplied`） | 无完整对照结果，不下‘更好还是更费’的结论 |
| 费用 / 用量对比 | 网关估价需完整 token 计量 + 冻结价表 `tariff.json`；账户实付为 `actual_billed_usd` | 无封存账本与完整 wiretap 计量；登记与分析口径里 `actual_billed_usd` 为 `null`（未知） | 费用高低不可比，不给结论（账户实付未知） |

**三家冻结产品身份**（冻结二进制哈希来源：`276ea4de` 的 `docs/plans/logs/evidence/three-way-native-binaries.json`，详见 §3）：

- Kiana：`0.1.0` 开发构建，`/usr/local/bin/kiana` SHA-256 `5831252c38bbb261a8b1a7160a6157f8ba3914d3a0a59da0ec51403754402290`。
- Codex CLI：`0.172.0`，`/usr/local/bin/codex` SHA-256 `ad83b94c093f0cdd8176a6bc8005a461bdf23a759863e157d40f562b8a9d664d`。
- Claude Code：`2.1.332`，`/usr/local/bin/claude` SHA-256 `a2df1f41bb00250992926420d0063f89b127cb81abdd284dbefb80c50ff1d026`。

**Cargo 包版本号相同不等于二进制相同**：`0.1.0` 这个版本号还被 2026-12-18 的发布提交 `0c1eb522e07a9654ff8882dc042386fe2c8fa5b7` 使用，但三方评测跑在 2026-12-01 至 2026-12-09，用的是哈希为 `5831252c…2290` 的开发构建二进制。拿今天从 `dev` 或 `master` 编出的 `0.1.0` 二进制去解释这批结果，身份就对不上。

## 2. Spec / Evidence / Views 三层可追溯模型

本页所有结论按三层证据模型组织，目的是防止「拿一份 Markdown 报告当成原始数据还在本机」的误读：

- **Spec（登记与冻结规格）**：git 内受版本控制或按 SHA-256 固定的设计文件，例如 `evals/tools/formal_report.py` 与 `evals/tools/compare_formal.py` 里的 `DESIGN` 常量、`evals/suites/engineering/heldout/ablation/registration.json`（SHA-256 固定为 `an.PIN`）、`evals/suites/engineering/heldout/ablation/arms.py`、镜像 tag 与二进制哈希表。Spec 只回答「打算测什么、按什么规则测」，**不证明跑过**。
- **Evidence（原始证据）**：磁盘上的真实试次回执与账本，如 `result.json`、`diagnostics.json`、`receipt.json`、`dispatch.json`、观察 JSON、原生 `runs/`、`datasets/work-switch-formal-20261201/manifest.json`、`reports/formal-900-sealed/` 下的 `seal.json`、`ledger.json`、`exclusion-*.json`、`*-final.json`。每条 Evidence 引用必须带**文件路径 + 内容 SHA-256**，且核验时文件是普通文件（不是符号链接）。
- **Views（派生视图与报告）**：由 Evidence 计算出的 Markdown/JSON 报告，如 `formal_report.py` 输出、`compare_formal.py` 输出、`three-way-final-1260/report.md`、历史 `three-way-*.md` 和本 Wiki 页面。Views 可以重建，本身**不是**原始证据；Views 里的 `source.sha256` 只证明文件字节摘要对应，**不证明输入内容完整可比**（18 个 `unbound` 席位的报告照样能过 `compare_formal.py`，就是反例）。

三条铁律：

1. View 不能反推 Evidence 在本机存在。git 里能 `git show` 出来的历史 Markdown 只证明「当时有人写过这份视图」，不证明原始 `ledger.json` 或 `receipt.json` 今天还能在本机找到。
2. 历史 Views 脱离 Evidence 时，只能放进 §10 作二手快照存档，并统一挂不可比结论。
3. 本页 §1 结论表里的任何数字，都只能来自脚本 B（`verify_evidence.py`）退出码 0 的输出，且必须紧邻记录 Evidence 的文件路径和 SHA-256。脚本 B 非 0 时，只写本页的三句固定不可比文案之一。

## 3. 设计规模与冻结身份

### 3.1 900 席组成与 6 个工程题

| 轨道（账本 `track`） | 题目与轮次 | 条件 `condition` | 模型数 × 产品数 | 席位数 |
| --- | --- | --- | --- | --- |
| `swe`（仓库编程） | 6 个公开仓库各 10 题 = 60 题 × 1 轮 | `single`（单题修复） | 2 × 3 | 360 |
| `switch`（任务切换） | 12 个 `work-formal-*` 题 × 3 轮 | `serial` / `switch`（串行 A→A→B / 交错 A→B→A） | 2 × 3 | 432 |
| `engineering`（大型工程） | 6 题 × 3 轮 | `project` | 2 × 3 | 108 |
| 合计 | 360 + 432 + 108 | — | — | **900** |

工程轨 6 题的具体身份（源码 `formal_report.py`）：

- 2 个公开升级题：`formal_report.DVC = 'iterative__dvc_3.12.0_3.13.0'`、`formal_report.DASK = 'dask__dask_2023.6.0_2023.6.1'`。
- 4 个保留（heldout）Python 项目：`click`、`diskcache`、`networkx`、`tinydb`（工程条件在账本里记为 `condition='project'`）。

模型、网关与产品列表：

- `formal_report.MODELS = ('workbuddy/deepseek-v4.1-flash', 'workbuddy/glm-5.3-flash')`：DeepSeek V4.1 Flash 的 `contextWindow=1000000, maxTokens=128000`；GLM 5.3 Flash 的 `contextWindow=1000000, maxTokens=131072`（取自 `evals/adapters/harbor/gateway_models.json`）。思考强度登记均为 `high`。
- 网关地址 `http://172.23.0.1:3437`，隔离 Docker 网络 `kiana-eval-actors`。
- `formal_report.PRODUCTS = ('kiana', 'codex', 'claude-code')`。

### 3.2 冻结容器与二进制身份

来源：`276ea4ded5815659abec9dcb802a3f5c071f2b4d` 提交的 `docs/plans/logs/evidence/three-way-native-binaries.json`。

- 镜像 tag `kiana-eval-native:20261201`（来自该提交 `2026-12-01-three-way-eval.md` 正文与 `evals/adapters/native/build_image.py` 等脚本的 `--tag`/`--image`/`--tools-image` 默认值；该 JSON 自身不存 tag 字段，存的是镜像 ID 键 `native_image`）。
- `native_image`（即 `image_id`）：`sha256:a65a82addfe04a95aa0b6c75197c3d517b77356a1a3c46c9b8a547308a38b648`。
- 容器内工具版本（同提交 `2026-12-01-three-way-eval.md` 自述）：Python `3.13.7`、Git `2.39.5`。注意这与在宿主机上跑外层编排 `three_way_final.py` / `analysis_bundle()` 的 Python 版本是两回事（后者见 §11）。
- `image_label_revision` 字段实测为 `null`：镜像 label 未记录 git revision，所以必须用下面的二进制哈希固定产品身份。
- 二进制哈希测量方式：JSON 的 `inspection` 字段原文为 `Docker --pull=never --network none --read-only, /usr/bin/sha256sum`，即在禁网只读容器里用 `/usr/bin/sha256sum` 测量：

| 容器内路径 | 产品 / 版本 | SHA-256 |
| --- | --- | --- |
| `/usr/local/bin/kiana` | Kiana `0.1.0` 开发构建 | `5831252c38bbb261a8b1a7160a6157f8ba3914d3a0a59da0ec51403754402290` |
| `/usr/local/bin/codex` | Codex CLI `0.172.0` | `ad83b94c093f0cdd8176a6bc8005a461bdf23a759863e157d40f562b8a9d664d` |
| `/usr/local/bin/claude` | Claude Code `2.1.332` | `a2df1f41bb00250992926420d0063f89b127cb81abdd284dbefb80c50ff1d026` |
| `/usr/local/bin/codex-code-mode-host` | Codex code-mode host（随 Codex 冻结） | `1800682c85429ff546b23a1aa96b5c1405fe74ac6743690d89d6dc5cfaf3b4f1` |

该 JSON 的 git 溯源：提交 `276ea4ded5815659abec9dcb802a3f5c071f2b4d`，git blob `70b8168365cb37aee7fbb3a71860c84b9cce00b1`，内容 SHA-256 `8c298886c851f5949baa4733d7c7402868a9169b0e569d2dd63bf06dfd187fa8`。另外 JSON 里的 `formal_switch_manifest` 为 `/data/kiana-evals/runs/work-switch-formal-high-dec01-a/plan.json`，其 `formal_switch_manifest_sha256` 为 `0a56186a4eb795f2078d86566313faeab40a26061b59a44df8f8943495a343b6`（与 §9 的 `plan_inputs` 一致）。

## 4. 两套数据目录结构（严禁混用）与权限语义

仓库周边存在两种完全不同形态的评测数据目录。把它们混用是读错数的首要原因。

### 4.1 Layout A：Harbor jobs 目录树（喂给 `triage_engine.py` 和脚本 A）

- 目录形态：`<agent_root>/.../result.json`。`triage_engine.py` 的 `discover_trials` 用 `root.rglob("result.json")` 递归**任意深度**查找。
- 典型上游布局：`run_differential_harbor.py` 的目录是 `<data-root>/runs/<run_id>/jobs/<agent>/<trial_id>/...`（Harbor 在 `jobs/<agent>` 下再建 job/trial 子目录）。所以给 `triage_engine.py` 传 `--agent kiana=<data-root>/runs/<run_id>/jobs/kiana`，wiretap 根传 `--wiretap-root <data-root>/runs/<run_id>/wiretap`。
- 单条 `result.json` 及配套文件的关键字段：
  - `task_name`（过滤时只看键在不在 `data` 里）、`trial_name`（缺省用 `trial_dir.name`）。
  - `verifier_result.rewards`：`extract_reward` 先取 `rewards["reward"]` 若为 `int`/`float`，否则取 `rewards` 中数值的最小值（注意 Python 里 `bool` 是 `int` 子类）。
  - `exception_info`（异常 `exception_type` / `exception_message`）、`agent_result`（`metadata.termination_reason`、`n_input_tokens`、`n_cache_tokens`、`n_output_tokens`、`cost_usd`）。
  - `<trial_dir>/agent/diagnostics.json`（工具调用与错误计数、`assistant_messages`、`termination_reason` 等）。
  - `<trial_dir>/agent/kiana.stderr.log`：所有 agent（不只是 kiana）都会读末尾 8000 个字符做正则探针匹配。
- 可选 `--wiretap-root` 下 `wiretap_summary.json` 的候选路径按以下顺序查找，取第一个存在且 JSON 能解析的；若解析抛 `OSError` 或 `json.JSONDecodeError`，原模块会 `pass` 静默跳到下一个候选（**静默丢摘要陷阱**，脚本 A 专门堵这个洞）：
  1. `<wiretap-root>/<agent>__<trial_dir.parent.parent.name>/wiretap_summary.json`（注释针对单层 `<agent>/<planned-id>/<job>/<trial>` 布局，此时 `parent.parent.name` 是 planned-id；目录层级更深时取到的是中间目录名，因此 3 个候选都要查）。
  2. `<wiretap-root>/<agent>__<trial_name>/wiretap_summary.json`（`trial_name` 取 `result.json` 的 `trial_name` 字段，缺省才是目录名）。
  3. `<wiretap-root>/<trial_name>/wiretap_summary.json`。

  脚本 A 对这 3 个候选位置里**所有**实际存在的文件逐个严格 `json.loads` 并要求结果是 `dict`，任何一个坏掉都报错并以退出码 2 结束（宁可拦住，也不放过被静默 `pass` 的坏文件）。

### 4.2 Layout B：原生正式账本树 `<data-root>`（喂给原生报告与封存脚本）

喂给 `formal_report.py` / `seal_formal.py` / `compare_formal.py` / `three_way_final.py` / `analyze.py` 的是原生数据根 `<data-root>`（默认 `/data/kiana-evals`），结构如下：

- 5 个固定 `runs/` 子目录（每个含 `trial_plan.json` / `plan.json` 和各席位回执）：
  - `runs/swe-pro-six-high-suite-dec01`
  - `runs/work-switch-formal-high-dec01-a`
  - `runs/heldout-engineering-high-a`
  - `runs/evo-dvc-high-formal-dec01-a`
  - `runs/evo-dask-high-formal-dec01-a`
- `datasets/work-switch-formal-20261201/manifest.json`：SHA-256 `2333b658d055d3df59d66e9aad4316db70c56753c34b59e1e54ea946646dabd1`。
- `wiretap/isolated-actors-dec01`：默认 wiretap 根目录。注意 `analyze.py` 的 `trace_root` 取自 `runs/heldout-engineering-high-a/plan.json` 里的配置，不能一概假设一定是 `<data-root>/wiretap`。
- `reports/formal-900-sealed/`：`seal.json`、`ledger.json`、`exclusion-<sha>.json` 以及 `<parent-name>-final.json` 公开矩阵文件（`<sha>`、`<parent-name>` 为说明性通配占位，实际文件名由封存工具生成）。
- `counterfactuals/kiana-work-ablation-v1/`（即 `registration.json` 顶层 `result_root` 字段的值）：`execution-protocol.json`、`execution-code/...`，以及每个试次单元目录 `<result_dir>`（形如 `switch/<64hex>` 或 `engineering/<64hex>`），里面放 `dispatch.json`、`receipt.json`、观察文件等。
- `reports/three-way-final-1260/`：固定 12 个文件（源码 `three_way_final.py` L358–363 与 L578 核实）：`analysis-source.zip`、`work-registration.json`、`summary.json`、`primary-paired.json`、`primary-usage.json`、`primary-paired.md`、`primary-usage.md`、`primary-capture-index.json`、`tariff.json`、`work-analysis.json`、`report.md`（`render` 在内存生成后写盘）、`seal.json`（`publish` 最后写入的包级封存索引，含 `schema, primary_trials, ablation_trials, report_sha256, sources, files` 哈希表，**不是** `formal-900-sealed/seal.json`）。
- 原生账本（`ledger.json`）行字段：`track, task, model, repeat, condition, product, run, manifest, trial_id, status, actual_cost_usd, artifacts`。不要把 Layout A 的 `task_name`/`verifier_result` 与 Layout B 的账本行当成同一种格式。

给脚本 B（§8）传参时的对应关系：给 `--paired` 传发布包里的 `primary-paired.json`（其 `paired['source']` 指向封存账本哈希，或在本地用 `compare_formal.py --report <data-root>/reports/formal-900-sealed/ledger.json` 生成的 `paired.json`）；给 `--work` 传发布包里的 **`work-analysis.json`**（它是 `analyze.py` 产出的完整 dict，含 `trials`、`execution_protocol`、`registration` 等；包里的 `summary.json` 只是汇总摘要、没有 `trials`，不能传给 `--work`）；`--formal` 不能拿发布包摘要代替账本，它是给 `formal_report.py` 现算的报告 JSON 做逐 `trial_id` 行级交叉核对用的（现算 JSON 带时间戳，`compare_formal.py` 若拿它做 `--report` 会记录不同的 `source.sha256`，不能传给 `--paired`；见 §7.3 与 §8）。

### 4.3 目录权限与完整性语义（不要把权限位吹成防篡改）

- `seal_formal.py --publish` 发布时设置 `umask(0o077)`：目录权限 `0o700`（属主可读写执行），内部所有文件权限 `0o400`（只读）。流程是先在暂存目录写完，经 `verify` 重读核对后再 rename 落位。
- `three_way_final.py --publish` 发布时：暂存目录 `0o700`、文件 `0o400` 并逐个 `fsync`，再用 `renameat2(RENAME_NOREPLACE)`（仅当目标不存在时才改名，绝不覆盖已有目录）落到 `reports/three-way-final-1260`，最后把目标目录权限设为 `0o500`（文件仍为 `0o400`）。
- **为什么这些权限不等于防篡改**：在 POSIX/Linux 下，`rm` 删除一个文件检查的是**父目录**有没有写权限，不看文件本身是不是 `0o400` 只读：
  - 文件属主对自己的 `0o700` 目录天然有写权限，可以直接 `rm` 掉里面的 `0o400` 文件；
  - `0o500` 目录能挡住随手 `rm`，但目录属主执行一句 `chmod u+w <dir>` 就能恢复写权限再删改。
- 真正的完整性保证是**重新核对文件清单和每个文件的 SHA-256**：不加 `--publish` 跑 `seal_formal.py` 的核对分支、`three_way_final.py` 对已有目标自动执行的只读 `verify_package`，以及本页脚本 B。
- 因此任何人都不要对已封存的 `formal-900-sealed` 或已发布的 `three-way-final-1260` 里的文件或目录本身执行 `rm`、`mv`、`chmod`、`touch` 或编辑器覆盖保存；怀疑封存有问题时先做只读核验，确需处理残留目录也必须先问用户。

## 5. 本机数据现状与全盘只读检索实录

### 5.1 基线环境（2026-12-26 实测）

- 检索时间：`2026-12-26 14:33:53 CST`（Asia/Shanghai），日期 `TZ=Asia/Shanghai date +%F` = `2026-12-26`。
- 核对时工作树 HEAD：`afe42b5e7ed263180b22c0a6871bd44de33e6727`（分支 `docs/issue-553`）。
- `uname -a`：`Linux 0cabfjdj-X8MNG3sewx 6.8.0-138-generic #138~22.04.1-Ubuntu SMP PREEMPT_DYNAMIC Fri Aug  7 13:43:15 UTC  x86_64 x86_64 x86_64 GNU/Linux`。
- 本机文件系统挂载（读 `/proc/mounts`）：根文件系统 `/dev/vda3` 挂载在 `/`（ext4），另有独立分区 `/dev/vdb1` 挂载在 `/data`（ext4）；`/boot/efi` 为 vfat，其余为 `/sys`、`/proc`、`/dev`、snap loop（squashfs 只读）、`/run` tmpfs 及少量 fuse 挂载。因此分两次扫描：`find / -xdev` 扫根分区，另单独 `find /data -xdev` 扫 `/data` 分区，避免跨挂载重复。`/proc`、`/sys`、`/dev` 属于虚拟文件系统未纳入检索；全程只读检索，未使用 `sudo`。
- `locate` / `plocate`：`command -v locate plocate` 均无输出（未安装），因此没有索引库查询结果，所有结果都来自现场 `find`（索引库即使存在也可能过期）。
- 环境变量：只列变量名、绝不打印值（防止泄露密钥），命令 `env | cut -d= -f1 | grep -iE 'harbor|eval|kiana|data|cache'` 退出码 `0`，唯一命中的变量名是 `XDG_DATA_DIRS`（未读取其值，也未把它当作数据目录证据）。

### 5.2 关键目录 `ls -ld` / `du` 实测（逐条分开执行）

| 命令 | 退出码 | 实测结果与说明 |
| --- | --- | --- |
| `ls -ld /data/kiana-evals` | 2 | 没有那个文件或目录 |
| `ls -ld <本工作树>/target/kiana-eval-reports`（绝对路径 `/data/kiana-fast/wt-553/target/kiana-eval-reports`） | 2 | 没有那个文件或目录 |
| `ls -ld <本工作树>/reports` 与 `.../reports/evaluations` | 2（各一次） | 两个目录都不存在 |
| `ls -ld <本工作树>/docs/plans/logs` | 2 | 没有那个文件或目录（当前分支无该目录） |
| 主仓库只读对照：`ls /data/kiana/reports`、`ls -ld /data/kiana/target/kiana-eval-reports` | 0 / 2 | `/data/kiana/reports` 内只有 `issues-2026-12-20.html`（issue 整理网页，**不是评测原始结果**）；`/data/kiana/target/kiana-eval-reports` 不存在 |
| `ls -la ~/.cache/harbor-eval/` 与 `du -sh ~/.cache/harbor-eval/` | 0 | 大小 `107M`；目录权限 `drwxrwx---`；里面只有 `frontier-harness-eval-v1.1.0` 和 `kiana-smoke` 两个**任务定义**目录，不是试次运行结果 |
| `/usr/bin/find ~/.cache/harbor-eval -type f -name result.json`（stderr 单独存文件统计） | 0 | 命中 `result.json` **0** 个，`Permission denied` **0** 处 |

与 2026-12-25 主对话给出的参考锚点对照：`/data/kiana-evals` 不存在、`target/kiana-eval-reports` 不存在、`~/.cache/harbor-eval` 约 107M 且只有任务定义目录、`result.json` 为 0 个——本次实测全部一致。

其余顶层目录探测 `ls -ld /home /home/* /Users /mnt /media /srv /opt /data /data/*`（合并探测那条整体退出码 `2`，因为 `/Users` 不存在；单独 `ls -ld` 时 `/mnt`、`/media`、`/srv`、`/opt`、`/home`、`/data`、`/tmp` 均退出 `0`）：`/Users` 不存在；`/home/ctyun` 权限 `drwxr-x---` 属主为当前用户（可读），`/home/natfrp` 属主为 `natfrp`；`/data` 下有 `cache`、`cargo-target`、`kiana`、若干 `wt`/工作树目录，以及 `/data/lost+found`（`drwx------ root root`，普通用户不可读）。

### 5.3 全分区 `find -xdev` 与各目标命中统计

执行的两条全分区只读检索（以及 `/root` 专项检索）：

```bash
/usr/bin/find / -xdev \( -name formal-900-live.json -o -name formal-900-sealed -o -name three-way-final-1260 -o -name three-way-final -o -name wiretap_summary.json -o -name result.json -o -name 'kiana.stderr.log' \)
/usr/bin/find /data -xdev \( -name formal-900-live.json -o -name formal-900-sealed -o -name three-way-final-1260 -o -name three-way-final -o -name wiretap_summary.json -o -name result.json -o -name 'kiana.stderr.log' \)
/usr/bin/find /root -maxdepth 6 \( -name result.json -o -name formal-900-live.json -o -name three-way-final-1260 -o -name formal-900-sealed \)
```

`find /`（`-xdev`）退出码 **1**，stderr 中 `Permission denied` / `权限不够` 共 **75** 处（其他错误 0），表示这 75 个无权限目录**没有被搜索**；`find /data`（`-xdev`）退出码 **1**，无权限跳过 **1** 处（`/data/lost+found`）。`/root` 本身 `ls -ld` 退出 0（权限 `drwx------ root root`），但 `find /root -maxdepth 6 ...` 退出码 **1**，stderr 报 `权限不够`（`Permission denied`）：**无权限跳过，未使用 sudo，不能把无权限当成不存在**。`/Users` 不存在（`ls -ld` 退出 2）。

| 检索目标 | 检索路径范围 | 命中数 | 无权限跳过处数 | 状态说明 |
| --- | --- | --- | --- | --- |
| `formal-900-live.json` | `/`（`-xdev`）与 `/data`（`-xdev`），覆盖 `/tmp`、`/home`（可读部分）、`/opt`、`/srv`、`/mnt`、`/media` | 0 | `/` 上 75 处 + `/data` 上 1 处（含 `/root` 整目录、其他 root 私有目录等） | 在已搜索范围内未找到；权限跳过目录未搜索 |
| `formal-900-sealed` 目录 / `seal.json` | 同上 | 0 | 同上 | 同上；脚本 B 实跑 `/data/kiana-evals` 报 `primary_seal_missing` |
| `three-way-final-1260` / `three-way-final` | 同上 | 0 | 同上 | 在已搜索范围内未找到发布包 |
| Harbor 试次 `result.json`（含 `task_name` 与 `verifier_result`） | 同上（含 `~/.cache/harbor-eval` 单独查） | **0**（Harbor 回执 0；同名非 Harbor 文件 2 个，见下） | 同上 | 仅有的 2 个 `result.json` 均不是 Harbor 试次回执 |
| `wiretap_summary.json` | 同上 | 0 | 同上 | 在已搜索范围内未找到抓流量摘要 |
| `kiana.stderr.log` | 同上 | 0 | 同上 | 在已搜索范围内未找到试次 stderr 日志 |
| Work `receipt.json` / `execution-protocol.json` | 同上（并核对 `formal-900-live.json` 等关联名） | 0（`execution-protocol.json` 全分区命中 0） | 同上 | 未找到 Work 执行协议与回执证据根 |

可检索范围内一共只搜到 2 个文件名为 `result.json` 的普通文件，逐个算 SHA-256 并用 Harbor 回执判据（`isinstance(d, dict) and "task_name" in d and "verifier_result" in d`）分类：

1. `/var/lib/cloud/data/result.json`：SHA-256 `05e3d8878bf40a6a3564afccc1c93baebae08e1d10d787ffdfb0ce164d352e16`。内容是 cloud-init 的系统初始化状态 JSON（形如 `{"v1": {"datasource": null, "errors": ...}}`），**不是** Harbor 试次回执。
2. `/data/cache/cargo/registry/src/rsproxy.cn-e3de039b2554c837/schemars-0.8.22/tests/expected/result.json`：SHA-256 `4c7e82f1180f3679ea075d7eee24da1ddbd4f1ef64a610cdee466a2012292555`。它是 Rust 依赖包 `schemars` 自带的测试期望输出夹具，**不是** Harbor 试次回执，也不参与任何模型评测。

本机没有任何局部真实评测批次可报进度（找到的 Harbor `result.json` 为 0 份，含 `reward` 的份数为 0），因此 §1 与 §5 的结论列不需要填写部分批次进度。即使将来只找到一部分局部回执，也只报进度计数（找到 N 份文件、其中 M 份含 `reward`），并遵守两条纪律：

- Harbor `result.json` 的文件数**绝不能**直接当作原生 900 席账本的完成数——原生 900 席完成与否只看 `reports/formal-900-sealed/seal.json` 加 `ledger.json` 并通过脚本 B 核验。
- 缺局部输入时用对应固定文案，不把局部计数写成通过率结论。

本页统一使用的三条固定不可比文案（逐字一致，全页任何「不可比」结论都引用这三句之一；issue `#510` 讨论中也认可「标明不可比、不给结论」的处理原则，本页统一收敛为下面三句固定表述）：

- `缺原始结果，不可比，不下结论`（用于 Harbor 差分原始 `result.json` 缺失等场景，如 §1 差分回归榜行与 §10 历史快照）
- `无完整结果，不可比，不给结论`（用于 900 原生正式账本/通过率/配对区间场景）
- `无完整对照结果，不下‘更好还是更费’的结论`（用于 360 席 Kiana Work 消融及其费用对照场景）

脚本 B 在本机的真实核验结果（在仓库根目录运行 `PYTHONDONTWRITEBYTECODE=1 python3 -B <提取目录>/verify_evidence.py --repo "$PWD" --data-root /data/kiana-evals`，不加 `--only` 即默认 `--only all`）：

```text
PRIMARY: 无完整结果，不可比，不给结论
reason: primary_seal_missing
WORK: 无完整对照结果，不下‘更好还是更费’的结论
reason: work_analysis_not_supplied
```

退出码为 **3**，`stderr` 为空（退出码 3 表示离线核验未通过，不是崩溃）。

## 6. 离线命令模板与参数核实（全部基于本机 `--help`）

下表 10 个脚本的参数名、默认值与必填性，均已在本机用 `PYTHONDONTWRITEBYTECODE=1 python3 -B <脚本路径> --help` 逐一核对，**10 条命令退出码全部为 0**（完整 `--help` 原文见本次 PR 正文第 2 节）。补充核对脚本 B 的参数见 §8。

| 脚本 | 关键参数与默认值 | 必填项 | 写哪里 / 退出码要点 |
| --- | --- | --- | --- |
| `evals/tools/triage_engine.py` | `--agent name=dir`（可重复）、`--primary`（默认 `kiana`）、`--k`（默认 `3`）、`--wiretap-root`、`--counterfactuals`、`--out-dir` | `--agent`、`--out-dir` | 在 `--out-dir` 下覆盖写 `triage_report.json` 和 `triage_report.md`（并把 Markdown 打到 stdout）；正常退出 0；输入异常未捕获退出 1；`--agent` 无 `=` 时 `spec.split("=", 1)` 抛 ValueError 退出 1 |
| `evals/tools/three_way_final.py` | `--data-root`（默认 `/data/kiana-evals`）、`--publish`（flag） | `--data-root` 有默认但建议显式传 | 不加 `--publish` 不写新发布；只在源齐备、加 `--publish` 且目标不存在时原子发布到 `<data-root>/reports/three-way-final-1260`（12 个文件）；结果 JSON 打印在 **stdout**，退出码 `0`（`ready` 或已存在的 `published`）/ `3`（`pending`）/ `2`（`invalid`） |
| `evals/tools/formal_report.py` | `--runs`（默认 `/data/kiana-evals/runs`）、`--wiretap-root`、`--swe`（默认 `swe-pro-six-high-suite-dec01`）、`--switch`（默认 `work-switch-formal-high-dec01-a`）、`--heldout`（默认 `heldout-engineering-high-a`）、`--dvc`（默认 `evo-dvc-high-formal-dec01-a`）、`--second-public`（默认 `None`）、`--json`、`--markdown` | `--json`、`--markdown` | 写 `--json`/`--markdown`；`--second-public` 省略时不报错但产生 18 个 `unbound`；显式传了未获准的 run 目录名抛 `ValueError` 退出 1；输入输出路径重叠或输出落在源 run 目录内退出 1；run 名不是纯目录名也拒绝 |
| `evals/tools/seal_formal.py` | `--data`（默认 `/data/kiana-evals`）、`--output`（默认 `<data>/reports/formal-900-sealed`）、`--reviewed-exclusion`（可重复）、`--publish` | 均有默认值 | **不加 `--publish` 不写任何文件**：已封存且核对通过返回 `status:"sealed"` 退出 0；源已齐但未封存返回 `status:"ready_for_verification"` 退出 0；有未决项或等公开矩阵返回 `status:"pending"` 退出 3；源/设计/既有封存核验异常未捕获退出 1 |
| `evals/tools/compare_formal.py` | `--report`、`--json`、`--markdown`、`--bootstrap-draws`（默认 `5000`）、`--seed`（默认 `20261201`） | `--report`、`--json`、`--markdown` | 三个路径 resolve 后必须互不相同，否则 `parser.error` 退出 2；成功打印 `8 strata, 2 switching contrasts` 退出 0（**对含 18 个 `unbound` 的输入也退出 0 并给数字**）；`compare` 抛出的 `ValueError` 未捕获退出 1 |
| `evals/tools/formal_usage.py` | `--report`、`--wiretap-root`、`--tariff`（默认 `evals/adapters/harbor/gateway_models.json`）、`--cache`、`--json`、`--markdown`（可选） | `--json`（`--markdown` 可选，`--report` 建议显式传） | 报告、价表、trace 输入和输出路径必须互不相同，且输出不能落在源 run 目录内，否则 `p.error` 退出 2；默认 `--tariff` 指向 git 跟踪的 `evals/adapters/harbor/gateway_models.json` |
| `evals/tools/formal_efficiency.py` | `--report`、`--usage`（默认 `/data/kiana-evals/reports/formal-900-usage.json`）、`--json`、`--markdown` | `--report`、`--json`、`--markdown`（注意 `--markdown` **必填**） | 输入输出必须互不相同（退出 2）；`usage['source_report_sha256']` 必须等于 `--report` 文件字节 SHA-256，否则报 `usage belongs to a different primary snapshot` 退出 2 |
| `evals/tools/engineering_results.py` | `--report`（默认 `/data/kiana-evals/reports/formal-900-live.json`）、`--json`、`--markdown` | `--json`、`--markdown` | 它的 `main` 汇总的是 **108 席主工程账本**（不是 360 Work）；它的 `DIMENSIONS` 常量给 4 个保留项目评分维度用，被 `analyze.py` 引用 |
| `evals/suites/engineering/heldout/ablation/analyze.py` | `--data-root`（默认 `/data/kiana-evals`）、`--json`、`--markdown` | `--json`、`--markdown` | 先 `build()` 再查输出路径保护；两个输出相同或落在 `{data/runs, data/datasets, data/counterfactuals, data/wiretap, register.HERE, trace_root}` 内 `cli.error` 退出 2；`claimed==0 and terminal_receipts==0` 时打印跳过提示、退出 0 且**不写文件**（旧文件不动）；否则原子写两个文件并打印 `<claimed> claimed, <terminal_receipts> terminal receipts / 360` 退出 0；`build`/`protocol` 异常未捕获退出 1 |
| `evals/tools/run_differential_harbor.py` | 必填 `--dataset DATASET` 与 `--run-id RUN_ID`（`--dataset` 为本地 Harbor 数据集目录）；`--data-root`（默认 `/data/kiana-evals`）、`--agents`、`--model`、`--env-file`、`--upstream-gateway`、`--wiretap-bind`、`--wiretap-container-url`、`--api-key-name`、`--codex-api-key-name`、`--codex-api-format`、`--eval-tier`（`short`/`task`，默认 `short`）、`--max-cost-usd`、`--k`、`--concurrency`、`--batch-size`、`--timeout-multiplier`、`--reasoning-effort`、`--max-turns`、`--limit`、`--task`（可重复）、`--min-root-gib`、`--min-data-gib`、`--dry-run`、`--mcp-only-tools`、`--prune-images-each-batch`（已弃用占位 flag） | `--dataset`、`--run-id`（见 `--help` usage 行） | `--dry-run` 只打印 `[dry-run:<product>] ...` 计划命令、不调用模型，但在返回前就会在 `<data-root>/runs/<run_id>` 下建 `jobs`、`wiretap`、`triage` 目录；非 dry-run 会执行 Harbor 付费评测，triage 子进程失败时抛 `CalledProcessError` 并以非零码退出；`--eval-tier task` 要求每道题的 `task.toml` 有 `[agent] timeout_sec`，`--max-cost-usd` 必须为正数，成绩按 `eval_tier` 分表 |

最容易搞混的参数名对照（复制命令前先核对）：

- `triage_engine.py`（及脚本 A）用 `--agent` / `--out-dir`；`three_way_final.py`、`analyze.py` 和脚本 B 用 `--data-root`；`seal_formal.py` 用 `--data`（另有 `--output`）；`formal_report.py` 用 `--runs`（**不是** `--data-root`）和 `--wiretap-root`；`compare_formal.py` 用必填的 `--report`。
- `formal_efficiency.py` 的 `--markdown` 是**必填**；`formal_usage.py` 的 `--markdown` 是**可选**。`formal_efficiency.py` 的 `--usage` 默认值指向 `/data/kiana-evals/...`，离线复算必须显式传自己 `$workdir` 里的 `usage.json`。

产物落点与 Wiki 的关系（参见 [工程与运维](../10-engineering-operations.md)）：评测摘要 Markdown 默认可写到 git 忽略的 `target/kiana-eval-reports/`（也可通过 `--markdown` 改到 `$workdir` 等别处）；原生 JSON、用量与封存账本按 `--data-root`、`--output`、`--json` 参数落盘。这些全部是**可重建的本地产物**，不是受维护的 Wiki 页面——仓库 `.gitignore` 第 2 行 `/target` 和第 25 行 `/reports/` 会忽略它们。不要把临时评测输出写进 `docs/` 或 `docs/wiki/`。

## 7. 离线复算与防误读操作步骤

### 7.1 通用纪律

- 所有 Python 调用都带 `PYTHONDONTWRITEBYTECODE=1` 和 `-B`，保证仓库里 0 个新生成的 `.pyc`。独立脚本也可以用 `python3 -B -I`（隔离模式），但要注意 `-I` 下 `sys.path` 不含当前目录，脚本必须自己显式 `sys.path.insert` 仓库路径——脚本 A 的 `load_engine` 和脚本 B 的 `sys.path.insert` 都已经自己加了 `evals/tools`，实测 `-B -I` 可正常运行。
- 所有中间输出写到全新的临时工作目录：`workdir=$(mktemp -d /tmp/kiana-eval-offline-XXXXXX)`。这个位置既在 `<data-root>` 的源目录之外，也在 git 仓库之外（防止 `formal_report.py`/`analyze.py` 的路径重叠保护报错，也防止污染工作树）。
- 每次复算使用**全新的** `$workdir` 子目录，绝不往旧报告目录里复用 `--out-dir` 或 `--json` 路径（防陈旧文件陷阱，见 §7.4 的 `analyze.py` 跳过逻辑）。
- 只读复算绝不加 `--publish`，绝不运行任何 `harbor` 子命令；运行前确认没有设置会触发改动的参数。

### 7.2 `triage_engine.py`：用脚本 A 一条命令完成预检与运行

下面内嵌的脚本 A（`triage_guard.py`）先严格预检并在内存里试算，全部通过后才用 `subprocess.run` 调原 `triage_engine.py`，把预检与真实 CLI 合成**一条命令**，使用者没法跳过预检。

<!-- script: triage_guard.py -->
```python
#!/usr/bin/env python3
"""triage_engine.py 的离线预检与调用包装：先验输入，再调原 CLI，不在仓库内写文件。"""
import sys
sys.dont_write_bytecode = True

import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess

def overlaps(a: Path, b: Path) -> bool:
    return a == b or a in b.parents or b in a.parents

def load_engine(repo: Path):
    tools = (repo / "evals" / "tools").resolve()
    script = tools / "triage_engine.py"
    if not script.is_file():
        raise ValueError(f"仓库里找不到 {script}")
    if str(tools) not in sys.path:
        sys.path.insert(0, str(tools))
    spec = importlib.util.spec_from_file_location("triage_engine_guarded", script)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    return mod, script

def run() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, required=True, help="Kiana 仓库根目录")
    parser.add_argument("--agent", action="append", required=True, help="name=/path/to/harbor/jobs（可重复）")
    parser.add_argument("--primary", default="kiana", help="主评产品名（默认 kiana）")
    parser.add_argument("--k", type=int, default=3, help="pass^k 的 k（必须 >= 1）")
    parser.add_argument("--wiretap-root", type=Path, default=None, help="可选 wiretap 捕获根目录")
    parser.add_argument("--counterfactuals", type=Path, default=None, help="可选反事实 JSON 文件")
    parser.add_argument("--out-dir", type=Path, required=True, help="报告输出目录（不得与输入重叠）")
    parser.add_argument("--overwrite", action="store_true", help="允许覆盖 out-dir 里已有的 triage_report 文件")
    parser.add_argument("--precheck-only", action="store_true", help="只做预检与内存试算，不调用 CLI、不写文件")
    args = parser.parse_args()

    repo = args.repo.resolve()
    if args.k < 1:
        raise ValueError("--k 必须是 >= 1 的整数")

    agents: list[tuple[str, Path]] = []
    seen_names: set[str] = set()
    for spec in args.agent:
        if "=" not in spec:
            raise ValueError(f"--agent 必须是 name=path 格式：{spec!r}")
        name, path_s = spec.split("=", 1)
        if not name.strip() or name in seen_names:
            raise ValueError(f"--agent 名字为空或重复：{name!r}")
        seen_names.add(name)
        p = Path(path_s).resolve()
        if not p.is_dir():
            raise ValueError(f"--agent 目录不存在或不是目录：{p}")
        agents.append((name, p))
    if args.primary not in seen_names:
        raise ValueError(f"--primary={args.primary!r} 不在 --agent 列表里")

    wt_root = args.wiretap_root.resolve() if args.wiretap_root is not None else None
    if wt_root is not None and not wt_root.is_dir():
        raise ValueError(f"--wiretap-root 不是目录：{wt_root}")
    cf_path = args.counterfactuals.resolve() if args.counterfactuals is not None else None
    if cf_path is not None and not cf_path.is_file():
        raise ValueError(f"--counterfactuals 不是文件：{cf_path}")

    out_dir = args.out_dir.resolve()
    protected = [p for _, p in agents] + [repo / "evals"]
    if wt_root is not None:
        protected.append(wt_root)
    if cf_path is not None:
        protected.append(cf_path)
    for prot in protected:
        if overlaps(out_dir, prot.resolve()):
            raise ValueError(f"--out-dir 与输入或 evals 目录重叠：{out_dir} vs {prot}")
    if not args.overwrite:
        for fname in ("triage_report.json", "triage_report.md"):
            if os.path.lexists(out_dir / fname):
                raise ValueError(f"{out_dir / fname} 已存在；换新的 --out-dir 或显式加 --overwrite")

    cf = {}
    if cf_path is not None:
        cf = json.loads(cf_path.read_text(encoding="utf-8"))
        if not isinstance(cf, dict) or not all(isinstance(v, dict) for v in cf.values()):
            raise ValueError("--counterfactuals 顶层必须是对象，且每个题目的值也是对象")

    mod, script = load_engine(repo)
    outcomes: dict[str, list] = {}
    for name, d in agents:
        raw_files = sorted(d.rglob("result.json"))
        trial_dirs: dict[Path, str] = {}
        for rp in raw_files:
            data = json.loads(rp.read_text(encoding="utf-8"))  # 非 UTF-8 / 坏 JSON 在这里报错
            if not isinstance(data, dict) or "task_name" not in data:
                continue
            trial_dirs[rp.parent] = str(data.get("trial_name") or rp.parent.name)
            diag_path = rp.parent / "agent" / "diagnostics.json"
            if diag_path.is_file():
                diag = json.loads(diag_path.read_text(encoding="utf-8"))
                if not isinstance(diag, dict):
                    raise ValueError(f"{diag_path} 不是 JSON 对象")
        if wt_root is not None:
            checked_wt: set[Path] = set()
            for td, tname in sorted(trial_dirs.items(), key=lambda kv: str(kv[0])):
                for cand in (
                    wt_root / f"{name}__{td.parent.parent.name}" / "wiretap_summary.json",
                    wt_root / f"{name}__{tname}" / "wiretap_summary.json",
                    wt_root / tname / "wiretap_summary.json",
                ):
                    if cand in checked_wt or not cand.is_file():
                        continue
                    checked_wt.add(cand)
                    w = json.loads(cand.read_text(encoding="utf-8"))
                    if not isinstance(w, dict):
                        raise ValueError(f"{cand} 不是 JSON 对象")
        outs = mod.discover_trials(name, d, wt_root)
        valid = [o for o in outs if o.status in ("Passed", "AgentFailed")]
        if not outs or not valid:
            raise ValueError(f"agent {name}: 发现 {len(outs)} 条试次、有效 {len(valid)} 条；空目录或全是 InfraError/Invalid 不可比")
        outcomes[name] = outs
        print(f"预检: {name} result.json 文件 {len(raw_files)} 个，解析 {len(outs)} 条，有效 {len(valid)} 条", file=sys.stderr)

    p_tasks = {o.task_id for o in outcomes[args.primary] if o.status in ("Passed", "AgentFailed")}
    for name, outs in outcomes.items():
        if name == args.primary:
            continue
        r_tasks = {o.task_id for o in outs if o.status in ("Passed", "AgentFailed")}
        overlap_tasks = p_tasks & r_tasks
        if not overlap_tasks:
            raise ValueError(f"agent {name} 与 {args.primary} 没有共同有效题目，不可比")
        print(f"预检: {name} 与 {args.primary} 共同有效题目 {len(overlap_tasks)} 个", file=sys.stderr)

    report = mod.build_triage(outcomes, args.primary, args.k, cf)
    mod.render_markdown(report)
    json.dumps(report, ensure_ascii=False, allow_nan=False)
    dc = report["differential_counts"]
    if dc["kiana_only_regressions"] and not report["fix_priority_leaderboard"]:
        raise RuntimeError("内部不一致：回归数大于零但榜单为空")
    print(
        f"预检通过: 回归 {dc['kiana_only_regressions']}，榜单行数 {len(report['fix_priority_leaderboard'])}",
        file=sys.stderr,
    )
    if args.precheck_only:
        return 0

    cmd = [sys.executable, "-B", str(script)]
    for name, d in agents:
        cmd += ["--agent", f"{name}={d}"]
    cmd += ["--primary", args.primary, "--k", str(args.k), "--out-dir", str(out_dir)]
    if wt_root is not None:
        cmd += ["--wiretap-root", str(wt_root)]
    if cf_path is not None:
        cmd += ["--counterfactuals", str(cf_path)]
    proc = subprocess.run(cmd, cwd=str(repo), env={**os.environ, "PYTHONDONTWRITEBYTECODE": "1"})
    return proc.returncode

if __name__ == "__main__":
    try:
        sys.exit(run())
    except SystemExit:
        raise
    except Exception as exc:
        print(f"预检失败：{type(exc).__name__}: {exc}", file=sys.stderr)
        sys.exit(2)
```

把上面 `triage_guard.py` 代码块保存为 `$workdir/triage_guard.py`，或者在本页所在仓库根目录用下面命令直接从本页提取（同一条命令会同时把 §8 的 `verify_evidence.py` 也提取出来）：

```bash
workdir=$(mktemp -d /tmp/kiana-triage-work-XXXXXX)
PYTHONDONTWRITEBYTECODE=1 python3 -B - "$PWD/docs/wiki/reference/three-way-evaluation.md" "$workdir" <<'PY'
import re, sys
from pathlib import Path
text = Path(sys.argv[1]).read_text(encoding="utf-8")
out = Path(sys.argv[2])
for name in ("triage_guard.py", "verify_evidence.py"):
    m = re.search(r"<!-- script: " + re.escape(name) + r" -->\s*```python\n(.*?)\n```\n", text, re.S)
    assert m, name
    (out / name).write_text(m.group(1) + "\n", encoding="utf-8")
print("extracted to", out)
PY
```

提取后用下面的运行模板（行内 `<harbor-jobs-...>` 等尖括号写法只是路径占位说明，**运行前必须换成真实存在的目录绝对路径**）：

```bash
PYTHONDONTWRITEBYTECODE=1 python3 -B "$workdir/triage_guard.py" --repo "$PWD" --agent kiana=<harbor-jobs-kiana> --agent codex=<harbor-jobs-codex> --agent claude-code=<harbor-jobs-claude> --primary kiana --k 3 --out-dir "$workdir/triage-out"
```

- 可选参数：`--wiretap-root`（wiretap 摘要根目录）、`--counterfactuals`（CF JSON 文件路径，传了就必须真实存在）、`--precheck-only`（只做预检和内存试算，退出 0 且不创建 `--out-dir`、不写文件）、`--overwrite`（仅当确认覆盖的是自己的旧产物时使用；默认若 `out_dir` 下已有 `triage_report.json` 或 `triage_report.md` 会拒绝并退出 2）。
- 退出码：
  - `0`：预检通过且真实 CLI 子进程退出 0（或者 `--precheck-only` 时预检通过，不建目录不写文件）。
  - `2`：脚本 A 预检失败（stderr 打印 `预检失败：<异常类>: <原因>`，stdout 为空，**零文件写入且不创建 `out_dir`**），或 argparse 参数解析失败（stderr 打印 `usage:`）。
  - 其他退出码：真实 `triage_engine.py` 子进程的返回码原样透传。

防误读原理（也是读榜单前必须知道的四件事）：

1. **回归 > 0 时榜单非空有保证**：`kiana_only_regressions > 0` 要求存在一道题，至少一个参照在该题的有效通过率 `> 0`，而主评有效通过率 `p_rate` 严格小于参照最高通过率。这推出主评在该题至少有 1 个状态为 `AgentFailed` 的有效试次；非 `Passed` 试次经 `classify_kiana_trial` 分类时，即便 14 个正则/规则探针全未命中，也会加上兜底码 `U0_UNCLASSIFIED_VERIFIER_FAIL`，因此它必进 `mast_in_regressions`，`fix_priority_leaderboard` 至少有 1 行。脚本 A 在内存试算后仍显式断言这条不变量。
2. **样本数上限 10 与 5 的区别**：`triage_report.json` 每行 `sample_tasks` 是 `sorted(reg_tasks)[:10]`（最多 **10** 个），而 `triage_report.md` 表格「Sample Tasks」列只渲染 `row["sample_tasks"][:5]`（最多 **5** 个）。Markdown 表里少看到样本不是丢数据，JSON 里最多 10 个。榜单 Markdown 表格第一列是 `priority_score`，第二列才是反引号包住的 `code`。
3. **`Ref_PASS ∩ Kiana_FAIL` 的字面集合与代码判定不一致**：横幅和 `## 4. \`Ref_PASS ∩ Kiana_FAIL\` Detailed Task List` 标题写的是集合交集，但代码判定实际是「参照最高通过率 `> 0` 且主评 `p_rate < max(参照有效通过率)`」——Kiana 自己过了 1/3 也会被算进去，参照只过了 1/3 也会算进去。读报告时必须把它理解成「相对参照最高通过率更低的任务」，不要按字面交集理解。
4. **参照缺失的方向不对称**：参照没数据时 `ref_passers` 为空，回归会被算成 0；而 `wins`/`all_fail` 因 `.get(a)` 是 `None` 不等于 `0.0` 反而不被算作「双方都 0」。裸跑原 CLI 对此返回退出码 0 且空榜单。脚本 A 用「每个 agent 至少 1 条有效试次 + 与主评有非空共同有效题目」直接把这种误导性空比较拦下（退出码 2）。

### 7.3 `formal_report.py` / `seal_formal.py` / `compare_formal.py` 只读模板

以下命令都在仓库根目录执行，输出统一写进全新的 `$workdir`（运行前把 `<data-root>` 换成真实原生数据根路径）：

```bash
PYTHONDONTWRITEBYTECODE=1 python3 -B evals/tools/formal_report.py --runs <data-root>/runs --wiretap-root <data-root>/wiretap/isolated-actors-dec01 --second-public evo-dask-high-formal-dec01-a --json "$workdir/formal.json" --markdown "$workdir/formal.md"
```

- **省略 `--second-public` 的陷阱**：省略时 `reserved=False`，第 5 个公开工程槽（Dask 侧未绑定席位）会变成 18 行 `status="unbound"`、`task='public-engineering-slot-2'`、`intended_task=DASK`、`trial_id=None`，并且**正常退出 0**。只有**显式传了不被接受的** `--second-public` 才抛 `ValueError` 退出 1。所以退出 0 不代表 900 席全部绑定了真实试次，必须看报告里 `total.unbound`。
- **报告文件 SHA-256 每次都会变**：`formal_report.py` 的报告 JSON 带 `read_started_utc` / `read_finished_utc` 时间戳，每次运行字节都不同，因此报告文件的 SHA-256 每次都变，不能拿它当稳定账本哈希。稳定哈希要用封存后的 `formal-900-sealed/ledger.json`（由 `seal_formal.py` 用规范 JSON `encode` 编码）。现算 `formal.json` 与封存 `ledger.json` 的输入格式完全相同（都是 `compare_formal.py` 接受的含 `schema_version`/`total`/`trials` 的 JSON 对象），但字节不同。

```bash
PYTHONDONTWRITEBYTECODE=1 python3 -B evals/tools/seal_formal.py --data <data-root>
```

- **绝不加 `--publish`**：不加 `--publish` 时它只读源并核对已有封存（走 `verify`），**不写任何文件**（连 `destination.parent.mkdir` 都在 `--publish` 分支里才执行）。返回 `status:"sealed"` 或 `status:"ready_for_verification"` 时退出 0；`status:"pending"` 退出 3；设计或封存核验异常未捕获 traceback 退出 1。

`compare_formal.py` 只接受 `--report`（必填，指向输入 JSON 文件）+ `--json`、`--markdown`（两个必填输出路径）和可选 `--bootstrap-draws`（默认 `5000`）、`--seed`（默认 `20261201`），**没有** `--ledger` 或 `--sealed` 参数。它的 `main()` 把 `--report` 读出的**输入文件原始字节**做 SHA-256 记进 `report["source"]["sha256"]`（同时记下 `source.path`）。所以给脚本 B 做 `--paired` 交叉核对时，必须让 `--report` 直接指向封存账本 `ledger.json`，而不是现算的 `$workdir/formal.json`：

```bash
# paired.json 必须与封存账本字节哈希一致：--report 传封存 ledger.json
PYTHONDONTWRITEBYTECODE=1 python3 -B evals/tools/compare_formal.py --report <data-root>/reports/formal-900-sealed/ledger.json --json "$workdir/paired.json" --markdown "$workdir/paired.md"
```

若还要单独生成一份现算报告上的配对比较供对照阅读（**这份不能传给脚本 B 的 `--paired`**），另外换一组输出文件名：

```bash
# 可选：现算报告视角的配对视图（source.sha256 等于现算 formal.json 的哈希，不是封存账本哈希）
PYTHONDONTWRITEBYTECODE=1 python3 -B evals/tools/compare_formal.py --report "$workdir/formal.json" --json "$workdir/paired-formal.json" --markdown "$workdir/paired-formal.md"
```

- **大陷阱（18-unbound 照样出数）**：`compare` 只校验 schema/轨道/模型/产品/任务重复轮次结构，不拒绝 `trial_id=None` 和 `status='unbound'`。所以含 18 个 `unbound` 的输入照样退出 0、打印 `8 strata, 2 switching contrasts`，并给出浮点 `mean_difference` 和区间，同时 `source.sha256` 也确实是那份不完整报告的真实字节哈希！因此任何 `compare_formal.py` 结果都必须再喂给脚本 B 过门禁，**不能单独摘它的数字下结论**：`--paired` 会同时核 `source.sha256` 等于封存 `ledger.json` 字节哈希和 `all_products` 重算一致（因此若 `ledger.json` 含 `unbound`，脚本 B 会在更早的账本门禁以 `primary_unbound_present` 拒绝；`unbound` 输入生成的 `paired.json` 即使对应未封存报告也过不了 `paired_source_sha_mismatch`）。现算 `$workdir/formal.json` 请用 `--formal` 单独传给脚本 B 做逐 `trial_id` 七元组核对（见 §8）。

### 7.4 `three_way_final.py` / `analyze.py` / `formal_usage.py` / `formal_efficiency.py` 模板与黑名单边界

只读核对三方发布包（**不加 `--publish`**）：

```bash
PYTHONDONTWRITEBYTECODE=1 python3 -B evals/tools/three_way_final.py --data-root <data-root>
```

- 源不齐时只返回 `pending`（退出 3）；源齐备、目标 `three-way-final-1260` 不存在且不加 `--publish` 时返回 `ready`（退出 0，不写文件）。
- 目标已存在且源齐备时，**即使不加 `--publish`** 也会执行只读 `verify_package` 比对 12 个文件名和每个文件的字节：一致就返回 `status:"published"`（退出 0）——这里的状态字符串就是 `"published"`，**不存在 `"verified"` 这个状态字符串**。

Work 离线分析 `analyze.py`：

```bash
PYTHONDONTWRITEBYTECODE=1 python3 -B evals/suites/engineering/heldout/ablation/analyze.py --data-root <data-root> --json "$workdir/work.json" --markdown "$workdir/work.md"
```

- **必须用全新 `$workdir`**：当 `claimed==0 and terminal_receipts==0` 时它退出 0 且**不写任何文件**，上一次运行留下的旧 `--json` 会原样留在磁盘上骗人。采信输出前务必检查输出文件修改时间（mtime）和内容。

用量与效率（注意 `formal_usage.py` 吃的是账本或报告 JSON，`formal_efficiency.py` 的 `--markdown` 必填）：

```bash
PYTHONDONTWRITEBYTECODE=1 python3 -B evals/tools/formal_usage.py --report <data-root>/reports/formal-900-sealed/ledger.json --wiretap-root <data-root>/wiretap/isolated-actors-dec01 --tariff evals/adapters/harbor/gateway_models.json --json "$workdir/usage.json" --markdown "$workdir/usage.md"
PYTHONDONTWRITEBYTECODE=1 python3 -B evals/tools/formal_efficiency.py --report <data-root>/reports/formal-900-sealed/ledger.json --usage "$workdir/usage.json" --json "$workdir/eff.json" --markdown "$workdir/eff.md"
```

- `--tariff` 默认值就是 `evals/adapters/harbor/gateway_models.json`（在 git 仓库内）。但正式封存重算时，若当前工作树的价表与冻结时不一致，应该用发布包里冻结的 `tariff.json`（见 §11 还原步骤）。
- `formal_efficiency.py` 的 `--usage` 默认值指向 `/data/kiana-evals/reports/formal-900-usage.json`，**必须显式传** `$workdir/usage.json`；且 `usage.json` 记录的 `source_report_sha256` 必须与本次 `--report` 文件字节哈希一致，否则退出码 2。若 `--report` 换成 `formal_report.py` 现算的 `$workdir/formal.json`（其哈希随时间戳变化），两条命令的 `--report` 也要用同一个文件。

`evals/tools/run_differential_harbor.py`：它是**付费编排器**（本任务禁止运行其非 dry-run 形式）。本页只给 `--help` 参数模板和原理说明：非 dry-run 会调 Harbor 起容器跑付费模型；`--dry-run` 只打印 `[dry-run:<product>] ...` 命令不调用模型，但**也会在 `<data-root>/runs/<run_id>` 下建 `jobs`、`wiretap`、`triage` 目录**——若未来确需演示 `--dry-run`，必须显式传一个专用的临时 `--data-root`（例如 `$(mktemp -d /tmp/kiana-dryrun-XXXXXX)`），绝不能指向真实数据根。本次整理不重跑任何 `harbor` 命令，也不跑 `run_differential_harbor.py`。

### 7.5 预期输出、退出码与零写入确认

`three_way_final.py`（不加 `--publish`，所有结果 JSON 都打印在 **stdout**）：

- 源齐备、目标不存在、未加 `--publish`：退出码 `0`，stdout 为格式化打印的 JSON，键值同 `{"status": "ready", "primary_trials": 900, "ablation_trials": 360}`。这条命令是只读的就绪检查：目标目录 `<data-root>/reports/three-way-final-1260` 还不存在、本次未加 `--publish` 没有写入文件。
- 源未齐（主封存 `seal.json` 不存在且目标目录也不存在）：退出码 `3`，stdout JSON 同 `{"status": "pending", "awaiting": "formal-900-sealed/seal.json"}`。
- 主封存已在、但 Work 回执不足 360：退出码 `3`，stdout JSON 形如 `{"status": "pending", "awaiting": "registered_work_receipts", "primary_seal_present": true, "ablation_receipts_present": N, "ablation_trials": 360}`（其中 `ablation_receipts_present` 字段记录当前实收整数 N）。
- 目标 `three-way-final-1260` 已存在且逐字节核对一致（无论是否加 `--publish`）：退出码 `0`，stdout JSON 含 `"status": "published"`、`primary_trials: 900`、`ablation_trials: 360`、`schema`、`report`、`report_sha256`、`seal_sha256`。不加 `--publish` 时这里只跑了 `verify_package` 只读逐字节核对，状态名沿用 `"published"`，不是新发布。
- `status: "invalid"`：退出码 `2`，stdout JSON 为 `{"status": "invalid", "reason": "..."}`（`main` 捕获 `(OSError, ValueError, RuntimeError, KeyError, TypeError)` 后把结果打印到 **stdout** 并返回 2；因此脚本报 invalid 时要去 stdout 看 JSON，不在 stderr）。常见 `reason` 见 §13。

`seal_formal.py`（不加 `--publish`，零写入）：

- 已封存且 `verify` 通过：stdout JSON 含 `"status": "sealed"`，退出码 `0`。
- 源无未决项、公开矩阵齐备、目标未建但未加 `--publish`：stdout JSON 为 `status: "ready_for_verification"`，含 `unresolved: 0` 与 `reviewed_exclusions`（数量），退出码 `0`，不写任何文件。
- `status: "pending"` 两种形态（均退出码 `3`，不写文件）：(a) 有未终结行：`status='pending'`、`unresolved`（大于 0 的整数）、`reviewed_exclusions`（数量）、`groups`（形如 `[{track, state, count}, ...]` 的分组列表）；(b) 无未终结行但还在等公开矩阵：`status='pending'`、`unresolved: 0`、`awaiting_final_public_matrix`（列表）。

`analyze.py` 跳过写入：

- 当 `claimed==0 and terminal_receipts==0` 时，stdout 打印固定一行 `360 planned, no verified dispatch; report publication skipped`，退出码 **0**，不写文件、也不清除已有的旧 `--json`/`--markdown` 文件。

`formal_report.py` 的 `total` 汇总字段：

- 含 `planned, terminal, passed, timeout, stale, overdue, missing, unbound, by_status, actual_cost_usd, known_cost_usd, known_cost_cells`。
- `unbound` 表示席位身份未绑定到真实试次；`actual_cost_usd` 只有全部席位都有实付金额时才给合计（否则为 `null`），`known_cost_usd` 与 `known_cost_cells` 表示已录到实付金额的子集合计和席数。

## 8. 可追溯出数脚本 `verify_evidence.py` 与页面回填纪律

下面内嵌脚本 B（`verify_evidence.py`）用于离线核验 900 封存账本与 360 Work 结果并在核验通过时出数：

<!-- script: verify_evidence.py -->
```python
#!/usr/bin/env python3
"""900 封存账本与 360 Work 分析的离线证据核验与出数脚本（核验不过只给不可比结论，退出码 3）。"""
import sys
sys.dont_write_bytecode = True

import argparse
from collections import Counter
import hashlib
import importlib.util
import json
from pathlib import Path

class GateError(Exception):
    pass

def need(ok: bool, reason: str) -> None:
    if not ok:
        raise GateError(reason)

def sha256(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()

def load_module(name: str, path: Path, extra_sys_path: list[Path]):
    for p in extra_sys_path:
        if str(p) not in sys.path:
            sys.path.insert(0, str(p))
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod

def read_hashed_ref(ref, base: Path | None = None) -> tuple[bytes, Path]:
    need(isinstance(ref, dict), "invalid_source_ref")
    path_s, want = ref.get("path"), ref.get("sha256")
    need(isinstance(path_s, str) and path_s, "invalid_source_ref")
    need(isinstance(want, str) and len(want) == 64, "invalid_source_ref")
    p = Path(path_s)
    if base is not None and not p.is_absolute():
        p = base / p
    need(p.is_file() and not p.is_symlink(), "source_missing_or_linked")
    raw = p.read_bytes()
    need(sha256(raw) == want, "source_digest_mismatch")
    return raw, p.resolve()

def load_sealed_primary(data_root: Path):
    folder = data_root / "reports" / "formal-900-sealed"
    seal_path = folder / "seal.json"
    need(folder.is_dir() and not folder.is_symlink(), "primary_seal_missing")
    need(seal_path.is_file() and not seal_path.is_symlink(), "primary_seal_missing")
    seal_raw = seal_path.read_bytes()
    seal = json.loads(seal_raw.decode("utf-8"))
    need(isinstance(seal, dict) and seal.get("schema") == 1 and seal.get("status") == "sealed", "primary_seal_not_sealed")
    ledger_raw, ledger_path = read_hashed_ref(seal.get("ledger"), folder)
    return seal, seal_raw, ledger_raw, ledger_path

def check_primary_ledger(ledger, formal_report, compare_formal) -> None:
    need(isinstance(ledger, dict), "primary_ledger_invalid")
    rows = ledger.get("trials")
    total = ledger.get("total")
    need(isinstance(rows, list) and len(rows) == 900 and isinstance(total, dict), "primary_cells_not_complete")
    need(total.get("planned") == 900, "primary_cells_not_complete")
    need(all(isinstance(r, dict) for r in rows), "primary_ledger_invalid")
    ids = [r.get("trial_id") for r in rows]
    need(all(isinstance(i, str) and i for i in ids) and len(set(ids)) == 900, "primary_trial_ids_incomplete")
    statuses = Counter(r.get("status") for r in rows)
    need(statuses.get("unbound", 0) == 0, "primary_unbound_present")
    try:
        compare_formal.validate(ledger)
    except Exception:
        raise GateError("primary_design_invalid")
    s = formal_report.summarize(rows)
    need(total.get("by_status") == s["by_status"] and total.get("passed") == s["passed"] and total.get("unbound") == s["unbound"], "primary_totals_inconsistent")

def fmt_effect_pair(pr: dict) -> str:
    ci = pr.get("paired_bootstrap_95")
    if pr.get("complete_tasks") == pr.get("planned_tasks") and ci is not None:
        md = pr["mean_difference"]
        return f"完整题 {pr['complete_tasks']}/{pr['planned_tasks']}；差值 {100*md:+.1f} 个百分点，95% 区间 [{100*ci[0]:+.1f}, {100*ci[1]:+.1f}]"
    return f"完整题 {pr.get('complete_tasks')}/{pr.get('planned_tasks')}；区间未知，不给差值结论"

def check_work(work, data_root: Path, repo: Path):
    abl_dir = (repo / "evals/suites/engineering/heldout/ablation").resolve()
    tools_dir = (repo / "evals/tools").resolve()
    an = load_module("work_ablation_analyze_guarded", abl_dir / "analyze.py", [tools_dir, abl_dir])
    import formal_report
    import compare_formal

    need(isinstance(work, dict), "work_analysis_not_object")
    seal, seal_raw, ledger_raw, ledger_path = load_sealed_primary(data_root)
    ledger = json.loads(ledger_raw.decode("utf-8"))
    check_primary_ledger(ledger, formal_report, compare_formal)

    reg_raw, _ = read_hashed_ref(work.get("registration"))
    need(sha256(reg_raw) == an.PIN, "work_registration_pin_mismatch")
    reg = json.loads(reg_raw.decode("utf-8"))
    reg_cells = reg["ledger"]["trials"]
    need(isinstance(reg_cells, list) and len(reg_cells) == 360, "work_registration_cells_invalid")
    reg_by_id = {c["trial_id"]: c for c in reg_cells}

    rows = work.get("trials")
    need(isinstance(rows, list) and len(rows) == 360 and all(isinstance(r, dict) for r in rows), "work_rows_not_360")
    ids = [r.get("trial_id") for r in rows]
    need(all(isinstance(i, str) and i for i in ids) and len(set(ids)) == 360, "work_ids_not_unique")
    primary_ids = {r["trial_id"] for r in ledger["trials"]}
    need(set(ids) == set(reg_by_id) and not (set(ids) & primary_ids), "work_ids_differ_from_registration")

    refs = [work["registration"]]
    for r in rows:
        need(an.same_cell(r, reg_by_id[r["trial_id"]]), "work_cell_identity_mismatch")
        need(r.get("claimed") is True, "work_row_not_claimed")
        need(isinstance(r.get("issues"), list) and not r["issues"], "work_row_has_issues")
        srcs = r.get("sources")
        need(isinstance(srcs, dict) and {"dispatch", "receipt", "observation"} <= set(srcs.keys()), "work_row_sources_incomplete")
        refs.extend(srcs.values())
        for k in an.ENDPOINTS:
            need(r.get(k) is None or type(r.get(k)) is bool, "work_endpoint_type_invalid")
        tok = r.get("complete_generation_tokens")
        need(tok is None or (type(tok) is int and tok >= 0), "work_token_type_invalid")
    need(Counter(r["track"] for r in rows) == {"switch": 288, "engineering": 72}, "work_track_counts_mismatch")

    need(work.get("planned") == 360 and work.get("claimed") == 360 and work.get("terminal_receipts") == 360, "work_top_counts_mismatch")
    need(sum(1 for r in rows if r.get("claimed") is True) == 360, "work_claimed_count_mismatch")
    need(sum(1 for r in rows if "receipt" in r["sources"]) == 360, "work_receipt_count_mismatch")

    proto = work.get("execution_protocol")
    need(isinstance(proto, dict), "work_protocol_missing")
    proto_raw, _ = read_hashed_ref(proto.get("ref"))
    refs.append(proto["ref"])
    refs.append(proto.get("sealed_primary"))
    sp = proto.get("sealed_primary")
    need(isinstance(sp, dict) and sp.get("sha256") == sha256(ledger_raw), "work_protocol_primary_ledger_mismatch")
    need(isinstance(sp.get("path"), str) and Path(sp["path"]).resolve() == ledger_path, "work_protocol_primary_path_mismatch")
    need(proto.get("primary_seal_sha256") == sha256(seal_raw), "work_protocol_seal_mismatch")

    frozen = json.loads(proto_raw.decode("utf-8"))
    need(isinstance(frozen, dict) and frozen.get("registration_sha256") == an.PIN, "work_frozen_protocol_pin_mismatch")
    fp = frozen.get("primary")
    need(isinstance(fp, dict), "work_frozen_protocol_pin_mismatch")
    need(fp.get("seal_sha256") == sha256(seal_raw) and fp.get("ledger_sha256") == sha256(ledger_raw), "work_frozen_primary_hash_mismatch")
    need(isinstance(fp.get("ledger_path"), str) and Path(fp["ledger_path"]).resolve() == ledger_path and fp.get("cells") == 900, "work_frozen_primary_hash_mismatch")

    seen: dict[Path, str] = {}
    for ref in refs:
        if not isinstance(ref, dict) or not isinstance(ref.get("path"), str):
            raise GateError("invalid_source_ref")
        p = Path(ref["path"])
        if p in seen:
            need(seen[p] == ref.get("sha256"), "source_digest_mismatch")
            continue
        raw, _ = read_hashed_ref(ref)
        seen[p] = sha256(raw)

    comparisons = an.effects(rows, reg, draws=5000, seed=20261201)
    return work, rows, comparisons, len(seen)

def run() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path("."), help="Kiana 仓库根目录（默认当前目录）")
    parser.add_argument("--data-root", type=Path, required=True, help="原生评测数据根目录（含 reports/formal-900-sealed）")
    parser.add_argument("--formal", type=Path, default=None, help="可选：待核对的 formal_report.py 输出 JSON")
    parser.add_argument("--paired", type=Path, default=None, help="可选：待核对的 primary-paired.json 或 compare_formal 输出")
    parser.add_argument("--work", type=Path, default=None, help="可选：待核对的 analyze.py 输出 JSON 或发布包内 work-analysis.json")
    parser.add_argument("--only", choices=("all", "primary", "work"), default="all")
    parser.add_argument("--draws", type=int, default=5000)
    parser.add_argument("--seed", type=int, default=20261201)
    args = parser.parse_args()
    if args.draws < 2:
        parser.error("--draws must be at least 2")

    repo = args.repo.resolve()
    data_root = args.data_root.resolve()
    tools_dir = repo / "evals" / "tools"
    sys.path.insert(0, str(tools_dir))
    import formal_report
    import compare_formal

    rc = 0
    if args.only in ("all", "primary"):
        try:
            seal, seal_raw, ledger_raw, ledger_path = load_sealed_primary(data_root)
            ledger = json.loads(ledger_raw.decode("utf-8"))
            check_primary_ledger(ledger, formal_report, compare_formal)
            if args.formal is not None:
                cand = json.loads(args.formal.read_bytes().decode("utf-8"))
                need(isinstance(cand, dict) and isinstance(cand.get("trials"), list) and len(cand["trials"]) == 900, "formal_candidate_incomplete")
                crows = cand["trials"]
                cids = [r.get("trial_id") for r in crows if isinstance(r, dict)]
                need(len(cids) == 900 and all(isinstance(i, str) and i for i in cids) and len(set(cids)) == 900, "formal_candidate_incomplete")
                need(all(r.get("status") != "unbound" for r in crows), "formal_candidate_has_unbound")
                try:
                    compare_formal.validate(cand)
                except Exception:
                    raise GateError("formal_candidate_design_invalid")
                keys = ("track", "task", "model", "condition", "product", "repeat", "status")
                cmap = {r["trial_id"]: tuple(r.get(k) for k in keys) for r in crows}
                smap = {r["trial_id"]: tuple(r.get(k) for k in keys) for r in ledger["trials"]}
                need(cmap == smap, "formal_candidate_differs_from_seal")

            paired = compare_formal.compare(ledger, draws=args.draws, seed=args.seed)
            if args.paired is not None:
                cp = json.loads(args.paired.read_bytes().decode("utf-8"))
                need(isinstance(cp, dict) and isinstance(cp.get("source"), dict), "paired_source_sha_mismatch")
                need(cp["source"].get("sha256") == sha256(ledger_raw), "paired_source_sha_mismatch")
                cap = cp.get("all_products")
                need(isinstance(cap, dict), "paired_numbers_mismatch")
                for p in formal_report.PRODUCTS:
                    got, want = cap.get(p) or {}, paired["all_products"][p]
                    need(all(got.get(k) == want[k] for k in ("passed", "planned", "terminal")), "paired_numbers_mismatch")

            print("PRIMARY: PRIMARY_900_VERIFIED")
            print(f"封存账本: {ledger_path} (sha256={sha256(ledger_raw)})")
            print(f"封存记录: {seal.get('sealed_at')}；bootstrap draws={args.draws}, seed={args.seed}")
            for p in formal_report.PRODUCTS:
                c = paired["all_products"][p]
                print(f"- {p}: 通过 {c['passed']}/{c['planned']}，通过率下界 {100*c['success_rate_lower_bound']:.1f}%，终态 {c['terminal']}/{c['planned']}")
            for st in paired["strata"]:
                cov = st["products"]
                line = ", ".join(f"{p} {cov[p]['passed']}/{cov[p]['planned']}" for p in formal_report.PRODUCTS)
                print(f"- 分层 {st['track']}/{st['model']}/{st['condition']}（通过/计划）: {line}")
                for pr in st["comparisons"]:
                    print(f"    {pr['left']} vs {pr['right']}: {fmt_effect_pair(pr)}")
            for pen in paired["switch_penalties"]:
                for pr in pen["comparisons"]:
                    print(f"- 切换惩罚 {pen['model']} {pr['left']} vs {pr['right']}（左侧 serial−switch 减右侧 serial−switch，正数表示左产品切换损失更大）: {fmt_effect_pair(pr)}")
        except Exception as exc:
            reason = exc.args[0] if isinstance(exc, GateError) and exc.args else "primary_input_unreadable"
            if not (isinstance(reason, str) and reason.isascii() and reason.replace("_", "").isalpha()):
                reason = "primary_input_unreadable"
            print("PRIMARY: 无完整结果，不可比，不给结论")
            print(f"reason: {reason}")
            rc = 3

    if args.only in ("all", "work"):
        try:
            if args.work is None:
                raise GateError("work_analysis_not_supplied")
            work_raw = args.work.read_bytes()
            work_doc = json.loads(work_raw.decode("utf-8"))
            _, rows, comparisons, n_files = check_work(work_doc, data_root, repo)
            print("WORK: WORK_360_VERIFIED（仅说明 360 席证据绑定与来源哈希核验通过）")
            print(f"来源文件去重核验: {n_files} 个文件 SHA-256 与引用一致（完整回执与评分重算另由 three_way_final.py 核验）")
            toks = [r["complete_generation_tokens"] for r in rows if type(r.get("complete_generation_tokens")) is int]
            print(f"生成请求 token 下界: {sum(toks)} tokens（覆盖 {len(toks)}/360 席，非全部 token 用量）")
            print("账户实付与总账单：未知（actual_billed_usd 不可得）；费用高低不给结论")
            for cp in comparisons:
                tag = f"{cp['endpoint']}/{cp['kind']}/{cp['track']}/{cp['model']}/{','.join(cp['conditions'])}" + (f"/{cp['arm']}" if cp.get("arm") else "")
                print(f"- {tag} {cp['left']} vs {cp['right']}: {fmt_effect_pair(cp)}")
        except Exception as exc:
            reason = exc.args[0] if isinstance(exc, GateError) and exc.args else "work_input_unreadable"
            if not (isinstance(reason, str) and reason.isascii() and reason.replace("_", "").isalpha()):
                reason = "work_input_unreadable"
            print("WORK: 无完整对照结果，不下‘更好还是更费’的结论")
            print(f"reason: {reason}")
            rc = 3
    return rc

if __name__ == "__main__":
    try:
        sys.exit(run())
    except SystemExit:
        raise
    except Exception as exc:
        print(f"参数或环境错误：{type(exc).__name__}", file=sys.stderr)
        sys.exit(2)
```

提取方法：直接运行 §7.2 那段只读提取命令，它会同时把 `triage_guard.py` 和 `verify_evidence.py` 写进同一个全新 `$workdir` 目录。

运行模板（把 `<data-root>`、`<path-to-...>` 换成真实路径）：

```bash
# 只核 900 封存账本
PYTHONDONTWRITEBYTECODE=1 python3 -B "$workdir/verify_evidence.py" --repo "$PWD" --data-root <data-root> --only primary

# 先做 paired 交叉核对：paired.json 必须按 §7.3 由封存 ledger.json 生成（source.sha256 == 封存 ledger 哈希）
# （也可以直接把下面命令里的 --paired 参数值换成 <data-root>/reports/three-way-final-1260/primary-paired.json，发布包该文件的 source 同样指向封存 ledger）
PYTHONDONTWRITEBYTECODE=1 python3 -B "$workdir/verify_evidence.py" --repo "$PWD" --data-root <data-root> --only primary --paired "$workdir/paired.json"

# 现算 formal.json 的行级单独核对（formal_report.py 输出带时间戳，字节哈希 != ledger.json，故不能混进 --paired）
PYTHONDONTWRITEBYTECODE=1 python3 -B "$workdir/verify_evidence.py" --repo "$PWD" --data-root <data-root> --only primary --formal "$workdir/formal.json"

# 需要同时核对两份候选时也可把两条选项放在同一次调用里（两者各自独立判据，互不要求 source.sha256 相同）
PYTHONDONTWRITEBYTECODE=1 python3 -B "$workdir/verify_evidence.py" --repo "$PWD" --data-root <data-root> --only primary --formal "$workdir/formal.json" --paired "$workdir/paired.json"

# 核 360 Work（--work 必须是含 trials 的 analyze.py 输出或发布包里的 work-analysis.json）
PYTHONDONTWRITEBYTECODE=1 python3 -B "$workdir/verify_evidence.py" --repo "$PWD" --data-root <data-root> --only work --work <path-to-work-analysis.json>
```

- `--only` 取值 `all`（默认，两部分都核）、`primary`、`work`。`--data-root` 必填，指向含 `reports/formal-900-sealed` 的原生根目录。
- `--draws` 默认 `5000`（小于 2 时 `parser.error` 退出码 2），`--seed` 默认 `20261201`。Work 部分内部调 `an.effects(rows, reg, draws=5000, seed=20261201)` 固定重算以保证与冻结登记一致。

**脚本 B 做了什么（核验清单）**：

- 900 部分：核 `seal.json` 的 `schema == 1` 与 `status == "sealed"`、非符号链接；核 `ledger.json` 字节 SHA-256 与 `seal.json` 记录一致；核 `unbound == 0`、恰好 900 行且 `trial_id` 为互不相同的非空字符串、`compare_formal.validate` 通过、`total` 与 `formal_report.summarize(rows)` 当场重算一致。
  - 为什么必须查 `unbound==0` 和重算一致性：实测把 18 个 `unbound` 席位的 `ledger.json` 交给 `compare_formal.py`，它照样退出 0、算出浮点 `mean_difference` 和区间，`source.sha256` 也和该文件一致——只信 `paired.source.sha256` 或 `compare_formal` 退出码会放过半成品。
  - `--formal` 交叉核对：候选报告与封存账本逐 `trial_id` 的 7 元组 `(track, task, model, condition, product, repeat, status)` 全表相等（**不核**候选文件的字节 SHA-256，所以现算的 `$workdir/formal.json` 时间戳不同不影响这项核对；它是 `formal_report.py` 现算报告的正确核对入口）。
  - `--paired` 交叉核对：既核 `cp["source"]["sha256"]` 等于封存 `ledger.json` 字节哈希，又核重算出的 `all_products` 各产品 `passed/planned/terminal` 与 `paired` 内数值一致。因此 `--paired` 的输入必须是用 `compare_formal.py --report <封存 ledger.json>` 生成的结果，或 `collect()` 里 `paired['source'] = ledger_ref` 写入的发布包 `primary-paired.json`；把 `--report "$workdir/formal.json"` 生成的 `paired.json` 传进来，会因 `source.sha256` 记的是 `formal.json` 的字节哈希而报 `paired_source_sha_mismatch`。
  - 逐配对区间门禁：只有 `complete_tasks == planned_tasks` 且 `paired_bootstrap_95 is not None` 时才打印差值和 `95% 区间 [...]`；否则只打印 `完整题 x/y；区间未知，不给差值结论`（这里的 `x/y` 是部分数据进度计数说明，不是结论区间，也不打方括号）。
- 360 Work 部分：
  - 用仓库里的 `evals/suites/engineering/heldout/ablation/registration.json` 并按 `an.PIN` 固定 SHA-256 核验登记文件本身；`--work` 里记录的 `registration` 文件哈希也要等于 `an.PIN`。
  - `an.same_cell` 逐字段（含字段类型）比对每一行与登记行；检查 `claimed` 严格为 `True`、`issues` 为空列表、`sources` 含 `dispatch`/`receipt`/`observation` 三类引用齐全。
  - 三个端点字段值必须是 `bool` 或 `None`；`complete_generation_tokens` 必须是非负 `int` 且显式排除 `bool`；轨道计数核对为 `switch` 288 + `engineering` 72 = 360；360 个 id 唯一、与登记 id 集合一致且不与主评 900 个 `trial_id` 相交。
  - 核对 `execution_protocol`（`execution-protocol.json`）与冻结文件里的 seal 哈希、`ledger.json` 哈希与路径、`registration_sha256`（等于 `an.PIN`）一致。
  - 所有引用的原始文件都在磁盘上**重新计算 SHA-256**：拒绝符号链接、拒绝缺失文件，拒绝同一路径对应两个不同摘要；`sources` 摘要与重算不符立即判失败。
  - 不信任 `work["comparisons"]` 里的现成数字，而是用核验后的 `rows` 调 `an.effects(rows, reg, draws=5000, seed=20261201)` 重算。token 只打印「生成请求 token 下界（覆盖 n/360 席，非全部 token 用量）」；费用恒打印「账户实付与总账单：未知（actual_billed_usd 不可得）；费用高低不给结论」。

**脚本 B 不替代什么**：

- 不替代 `seal_formal.py` / `primary_gate.py` 对每席原始回执、技术排除原件、父级公开矩阵的深度复核（所以 §7.3 同时给出了不加 `--publish` 的 `seal_formal.py` 模板）。
- 不替代 `three_way_final.py` 的 `check_registration` 与旁路流量计量重算。`analyze.py` 源文件哈希绑定脚本 B 已核，但完整评分、回执与抓包深度核验仍以 `three_way_final.py` 只读 `verify_package` 为准（脚本 B 成功输出行里也印了这句提示）。

**`pair` 的数学口径（源码 `compare_formal.py`）**：

- `did = len(conditions) == 2`（仅 `switch` 的 `serial` 与 `switch` 两条件为真；`swe` 和 `engineering` 为单条件）。
- 对每道题，统计「所有条件 × 左右两个产品的 `status` 都在 `DECIDED = {'passed','failed','timeout','product_error','budget_exhausted'}` 集合内」的重复轮次索引数，记为 `matched`；该题 `admissible = (matched == repeats)`（即双方所有条件的规定轮次全部可判才算完整题）。
- 单产品单条件下的题级效应：`effects[p] = wins[cond0][p] - (wins[cond1][p] if did else 0)`；左右产品差值 `diff = effects[left] - effects[right]`。
- `mean_difference = sum(deltas) / (n * repeats)`（其中 `n = complete_tasks`，范围 `[-1, 1]` 的比例，乘以 100 才是百分点；`n` 为 0 时 `mean_difference` 为 `None`）。`paired_bootstrap_95` 在 `complete_tasks < 2` 时为 `None`（不足两题没法做配对 bootstrap 区间）。
- 非 `did`（`swe`、`engineering`）：`task_wins_ties_losses` 按每题 `diff` 正负统计 `wins, ties, losses`。`did`（`switch`）：给出 `penalty_directions`（`larger_left, equal, larger_right`）。
- `switch_penalties` 的 `comparisons` 里 `cond0='serial'`、`cond1='switch'`，其 `effects` 是「串行通过数减交错通过数」（数值越高表示串行相对交错优势越大，即切换损失越小），`diff = effects[left] - effects[right]` 是「左产品串行减交错 − 右产品串行减交错」。所以**差值为正表示左产品的切换损失更大**（脚本 B 的打印标签已按此准确写明）。

**通过率下界与 `pass_at_1` 分母不同**：原生报告的 `success_rate_lower_bound = passed / planned`（分母 `planned = 900` 是计划总席位），不是剔除 `infra_error` 后的有效通过率；只要还有未终结或 `infra_error` 等席位，它只能叫「通过率下界」。而 `triage_engine.py` 的 `pass_at_1 = passed / valid_trials`（分母是剔除 `InfraError`/`Invalid` 后的有效试次数，见 §12）。两个指标分母不同，绝不可混用或互相换算比较。

**脚本 B 退出码约定**：

- `0`：所选部分全部通过核验并打印数字。
- `3`：核验不过。失败的那一节 **stdout 严格只有两行**——结论行（`PRIMARY: 无完整结果，不可比，不给结论` 或 `WORK: 无完整对照结果，不下‘更好还是更费’的结论`）加一行 `reason: <ascii_snake_case>`（其中 `<ascii_snake_case>` 指小写下划线原因码，如 `primary_seal_missing`，不打印任何数字、`%`、`[`、`]`）。`--only all` 时两节各自独立核验：一节失败不影响另一节正常打印数字，但只要任一节失败，进程总退出码就是 3。
- `2`：`--draws` 小于 2、缺 `--data-root`（argparse 在 stderr 打印 `usage:` 和错误说明），或顶层未预期的环境异常（stderr 打印 `参数或环境错误：<异常类>`）。

**Wiki 回填纪律**：以后只有脚本 B 在真实封存数据根目录上以退出码 0 跑过对应 `--only` 部分时，才能把对应数字填进本页 §1 或新增结果表，并且必须同时写明 `ledger.json`（或 Work 来源文件）的路径与内容 SHA-256、使用的 `--draws`/`--seed`、核验日期和脚本 B 的完整成功输出。未满足这一条件时，本页保留上述三条固定不可比文案。`--formal`/`--paired`/`--work` 只是交叉核对候选文件，绝不允许为了让候选文件过检去手工改它的数字。

## 9. 360 席 Kiana Work 消融与脚本核实

**当前结论**：无完整对照结果，不下‘更好还是更费’的结论。本机实测脚本 B `--only work` 退出码为 **3**，输出 `reason: work_analysis_not_supplied`（未传 `--work` 且本机无 `work-analysis.json`）；即便传了指向空数据目录的分析文件，也会因证据与协议核验不过而退出 3。本页不给出任何消融端点差值或费用高低结论。

`registration.json` 的时间与前置条件字段含义（容易误读，单独解释）：

- `registered_at = "2026-12-01T09:55:39.715027+00:00"`：Work 消融方案的登记时刻。
- `primary_partial_results_known: true`：指**登记这份 Work 消融方案时，主评 900 席已经跑出了一部分结果（登记时点已知部分主测结果）**，**不是** Work 自己的进度，也不是 Work 完成度。
- `start_after = "primary_900_reconciled_and_sealed"`：要求主评 900 席完成对账并封存之后，才开始执行 Work 消融。

### 9.1 三个实验臂与工具/环境配置（`arms.py`）

| 臂常量 | 取值 | 含义与席位规模 |
| --- | --- | --- |
| `PLAIN` | `"plain-no-delegation"` | 普通会话、禁委派：switch 144 席 + engineering 24 席 = 168 席 |
| `WORK` | `"work-no-delegation"` | Work 开、禁委派：switch 144 席 + engineering 24 席 = 168 席 |
| `DELEGATE` | `"work-delegation-available"` | Work 开、开放委派：仅 engineering 有，24 席（switch 0 席） |

（席位核算：`PLAIN` 与 `WORK` 平分 switch 288 席各 144 席，engineering 72 席由三臂平分各 24 席；三臂合计 168 + 168 + 24 = 360 席，总 switch 为 144 + 144 = 288 席。）

- 基础工具集：`BASE_TOOLS = ("read", "bash", "edit", "write", "grep", "find", "ls")`。
- 委派工具集：`DELEGATION_TOOLS = ("task", "task_send", "task_wait", "task_interrupt", "task_resume")`。
- 非委派臂 CLI 带 `--exclude-tools task` 排除委派入口。
- 环境变量：`KIANA_CONTINUITY_WORK`（按臂开启或关闭）、`KIANA_CONTINUITY_BACKGROUND="1"`、`KIANA_BACKGROUND_CONCURRENCY="8"`。
- compaction 配置：`reserveTokens: 16384, keepRecentTokens: 20000`；后台任务 `maxConcurrency: 8`。

### 9.2 席位分解与主评坐标复用

- **switch 288 席** = 12 个 `work-formal-*` 题 × 2 个条件（`serial` / `switch`）× 3 轮 × 2 个模型 × 2 个臂（`PLAIN` / `WORK`，两臂差别在是否 `--exclude-tools task` 等配置）。每个非委派臂在 switch 各 144 席。
- **engineering 72 席** = **4 个保留项目**（`click`、`diskcache`、`networkx`、`tinydb`，注意是 **4** 个不是主评的 6 个！）× 3 轮 × 2 个模型 × 3 个臂（`PLAIN` / `WORK` / `DELEGATE`），每臂 24 席。账本里 Work 的 `condition='delivery'`，在配对主评时映射为主评的 `condition='project'`（见 `analyze.py` 的 `protocol`：`paired["condition"] == (c["condition"] if c["track"]=="switch" else "project")`）。
- 合计 `288 + 72 = 360` 席，`registration.json` 的 `ledger.trials` 共 360 条记录，对应 **168 个不同的主评坐标**（`ledger.trials` 里共有 168 个互不相同的 `primary_trial_id`，已用只读脚本实测核实）。原因是多个消融臂复用同一个主评席位做配对：工程一个主评坐标对应 3 个消融臂（4 项目 × 3 轮 × 2 模型 = 24 个主评工程坐标 × 3 臂 = 72），切换一个主评坐标对应 2 个消融臂（12 题 × 2 条件 × 3 轮 × 2 模型 = 144 个主评切换坐标 × 2 臂 = 288；展开成臂行后 = 24×3 + 144×2 = 72 + 288 = 360 行）。

### 9.3 登记固定文件与哈希（`registration.json` 与 `an.PIN`）

- `evals/suites/engineering/heldout/ablation/registration.json` 的 SHA-256 固定为 `an.PIN = "85d89b170fe37901d6fde0352b41a3e7cd947d28ee7b64efffe9bd08bbda3384"`（本机实测文件字节 SHA-256 与该值相等）。
- `ledger.run_id = "kiana-work-ablation-v1"`；`result_root = "counterfactuals/kiana-work-ablation-v1"`（注意 `result_root` 在 `registration.json` **顶层**，`ledger` 下只有 `schema_version, run_id, trials`）。
- `actor_cli` 固定：`product="kiana"`、`expected_version="0.1.0"`、`expected_sha256="5831252c38bbb261a8b1a7160a6157f8ba3914d3a0a59da0ec51403754402290"`（与主评完全同一个 `0.1.0` 开发构建二进制）。
- `plan_inputs` 4 项精确相对路径与 SHA-256（相对 `<data-root>`）：

| `plan_inputs` 相对路径 | SHA-256 |
| --- | --- |
| `runs/work-switch-formal-high-dec01-a/trial_plan.json` | `eff41492e763c58f5c28cdf953d1abc2055ea12981f73cb425808481b56f3b30` |
| `runs/work-switch-formal-high-dec01-a/plan.json` | `0a56186a4eb795f2078d86566313faeab40a26061b59a44df8f8943495a343b6` |
| `datasets/work-switch-formal-20261201/manifest.json` | `2333b658d055d3df59d66e9aad4316db70c56753c34b59e1e54ea946646dabd1` |
| `runs/heldout-engineering-high-a/plan.json` | `e8a81796f0d0f8e8b6adda663316447895f4fadbdb47e6692f3e69b9cb87d588` |

- 冻结执行协议：`execute.py` 写出的 `execution-protocol.json` 里 `"primary"` 保存 `seal_formal.publish` 的返回值（含 `seal_sha256, ledger_sha256, ledger_path, sealed_at, cells=900, dispositions`），且 `registration_sha256` 等于 `an.PIN`。这些字段正是脚本 B 与 `analyze.py` 绑定主封存身份的锚点。

### 9.4 相关脚本与套件名字（已逐名在仓库核实存在与职责）

- **主切换轨道套件/运行名**：`work-switch`（主测运行目录 `work-switch-formal-high-dec01-a` 共 432 席，`datasets/work-switch-formal-20261201/` 下 12 个任务）。它给 Work 消融的 288 个切换席位提供父任务来源；`work-switch` 本身**不是** 360 Work 的独立 runner。
- **消融登记与分析脚本目录**：`evals/suites/engineering/heldout/ablation/` 下包含：
  - `registration.json`（冻结登记）、`register.py`（生成/冻结登记，属于付费编排链一环且要求父计划文件存在，本页不跑）、`arms.py`（臂配置）。
  - 付费执行链（本页**不跑**）：`execute.py`、`supervise.py`、`switch_runner.py`、`engineering_runner.py`。
  - 离线分析（已存在）：`analyze.py`（及其离线单测 `test_analyze.py`）。
- **`evals/tools/engineering_results.py`**：它的 `DIMENSIONS` 是 4 个保留项目的评分维度定义，被 `analyze.py` 的 `engineering_checks` 用来评那 72 个消融工程席位；但它自己的 `main`（`--report` 默认 `/data/kiana-evals/reports/formal-900-live.json`）汇总的是 **108 席主工程账本**。不要把 `engineering_results.py` 直接当成 360 Work 的汇总脚本。

### 9.5 三个终点、四种比较与费用口径

三个终点（`ENDPOINTS`）英文名与中文含义：

| 终点英文键 | 中文名 | 含义 |
| --- | --- | --- |
| `on_time_full` | 按时完整交付 | 在交付时限内完成且通过对应验收 |
| `artifact_full` | 独立终验工件完整交付 | 以独立终验检查工件完整通过为准 |
| `profile_reviewed_on_time_full` | 协议核验后按时完整交付 | 核验交付协议/配置身份无误后的按时完整交付 |

四种比较 `kind`（同时列出 `analyze.py` 中文标签和 `three_way_final.py` 报告里的中文写法，防止对不上名字）：

| 比较 `kind` | `analyze.py` 中文标签 | `three_way_final.py` 里的中文写法 |
| --- | --- | --- |
| `work_minus_plain` | `Work 禁委派 − 普通禁委派` | `Work 禁委派减普通禁委派` |
| `delegation_available_minus_disabled` | `Work 开放 − 禁委派` | `Work 开放委派减 Work 禁委派` |
| `serial_minus_switch` | `串行 − 交错` | `串行 − 交错`（切换臂内串行相对交错） |
| `switch_loss_work_minus_plain` | `切换损失之差（Work − 普通）` | `Work 与普通的切换损失之差` |

费用与 token 口径：`analyze.py` 输出里的 `actual_billed_usd` 为 `None`（账户实付不可得），费用结论恒为「账户实付与总账单：未知（actual_billed_usd 不可得）；费用高低不给结论」；`complete_generation_tokens` 只是已观察生成请求的 token 统计，缺失席使总量只是下界（`known_tokens_lower_bound` 字段记录覆盖范围）。因此 Work 的网关总估价上界与账户实付均未知，只要没有完整计量与冻结价表，就不给「更费还是更省」的结论。若某天真有完整封存与 Work 结果：只按脚本 B `--only work` 退出码 0 的输出回填；端点为 `None` 的席位在 `analyze.py` `pair` 里不计入 `complete_tasks`，与脚本 B 区间门禁一致——凡不完整配对一律写 `区间未知，不给差值结论`。

## 10. 历史日志与 Git 溯源（只作二手快照存档）

历史评测文档曾在 `docs/plans/logs/` 下被提交进 git、随后又被清理。它们现在只能从本地 git 对象库用 `git cat-file` 只读取出，属于**二手 Views**：可以核对它们当时写了什么，但不能据此声称本机有原始 Evidence。

### 10.1 Git 提交链（完整 40 位哈希）

1. **P1**：`276ea4ded5815659abec9dcb802a3f5c071f2b4d`（提交时间 `2026-12-09T16:28:55+08:00`）：最后一个同时保存 21 个 `docs/plans/logs/three-way-*.md`、`docs/plans/logs/2026-12-01-three-way-eval.md` 以及 `docs/plans/logs/evidence/three-way-native-binaries.json` 的提交。按方案给定的筛选条件（`path.endswith(".md") or path.endswith("evidence/three-way-native-binaries.json")`），在 P1 的 `docs/plans/logs/` 下 `git ls-tree -r` 实测筛出 **25** 个文件（不是早先估算的 22 个：21 个 `three-way-*.md` 加 `2026-12-01-three-way-eval.md` 是 22 个，另有同目录下的 `2026-12-01-eval-profiles.md`、`2026-12-01-swe-prefetch.md` 两份非 `three-way-` 前缀 `.md` 和 1 份 JSON，合计 25）。下文表格和行数均按实际筛选条件与 `COUNT = 25` 如实记录，不凑数字。
2. `275db44a1f2f1e6e321fc1d981768f31f9a9965f`（`2026-12-09T16:30:32+08:00`）：删除了那 21 个 `three-way-*.md`（实测 `COUNT` 中 21 个 basename 以 `three-way-` 开头的 `.md` 在这一步被删），同时移除了 `.gitignore` 里的 `/docs/plans/logs/three-way-*.md` 忽略规则。
3. **P2**：`88be8b385392d82e88a829389a4be386b8e9d6f4`（`2026-12-11T00:26:19+08:00`）：用 `git ls-tree -r` 实测此时 `docs/plans/logs/` 下共有 8 个条目——`.gitkeep`、3 个 `.md`（`2026-12-01-three-way-eval.md`、`2026-12-01-eval-profiles.md`、`2026-12-01-swe-prefetch.md`，即只剩 `2026-12-01-three-way-eval.md` 这一篇三方评测主文档，另两篇是评测配置与预取记录）以及 `evidence/` 下 4 个 JSON（含哈希未变的 `three-way-native-binaries.json`）。
4. `0c1eb522e07a9654ff8882dc042386fe2c8fa5b7`（`2026-12-18T22:16:09+08:00`）：删除了最后一篇三方评测主文档 `docs/plans/logs/2026-12-01-three-way-eval.md`。

当前工作树 `.gitignore`：第 2 行是 `/target`、第 25 行是 `/reports/`，**已经没有** `three-way-*.md` 忽略规则。这意味着今天如果有人在本地重新生成报告并放进 `docs/plans/logs/`，git **不会**自动忽略它（`git status` 会显示未跟踪文件）。所以不要把临时评测报告写进 `docs/`，请写到 `$workdir` 或 `target/kiana-eval-reports/`。

### 10.2 同一文件名在不同提交内容不同

以 `docs/plans/logs/2026-12-01-three-way-eval.md` 为例（均已用 `git cat-file` + `sha256` 实测）：

| 所在提交 / ref | git blob | 内容 SHA-256 | 行数 |
| --- | --- | --- | --- |
| `0c1eb522^`（即 `0c1eb522` 的父提交，解析为 `88be8b385392d82e88a829389a4be386b8e9d6f4`） | `d20f1e412cd8f768b86e6a3f7eb28dd42458a456` | `d765b1134779a6d46599503d1f6af367e8fc0c67ba63ee20d2ad191edf0dba66` | 254 |
| P1 `276ea4ded5815659abec9dcb802a3f5c071f2b4d` | `c4b245c53b4ac167ec0001bb0445963736868f78` | `767721894fa4f4d0103edac84059817b8398219a9537ed74d4a76c4031412234` | 252 |

差异原因：从 P1 到 `0c1eb522` 的父提交之间该文件又被编辑过（多出 2 行内容变动）。因此引用任何历史日志内容都必须写清**具体提交或 ref + git blob id + 内容 SHA-256**，只写文件名会指到不同文本。

### 10.3 P1（276ea4de）文件溯源表（脚本生成，共 25 行）

下面表格由只读 Python 脚本（`git ls-tree -r` + `git cat-file blob` + `hashlib.sha256`）在本机 git 对象库直接生成，未手抄哈希；全部数据离线可读、零付费：

| 文件路径（提交 276ea4de） | git blob | 内容 SHA-256 | 行数 |
| --- | --- | --- | --- |
| `docs/plans/logs/2026-12-01-eval-profiles.md` | `51ddd6301517e7dea11478db6f5524ee0b792170` | `1ba95ec2ced2d5547eb525633eae41fe2c0244714d8920909d485091850579f2` | 31 |
| `docs/plans/logs/2026-12-01-swe-prefetch.md` | `276888fca36e8923fbcf2d3311f6136eb504266e` | `c1e93298093bfdf85e4870b105bf11dc7178be8678a1077dd8c877c077b069fc` | 21 |
| `docs/plans/logs/2026-12-01-three-way-eval.md` | `c4b245c53b4ac167ec0001bb0445963736868f78` | `767721894fa4f4d0103edac84059817b8398219a9537ed74d4a76c4031412234` | 252 |
| `docs/plans/logs/evidence/three-way-native-binaries.json` | `70b8168365cb37aee7fbb3a71860c84b9cce00b1` | `8c298886c851f5949baa4733d7c7402868a9169b0e569d2dd63bf06dfd187fa8` | 13 |
| `docs/plans/logs/three-way-calibration-budget.md` | `ff205acce5c894bc61285345b82c7ebef3e2d713` | `6a99762d167c5945ddf3609af606aa46730dba36cf4dc1ada3b180d172057b68` | 67 |
| `docs/plans/logs/three-way-calibration-inference-review.md` | `1558f1798fc4d271d81fdc42d858bfb378f96f8a` | `5d504d7347402af441b8cf9cd204b01bb20cbea3c4bff7702a9ad4e0080f9a5c` | 20 |
| `docs/plans/logs/three-way-calibration-live.md` | `fe24578559c9f3df5207f8415aeb892e1f3f0ce4` | `c44329517af027e765a439bc7b30056decca1f128752117270fc0cf5c1543d0e` | 52 |
| `docs/plans/logs/three-way-campaign-usage.md` | `cdeaccf5a0b136cc2fc072324bde183aae311e2b` | `de306d570eb8ac22e34eb2f3aaaab0f14c8eeef0d08ec1c33f2807d25fa026e3` | 41 |
| `docs/plans/logs/three-way-effort-inference-review.md` | `fa9530f04f2e0b5e6d789e0a42d33bbcddf6f37c` | `dc95e294ef24e1a170cbee1ef72308487b2455540e80a4b731a50a8046475736` | 18 |
| `docs/plans/logs/three-way-engineering-delegation.md` | `e894bf192aeaaa474dfb68a34b00dd92f9eb7c9b` | `4117f4b022986ba1015b1c9ce153c3b1501aef9a01eee5f156bad9c06002b5d0` | 22 |
| `docs/plans/logs/three-way-engineering-final.md` | `4a086531d2d3936b5b7c422aad2a20cc4fb59f71` | `480fe8d22636f4e3549531f98f6084799454b64b3e5a58ae741bae1c09d651ee` | 41 |
| `docs/plans/logs/three-way-formal-live.md` | `817b42ccf20c05d21d26838ffbc2492758cfdaa2` | `474057b6e12d5d46e9ee91af39f10399711fab5322cd1d7f3202848ff679c857` | 67 |
| `docs/plans/logs/three-way-formal-usage.md` | `338f457879aa1d9894fc82f0c9ae597df7da55e8` | `ab2e008ced9ff240f8cc33eaef0cee61779cf971ac283d7b1e7effd46cee972b` | 140 |
| `docs/plans/logs/three-way-heldout-delivery-claims.md` | `b4731dfbca11c0ecb3f53c64c8b5d0d5d69fd7c0` | `c0db1dd1d6df629f73e17575e45a648f8ba93c877887034eb9b5d9c188cfd2e0` | 69 |
| `docs/plans/logs/three-way-inference-review.md` | `9a81c6c901bdfc711a3ce95fedaa4d27f2491046` | `deda51833a661def632e1323778c8fc58803456a00a4e91d02360ef0cf6bcf1d` | 40 |
| `docs/plans/logs/three-way-public-delivery-claims.md` | `9fd59219cd6be16bfb6ec17fb6b23faf5560ccf4` | `0760d4f61e7bd5052844eb707182bd4e16bc32050a2aec22bb0bdaa99cb40a9b` | 101 |
| `docs/plans/logs/three-way-public-delivery-evidence.md` | `aec33b4bec87c6ea8b73e1247215d9e02132a2ff` | `ab6aae60663b554809febf83bb97b0caab4d32476a2af16ab3cbfedb275f7bbd` | 34 |
| `docs/plans/logs/three-way-public-delivery-final.md` | `9320f2298fffe84a32555e60f4bac65203f46a1c` | `4cbdcb8abaf78586a457534413d287043bfe773213ecd7882d42646e59f9ac48` | 80 |
| `docs/plans/logs/three-way-pydantic-effort.md` | `c3de674395aab0a4cf2b201eeefc5b71dd86a0f3` | `00359739ad997331fb450ebd343eb350ac49fe0bf4eb8ce39e96687d9b167be8` | 40 |
| `docs/plans/logs/three-way-report-service.md` | `fd95ae0887f4b122cabfc839e393f274c9090d18` | `7257d00ce31ba8abd18ef419b81eb310cff4e31411df94dedbeef2761a4d2d8e` | 65 |
| `docs/plans/logs/three-way-summary.md` | `5863cb2624582befbc9ac2ea51de098dde0cff9c` | `a10b4db5d856f98d7055db46b2cc1c3d1568c79d742df10259a53fb24cf89bd8` | 67 |
| `docs/plans/logs/three-way-swe-results.md` | `a07c545d893a876c35daf72ea92cc2c8f618ce72` | `7d2bacf99cd334f396bfaaaa6b8f262698f89fb3b3004f424184620311766e2b` | 479 |
| `docs/plans/logs/three-way-work-families.md` | `119c4a1a3a34f0d609a11e4b1614219de5a26305` | `ba686087df3613246df3fec7b6e4931c7b1e3a67533fe3a6b8e8175caf3a2494` | 55 |
| `docs/plans/logs/three-way-work-final.md` | `ae360370012f614181ea6d22cf56280c62e57b67` | `2f671d20d0ab785e55c1fa5518d95894cf460dc41ac09dd6b5c3343a2f35ee43` | 31 |
| `docs/plans/logs/three-way-work-stages.md` | `b5a42588b5d8697c3a13b25f99de3d60500a9703` | `f8c62fbe88edcb9166d982b0d6089a3925ed3247758b68f833a1d90037146c07` | 86 |

### 10.4 历史二手快照自述（原始账本与回执不在本机，无法复核）

> **注意：以下全部数字摘自历史 Markdown（Views）的自我陈述，对应的原始 `ledger.json`、回执与配对 JSON 均不在本机，无法验证其真实性或重算区间。** 这些数字只用于说明当时报告怎么写、以及为什么现在不能引用它们当评测结论。

- **历史 `three-way-summary.md` 自述**（blob `5863cb2624582befbc9ac2ea51de098dde0cff9c`，快照时间戳 `2026-12-09T08:27:55` UTC / `+00:00`）：自述 900 计划 / 711 终态 / 189 待终结；已终结中 681 可判按时交付、523 按时通过、30 交付结果不可判；自述「有实付凭据的席位为 0/711」；仓库修复有 186 席暂缺回执；108 工程席已封存、432 切换席已封存；Kiana Work 消融「已有 0 个原始派发记录，0 个收到可核对身份的终态回执」（这里的 360 是 Work 登记席位，0 是当时 Work 派发进度）；文末自述正式账本 SHA-256 为 `3d1eaaa43fb5bd5dc8782a60f85cb378d995dedd8fdc5855879b4314ab13ce57`（对应 `/data/kiana-evals/reports/formal-900-live.json`，本机无该账本文件，无法验证此哈希，也无法确认它与今天重算的结果一致）。
  - 当前结论：缺原始结果，不可比，不下结论
- **历史 `three-way-work-final.md` 自述**（blob `ae360370012f614181ea6d22cf56280c62e57b67`）：自述「`432 个原生 CLI 试次均已收齐`」——注意这里的 **432** 是**主评切换轨道 432 席的原生 CLI 试次**，不是 360 席 Work 消融！这正是阅读时最容易混淆的地方。其列出的串行 vs 交错示例：DeepSeek 模型 Kiana `32/36` 对 `27/36`、差值 `+13.9`、区间 `[+5.6, +22.2]`；GLM 模型 Kiana `31/36` 对 `29/36`、差值 `+5.6`、区间 `[-11.1, +25.0]`。文中链接指向当时那台机器的 `/data/kiana-evals/reports/work-switch-formal-sealed-432.json`（本机不存在）。
  - 这两份自述的统计时点（cutoff）、覆盖子集和封存状态不同（`summary.md` 自述 900 里只有 711 终态且混含各轨道，`work-final.md` 专指已封存的 432 切换席），口径不同所以数字不必强行对齐；共同点是原始 Evidence 均不在本机。
  - 当前结论：缺原始结果，不可比，不下结论

### 10.5 `three_way_final.py` 的 `LOGS` 与 `SUPPLEMENTS`

- `LOGS = Path(__file__).resolve().parents[2] / 'target/kiana-eval-reports'`，即 `<repo>/target/kiana-eval-reports`（本机实测该目录不存在，见 §5）。
- `SUPPLEMENTS` 是 **9 项**「中文标签 → 文件名」字典，9 个文件名如下（均用行内反码写路径名，因为本机不存在对应文件，不能写成 Markdown 链接让检查器去找）：
  1. `2026-12-01-three-way-eval.md`
  2. `three-way-calibration-live.md`
  3. `three-way-effort-inference-review.md`
  4. `three-way-pydantic-effort.md`
  5. `three-way-work-families.md`
  6. `three-way-engineering-final.md`
  7. `three-way-heldout-delivery-claims.md`
  8. `three-way-public-delivery-final.md`
  9. `three-way-swe-results.md`
- `render` 只把这些条目渲染成 `report.md` 末尾的导航行 `- [标签](<LOGS/文件名>)`，**并不读取这些文件的内容当证据**。本机 `target/kiana-eval-reports` 不存在，所以这 9 个导航链接指向的目标文件在本机也都不存在；即便存在，它们也只是 Views。

## 11. `analysis-source.zip` 哈希闭包纪律

### 11.1 `analysis_bundle()` 做什么

`three_way_final.py` 的 `analysis_bundle()` 把离线复算需要的本地 Python 源码打成一个**确定性字节**的 `analysis-source.zip`：

- AST 扫描本地 `import` 闭包：搜索根目录元组为 `(evals/'tools', seal_formal.ABLATION, evals/'suites/swe-pro')`（其中 `seal_formal.ABLATION` 即 `evals/suites/engineering/heldout/ablation`），种子文件为 `[Path(__file__).resolve(), evals/'suites/engineering/swe-evo/verify.py']`（即 `three_way_final.py` 自身和 SWE-EVO 公开评分器）。对每个文件 AST 里的 `import` / `from ... import` 模块名，依次在 `(path.parent, *roots)` 里找对应 `.py` 文件并递归收入；`require` 校验每个收入文件是普通文件且非符号链接。
- 外部 `toml` 依赖处理：`try: import tomllib as toml`；如果运行 `analysis_bundle()` 的 Python 没有内置 `tomllib`（例如 Python 3.10），走 `except ImportError: import toml`，此时会把实际选中的那个 `toml` 包目录（`Path(toml.__file__).resolve().parent`）下的 `*.py` 以 zip 内路径 **`vendor/toml/<文件名>.py`** 收入，再尝试收 `package/'COPYRIGHT'`（若不存在则试 `/usr/share/doc/python3-toml/copyright`）存为 zip 内路径 **`vendor/toml/COPYRIGHT`**，并在 `sources.json` 的 `external_toml` 记录 `{"module": "toml", "version": ...}`（内置 `tomllib` 时 `module` 为 `"tomllib"`、`version` 为 `None`，且不打 `vendor/`）。
- zip 内还包含两个生成文件：
  - `sources.json`：含 `python=sys.version`（当前解释器版本完整字符串）、`external_toml`、`files`（zip 内源码文件路径 → 原始字节 SHA-256 的字典，键按字典序排序；不含 `sources.json`/`README.txt` 自身）。
  - `README.txt`：还原复算说明（英文原文写的是「restore the evals/ tree at the original checkout path, copy the **separate** `work-registration.json` to `evals/suites/engineering/heldout/ablation/registration.json` and `tariff.json` to `evals/adapters/harbor/gateway_models.json`」，这里的 **separate** 就是指这两个文件是发布目录里独立于 zip 的兄弟文件；此外还说明保持原始 `<data-root>` 路径可访问、Python 3.10 时把 `vendor/` 加到 `PYTHONPATH`、用 `sources.json` 记录的 Python 版本运行 `python3 -B evals/tools/three_way_final.py --data-root /data/kiana-evals` 做只读核验）。
- **zip 内不包含什么（实测核对）**：zip 内**只有**上述 AST `import` 闭包里的 `.py` 源码（路径形如 `evals/tools/...`）、必要时的 `vendor/`、`sources.json` 和 `README.txt`。**不包含** `work-registration.json` 和 `tariff.json`；也**不包含** `evals/suites/engineering/heldout/ablation/registration.json`、未被闭包 `import` 到的 `evals/suites/engineering/heldout/run_matrix.py`，以及整个 `evals/adapters/` 目录（所以解包后连 `evals/adapters/` 目录本身都不存在）。zip 内 `ablation/` 目录下只有 `analyze.py`、`arms.py`、`observation.py`、`primary_gate.py`、`register.py` 这 5 个 `.py` 文件（外加 `evals/suites/engineering/swe-evo/verify.py`）。
- **两个冻结 JSON 的真实出处（`collect()`，源码 L358–363）**：`collect()` 返回的 `artifacts` 字典把 `'analysis-source.zip': code_archive` 与 `'work-registration.json': registration_bytes`（`REGISTRATION.read_bytes()`，即冻结的 `evals/suites/engineering/heldout/ablation/registration.json`，受 `an.PIN` 钉死）、`'tariff.json': tariff_bytes`（`formal_usage.cost.DEFAULT_TARIFF.read_bytes()`，即 `<原源码树>/evals/adapters/harbor/gateway_models.json`）**作为同级的独立键值**放进发布目录 `reports/three-way-final-1260/`。`seal.json` 的 `files` 哈希表也把这 12 个文件名并列记录（`analysis-source.zip`、`work-registration.json`、`tariff.json` 等平级排列）。因此还原时：源码从 `analysis-source.zip` 解包得到；`work-registration.json` 和 `tariff.json` 必须从**发布目录**（`reports/three-way-final-1260/`，或其字节级副本）读取并复制，绝不在 `analysis-source.zip` 里找。
- **确定性与可变性的边界**：写 zip 时每个条目的 `date_time=(1980,1,1,0,0,0)`、`create_system=3`、`external_attr=0o100400 << 16`，压缩方式 `ZIP_DEFLATED` 且 `compresslevel=6`。因此**同一个 Python 版本 + 同一组闭包源文件**会产出字节完全相同的 zip；但只要换了 Python 版本（例如 3.10 换 3.12/3.13：`sources.json` 里的 `python` 字符串变了，且 `vendor/toml` 是否打入也随之改变）或者改动了闭包里任何一个 `.py` 文件，`analysis-source.zip` 的字节就会变。
- 注意函数返回值顺序：`analysis_bundle()` 源码里是 `return manifest, buffer.getvalue()`——**先返回 manifest dict，后返回 zip 字节**（若解包写成 `raw, m = t.analysis_bundle()` 会把 dict 当字节用而报 `TypeError: byte indices must be integers`）。正确写法是 `m, raw = t.analysis_bundle()`。

### 11.2 本机只读闭包自检（含正确解包顺序）

可在仓库根目录直接运行下面只读命令现场查看本机闭包（结果只打印到终端，不写仓库）：

```bash
PYTHONDONTWRITEBYTECODE=1 python3 -B -I - <<'PY'
import sys
from pathlib import Path
sys.path.insert(0, str(Path("evals/tools").resolve()))
import three_way_final as t
m, raw = t.analysis_bundle()  # analysis_bundle() 返回 (manifest dict, zip bytes)
print("python =", m["python"])
print("external_toml =", m["external_toml"])
print("n_files =", len(m["files"]), "zip_bytes =", len(raw))
for k in sorted(m["files"]):
    if any(k.endswith(s) for s in ("three_way_final.py", "triage_engine.py", "harbor_receipts.py", "wiretap_proxy.py", "formal_report.py", "compare_formal.py", "seal_formal.py")):
        print(k, m["files"][k])
PY
```

本机（Linux x86_64，uv 管理的 CPython `3.12.12`）实测结果：

- `m["python"]` 实测完整字符串为 `3.12.12 (main, Oct 31 2025, 23:02:31) [Clang 21.1.4 ]`（`sources.json` 里记录的就是这个字符串），`m["external_toml"]` 实测为 `{'module': 'tomllib', 'version': None}`（用内置 `tomllib`）。
- `len(m["files"])`（zip 内源码与哈希表 `files` 的文件条目数）在本机 Python 3.12.12 下实测为 **38**，zip 字节长度为 **192626** 字节，且不包含 `vendor/toml/`。规划者在 Python `3.10.12` + 第三方 `toml 0.10.2` 环境下观测到的 `len(m['files'])` 是 **44**（多出的条目正是 `vendor/toml/` 下那些 `.py` 与 `COPYRIGHT`）。**38 和 44 都是各自 Python 版本下的观测值，不是恒定常数**，不要拿 44 去断言所有机器都必须打出 44 个文件。
- 本机环境补充说明：系统默认 Python 3.10 和 uv Python 3.12 里都没有安装第三方 `toml` 包（`python3 -B -c "import toml"` 报 `ModuleNotFoundError: No module named 'toml'`）；本机跑 Python 3.12 走内置 `tomllib` 即可正常 import 与打包。
- 闭包成员关键对照（已按 `m["files"]` 键实测确认）：**包含** `three_way_final.py`、`harbor_receipts.py`、`formal_report.py`、`compare_formal.py`、`seal_formal.py`（以及 `analyze.py` 等）；**不包含** `triage_engine.py` 和 `wiretap_proxy.py`。所以只改 `triage_engine.py` 或 Wiki Markdown 不会改变 `analysis-source.zip`；改动闭包内任一 `.py` 就会改变它。抓流量的 `wiretap_proxy.py` 在闭包外，而解析回执的 `harbor_receipts.py` 在闭包内。

本机闭包内几个关键文件的 SHA-256（`m["files"]` 实测值，随源码改动而变）：

| 闭包内路径 | 内容 SHA-256 |
| --- | --- |
| `evals/tools/three_way_final.py` | `5fa6530a40f13422b28b5477a542fffe4404dcc92fdac8a938a8146e1b2fd95d` |
| `evals/tools/harbor_receipts.py` | `c47ad32ddd9f6047fee9ecf9faf26d9d6dc9d4fcaffc6707ab2030e7a2cbcd4f` |
| `evals/tools/formal_report.py` | `b45665f736b259beed595b462624b10b57ba0b540cfe8e46d625163b354bb0c5` |
| `evals/tools/compare_formal.py` | `c4bd5f5c144753e15fda05df3551e1521b22969cdc2ccef058e889e800134bd6` |
| `evals/tools/seal_formal.py` | `f1b23f557ee56bf0b889a6ad3f0a18906a45f7456f7fa15f76865c775c95f9e4` |
| `evals/suites/engineering/heldout/ablation/analyze.py` | `5b1b67402eb8f5814ac84bc27b5d6524b99670bacc8073b5c370c07ff68058a4` |

### 11.3 对既有发布包的影响

发布后，如果有人改动了源码闭包里的任何 `.py` 文件，或者换了一个 Python 版本再去跑 `three_way_final.py`（哪怕不加 `--publish`）：`collect()` 当场重算出的 `analysis-source.zip` 字节就会和 `three-way-final-1260` 目录里已发布的 `analysis-source.zip` 不同，`verify_package` 随即抛出 `existing publication conflicts with verified sources: analysis-source.zip`，命令在 stdout 输出 `status: "invalid"`、以退出码 **2** 结束。

**正确处理**：在匹配原发布所用 Python 版本（看已发布包里 `analysis-source.zip` 内 `sources.json` 记录的 `python` 字段）以及对应干净 git 提交源码的环境里做复算核验。**绝不是**删掉或覆盖已发布的目录来「让新复算结果对上」。

### 11.4 `README.txt` 还原复算步骤

下面统一用占位符（实际执行时替换成不带尖括号的绝对路径）：`<data-root>` 指原评测数据根（默认 `/data/kiana-evals`）；`<发布目录>` 指 `<data-root>/reports/three-way-final-1260`（固定 12 个文件；只读复制出它的字节级副本到别处供第 1、2 步读取也可以，但第 5 步 `verify_package` 核对的是 `<data-root>/reports/three-way-final-1260`，所以原路径上的 12 个文件绝不能移动或改动）；`<解包目录>` 指第 1 步新建的空目录绝对路径；`<原 checkout 路径>` 指当时运行发布流程的那个源码树根目录（即 `README.txt` 里的 `original checkout path`）。

1. **独立空目录解包 `analysis-source.zip`（只含源码闭包与清单）**：把 `<发布目录>/analysis-source.zip` 解包到一个全新的空目录 `<解包目录>`（按环境安全规则，解包出来的归档内容当不可信数据放在独立空目录；自己写的辅助脚本放另一个目录，运行 Python 时加 `-B` 以免写 `__pycache__` 污染源码目录）。解包后里面只有 `sources.json`、`README.txt`、闭包 `.py` 源码树（路径形如 `evals/tools/...`、`evals/suites/...`）以及必要时的 `vendor/`；**这里找不到 `work-registration.json` 和 `tariff.json`，连 `evals/adapters/` 目录都不存在**。
2. **从发布目录（不是 zip 内）复制冻结登记与价表到复算源码树**：`work-registration.json` 和 `tariff.json` 是 `collect()` 单独写在 `<发布目录>/` 下的同级产物，不在 `analysis-source.zip` 里。按 `README.txt` 从 `<发布目录>/` 复制到刚解包出的源码树（命令里的 `PUBDIR`、`UNPACKDIR` 先替换成真实绝对路径；若之后要把 `evals/` 移到 `<原 checkout 路径>`，先完成这一步再移动 `evals/`）：
   ```bash
   # 只往 UNPACKDIR 里复制，绝不写 PUBDIR；覆盖目标仅限 UNPACKDIR 下的复算副本
   PUBDIR="<发布目录>"
   UNPACKDIR="<解包目录>"
   cp -- "$PUBDIR/work-registration.json" "$UNPACKDIR/evals/suites/engineering/heldout/ablation/registration.json"
   mkdir -p "$UNPACKDIR/evals/adapters/harbor"
   cp -- "$PUBDIR/tariff.json" "$UNPACKDIR/evals/adapters/harbor/gateway_models.json"
   ```
   - 为什么先 `mkdir -p`：`gateway_models.json` 是 `.json` 数据文件，不在 AST `.py` import 闭包里，解包目录下没有 `evals/adapters/` 目录，不先建目录直接 `cp` 会报 `No such file or directory` 退出码 1；`registration.json` 的父目录 `evals/suites/engineering/heldout/ablation/` 因 `analyze.py` 等 `.py` 在闭包内已经存在。
   - 为什么必须从 `<发布目录>` 复制这两个文件覆盖：
     - `work-registration.json` → `evals/suites/engineering/heldout/ablation/registration.json`：`analyze.py` `build()` 的默认参数 `registration=register.HERE/"registration.json"`（`register.HERE = Path(__file__).resolve().parent`）读取的是**复算源码树**里这个路径，并把 `{"path": str(该路径), "sha256": ...}` 写进 `work['registration']`。zip 里本来没有这个文件，不放进去 `collect()` 一开始 `ablation.doc(REGISTRATION, ablation.PIN)` 就会因文件不存在报 `missing_or_unsafe_evidence`；放进 `<发布目录>/work-registration.json`（发布时就是 `REGISTRATION.read_bytes()`）后字节与冻结登记一致，且同样受 `ablation.PIN`（SHA-256）钉死。也可对照 `<发布目录>/seal.json` 的 `files["work-registration.json"]` 哈希核对复制源。
     - `tariff.json` → `evals/adapters/harbor/gateway_models.json`：`collect()` 读取 `formal_usage.cost.DEFAULT_TARIFF`，即 `wiretap_cost.py` 里 `Path(__file__).resolve().parents[1] / "adapters/harbor/gateway_models.json"`（解析到**复算源码树**内），随后算 `usage = formal_usage.build(ledger, wire, tariff, ...)` 并断言 `usage['tariff_sha256'] == sha(tariff_bytes)`（不等报 `tariff changed during final metering`），而 `usage` 里还写了 `tariff_file=str(tariff)`。若复算源码树缺 `gateway_models.json` 会报文件不存在；若它是当前仓库里的新版本价表（字节不同），会在 `verify_package` 逐字节比对时报 `existing publication conflicts with verified sources: tariff.json`（或 `primary-usage.json`），stdout 输出 `status: "invalid"`、退出码 2。所以必须用 `<发布目录>/tariff.json` 覆盖（同样可用 `seal.json` 的 `files["tariff.json"]` 核对源哈希）。
   - 这两个 `.json` 文件**不会**被重新打进 `analysis-source.zip`（`analysis_bundle()` 只收 `.py` 闭包、`vendor/`、`sources.json`、`README.txt`），所以覆盖它们不会改变重算 zip 的字节。真正改变 zip 字节的是改动闭包内任一 `.py` 文件或换 Python 版本（触发 `existing publication conflicts with verified sources: analysis-source.zip`，见 §11.3）。若改在真实 git 工作树里临时覆盖这两个文件，复算完必须恢复原样，绝不能提交进无关提交；更干净的做法就是直接在独立 `<解包目录>` 操作。
3. **还原位置：区分「脚本 B 分开核对」与「`three_way_final.py` 逐字节核验」**：这是很多人跑 `README.txt` 时卡住的原因——`verify_package` 对 12 个产物逐一做**逐字节**相等比对（`p.read_bytes() == raw`），而其中多处字节直接嵌入了路径字符串：
   - `report.md`：末尾来源链接写的是 `LOGS = Path(__file__).resolve().parents[2] / 'target/kiana-eval-reports'` 拼出的绝对路径（`three_way_final.py` L26、L532），`LOGS` 由运行时的脚本位置决定。
   - `work-analysis.json`：`work['registration']['path']` 是运行脚本所在源码树的 `.../evals/suites/engineering/heldout/ablation/registration.json` **绝对路径**（`analyze.py` `blob()` 里 `"path": str(path)`，`REGISTRATION` 又是 `Path(__file__).resolve()` 推出的绝对路径）。
   - `primary-usage.json`：`tariff_file` 是运行脚本所在源码树的 `.../evals/adapters/harbor/gateway_models.json` **绝对路径**，`source_report` 是 `<data-root>/reports/formal-900-sealed/ledger.json` 绝对路径（`three_way_final.py` L335）。
   - 同时 `collect()` 的 `checked_sources()` 和 `analyze.py` 都会按各 JSON 里记录的**原始绝对路径**回磁盘重读文件（要求普通文件、非符号链接、SHA-256 相等），路径不存在报 `missing or linked original: ...` / `missing_or_unsafe_evidence`，哈希变了报 `original evidence digest changed: ...` / `evidence_digest_differs`。`README.txt` 说的 `Keep the original data-root ... available at their original paths` 就是这个意思。
   - 由此得出两条可执行路线，按现场条件二选一，**不要**混着期待结果：
     - **路线 A（要 `three_way_final.py` 只读核验退出码 0 且 `status == "published"`）**：必须把解包出的闭包源码（含第 2 步已覆盖的两个冻结 JSON 在内的 `evals/` 树）还原在**原 checkout 路径 `<原 checkout 路径>`** 下（例如 `<原 checkout 路径>` 是一个当前空闲、专门用于复算的原 checkout 目录，把 `<解包目录>/evals/` 里的文件按原相对路径还原到 `<原 checkout 路径>/evals/`，保持 zip 内 `.py` 路径相对位置不变；zip 内每个 `.py` 的字节必须与发布时 `sources.json` 里记录的 SHA-256 一致），并保持 `<data-root>` 在原路径不动，再执行第 4、5 步。**绝不**为了凑路径去覆盖另一个正在使用的 Agent/人的工作树。若 `<原 checkout 路径>` 已被占用且源码闭包不同，改走路线 B。
     - **路线 B（原 checkout 路径不便还原时，用本页脚本 B 分别核对可独立核对的部分）**：用脚本 B `verify_evidence.py`（放在 `<解包目录>` 之外你自己的脚本目录）核对：
       - `--only primary --paired <发布目录>/primary-paired.json --formal <现算 formal.json>` **完全不依赖**原 checkout 路径（只核 `<data-root>/reports/formal-900-sealed/` 与传入 JSON 的哈希和 7 元组/计数），`--repo` 指 `<解包目录>` 或当前仓库根目录均可。
       - `--work <发布目录>/work-analysis.json` **部分依赖**记录的原始绝对路径：脚本 B 用 `--repo` 下的 `analyze.py` 做逻辑加载（`--repo` 指 `<解包目录>` 即可，zip 里已含 `analyze.py`、`register.py` 及所需 `evals/tools/*.py` 闭包；`analyze.py` 的 `an.PIN` 是源码里的常量，不读 `registration.json`），但核 `work["registration"]["path"]`、各试次 `sources` 和 `proto` 引用时按里面写的**绝对路径** `Path(ref["path"])` 回磁盘读文件（见 L582–593 `read_hashed_ref` 与 `check_work` 内 L643、L657–701）。因此 `--work` 要求 `<data-root>` 仍在原绝对路径，且 `work-analysis.json` 里记录的原 checkout 路径下那个 `registration.json` 也仍在原路径且字节哈希等于 `an.PIN`；若原 checkout 路径已不存在，`--work` 会报 `source_missing_or_linked`——此时要明确记录「发布包内 `work-registration.json` 本身哈希可对照 `seal.json` 核实，但因原绝对路径已不存在，无法完成 `--work` 引用的原地哈希核对」，不能谎称完整核验通过。
4. **选对 Python 版本与 `PYTHONPATH`**：使用 `sources.json` 里 `python` 字段记录的 Python 版本运行（`sources.json` 在 `<解包目录>/sources.json`）。若 `external_toml` 的 `module` 是 `"toml"`（即解包目录里有 `vendor/`），把对应的 `vendor` 目录加到 `PYTHONPATH` 最前面（形如 `PYTHONPATH=<含 vendor 的目录>/vendor PYTHONDONTWRITEBYTECODE=1 python3 -B ...`）。
5. **只读核验（不加 `--publish`）**：按所选路线执行：
   - 路线 A：在 `<原 checkout 路径>` 下运行 `PYTHONDONTWRITEBYTECODE=1 python3 -B <原 checkout 路径>/evals/tools/three_way_final.py --data-root <data-root>`（不加 `--publish`）。退出码语义（源码 L579–612）：
     - 退出码 `0` 且 stdout JSON 含 `"status": "published"`：12 个文件与 `<data-root>/reports/three-way-final-1260` 逐字节相等，完整复算核验通过。
     - 退出码 `0` 但 `"status": "ready"`：**不算通过**，说明 `<data-root>/reports/three-way-final-1260` 在原路径不存在（`collect()` 返回了 `files` 但 `dest` 不存在且未加 `--publish`），先检查 `<data-root>` 与 `<发布目录>` 路径是否写对。
     - 退出码 `3`（`pending`）：前置封存或 360 Work 回执不齐（如回执数 `< 360` 时 `pending('registered_work_receipts', ...)`），未进入完整核验。
     - 退出码 `2` 且 stdout JSON 含 `"status": "invalid"`：看 `reason` 字段定位差异（如 `existing publication conflicts with verified sources: report.md` 多半是源码树路径不是 `<原 checkout 路径>`；`...: analysis-source.zip` 多半是 Python 版本或某个闭包 `.py` 不一致；`...: tariff.json` 是第 2 步没覆盖成发布目录的冻结价表）。
   - 路线 B：运行脚本 B（§8 模板），例如 `--only primary --paired <发布目录>/primary-paired.json --formal "$workdir/formal.json"`，需要且满足上述原始路径条件时再单独加 `--work <发布目录>/work-analysis.json`。
   - 两条路线全程都绝不 `rm -rf`、绝不 `chmod -R`、绝不加 `--publish` 去写已存在的目录、绝不覆盖或改动 `<data-root>/reports/` 下已发布的 `formal-900-sealed` 与 `three-way-final-1260`。
- 补充红线：`registration.json` 本身也被 `an.PIN` 钉死（`ablation.doc(registration, PIN)` 会检查它的 SHA-256 必须等于 `an.PIN`），所以试图篡改 `registration.json` 绕过核验会立刻失败，绝不允许。

## 12. 夹具自检、未来开失败 issue 的证据门槛与已知边界

### 12.1 临时目录夹具自检（不是正式评测结论）

**先明确：下面做的是「夹具自检（不是正式评测结论）」，只用临时目录合成样例测试工具链本身，不用于开任何 issue，也不代表任何真实模型或真实版本的表现。**

仓库里 `evals/fixtures/` **是存在的**（里面已有 `clarification/`、`compaction/`、`context/`、`handoff/`、`skills/` 目录以及 `local-trials.json`、`memory-lifecycle.json` 等其他评测套件使用的夹具），但**没有**给 `triage_engine.py` 用的 Harbor `result.json` 现成夹具。本节自检**只**在 `mktemp -d` 新建的临时目录里写合成文件，绝不往仓库或 `evals/fixtures/` 写任何文件。

把下面内容保存为 `$workdir/fixture_check.sh`（先在仓库根目录按 §7.2 提取或保存脚本 A，运行方式见代码块下方）：

```bash
# 先在仓库根目录按 §7.2 提取或保存脚本 A，并确保环境变量 GUARD_SCRIPT 指向它：
export PYTHONDONTWRITEBYTECODE=1
fixture_tmp=$(mktemp -d)
trap 'case "$fixture_tmp" in /tmp/*) rm -rf -- "$fixture_tmp" ;; *) echo "refuse cleanup: $fixture_tmp" >&2 ;; esac' EXIT
cp "$GUARD_SCRIPT" "$fixture_tmp/triage_guard.py"
python3 -B - "$fixture_tmp" <<'PY'
import json, sys
from pathlib import Path
root = Path(sys.argv[1]) / "harbor"
k_alpha = root / "kiana" / "job1" / "task-alpha__1"
(k_alpha / "agent").mkdir(parents=True)
(k_alpha / "result.json").write_text(json.dumps({
    "task_name": "task-alpha", "trial_name": "task-alpha__1",
    "verifier_result": {"rewards": {"reward": 0.0}},
    "agent_result": {"n_input_tokens": 1000, "n_cache_tokens": 500, "n_output_tokens": 200, "cost_usd": 0.01},
}))
(k_alpha / "agent" / "diagnostics.json").write_text(json.dumps({
    "assistant_messages": 8, "termination_reason": "completed",
    "tool_calls_by_name": {"edit": 5}, "tool_errors": {"edit": 4},
}))
for agent in ("claude", "codex"):
    d = root / agent / "job1" / "task-alpha__1"
    d.mkdir(parents=True)
    (d / "result.json").write_text(json.dumps({
        "task_name": "task-alpha", "trial_name": "task-alpha__1",
        "verifier_result": {"rewards": {"reward": 1.0}},
        "agent_result": {"n_input_tokens": 1000, "n_cache_tokens": 800, "n_output_tokens": 200, "cost_usd": 0.008},
    }))
(root / "cf.json").write_text(json.dumps({"task-alpha": {"CF-1": True}}))
PY
python3 -B "$fixture_tmp/triage_guard.py" \
  --repo "$PWD" \
  --agent "kiana=$fixture_tmp/harbor/kiana" \
  --agent "claude-code=$fixture_tmp/harbor/claude" \
  --agent "codex=$fixture_tmp/harbor/codex" \
  --primary kiana --k 1 \
  --counterfactuals "$fixture_tmp/harbor/cf.json" \
  --out-dir "$fixture_tmp/out" > "$fixture_tmp/stdout.md"
python3 -B - "$fixture_tmp/out/triage_report.json" <<'PY'
import json, sys
r = json.load(open(sys.argv[1], encoding="utf-8"))
print("kiana_only_regressions =", r["differential_counts"]["kiana_only_regressions"])
print("leaderboard codes =", [row["code"] for row in r["fix_priority_leaderboard"]])
print("kiana pass_at_1 =", r["agent_summaries"]["kiana"]["pass_at_1"])
PY
grep -F "Ref_PASS ∩ Kiana_FAIL" "$fixture_tmp/stdout.md"
```

在仓库根目录实际执行（实测退出码 `0`）：

```bash
workdir=$(mktemp -d /tmp/kiana-fixture-XXXXXX)
# 先按 §7.2 把脚本 A 提取到 $workdir/triage_guard.py，并将上面的脚本保存为 $workdir/fixture_check.sh
PYTHONDONTWRITEBYTECODE=1 GUARD_SCRIPT="$workdir/triage_guard.py" bash "$workdir/fixture_check.sh"
```

合成样例内容：`kiana` 在 `task-alpha` 上 `reward = 0.0`，`diagnostics.json` 里 `edit` 调用 5 次、失败 4 次（命中编辑匹配失败探针），`assistant_messages = 8` 且有 `cf.json` 的 `CF-1` 对照；`claude`（以 `--agent claude-code=...` 传入）与 `codex` 在同题 `reward = 1.0`。本次本机实跑的完整真实输出如下（退出码 `0`）：

```text
预检: kiana result.json 文件 1 个，解析 1 条，有效 1 条
预检: claude-code result.json 文件 1 个，解析 1 条，有效 1 条
预检: codex result.json 文件 1 个，解析 1 条，有效 1 条
预检: claude-code 与 kiana 共同有效题目 1 个
预检: codex 与 kiana 共同有效题目 1 个
预检通过: 回归 1，榜单行数 2
kiana_only_regressions = 1
leaderboard codes = ['P3_FALSE_COMPLETION', 'T1_EDIT_MATCH_FAIL']
kiana pass_at_1 = 0.0
- **`Ref_PASS ∩ Kiana_FAIL` (higher observed reference pass rate)**: **1**
## 4. `Ref_PASS ∩ Kiana_FAIL` Detailed Task List
```

可以看到关键输出：回归计数为 `1`、榜单两行的 code 为 `P3_FALSE_COMPLETION` 与 `T1_EDIT_MATCH_FAIL`（按 code 字母序排列）、Kiana `pass_at_1` 为 `0.0`，并打印了 `Ref_PASS ∩ Kiana_FAIL` 汇总行与第 4 节标题。退出 `trap` 会检查 `fixture_tmp` 路径以 `/tmp/` 开头后执行 `rm -rf` 删除整个合成目录（不以 `/tmp/` 开头则拒绝删除并报 `refuse cleanup`），自检完不留临时垃圾。这个结果只证明「`triage_engine.py` 工具链与脚本 A 包装能正常跑通，且能识别合成样例中的编辑匹配失败/过早宣称完成类信号」。

### 12.2 未来任何失败分类 issue 的七道证据门槛 (a)–(g)

以下门槛仅适用于**用户将来明确批准的真实评测后续工作**；本次任务 `#553` 绝对不开新 issue。

- **(a)** 有真实 Harbor `result.json` Evidence 及逐文件 SHA-256 清单（用脚本生成，写具体文件路径，不是口头说「跑了一批」）。
- **(b)** 所有参与比较的产品目录都通过脚本 A 预检（每个 agent 有效试次非空、且与主评有非空共同有效题目），并在全新的 `--out-dir` 下跑出完整退出码 0 的报告。
- **(c)** 同一道题、同一模型、同一思考强度、同一冻结容器镜像下，附上 Kiana 失败回执与参照通过回执的对照，并写明冻结 Kiana 二进制 SHA-256（本批是 `5831252c38bbb261a8b1a7160a6157f8ba3914d3a0a59da0ec51403754402290`，必须标注为「`0.1.0` 开发构建」；若换当前源码重跑则会产生新的二进制 SHA-256，必须单列并写明新身份，绝不与旧批次混说）。
- **(d)** issue 正文里附脚本生成的证据文件路径 + SHA-256 清单，让其他人能按路径与哈希复核同一批输入。
- **(e)** 贴日志或路径前**脱敏**：去掉 `trial_dirs` 等字段里的本机用户名与 `/home/<用户名>/...` 私人路径（可写成 `/home/<user>/...`），清除环境变量或日志里任何 API key / token 样式字符串。
- **(f)** MAST 探针码只写成「启发式假设」：`U0_UNCLASSIFIED_VERIFIER_FAIL` 是「未命中 14 个探针的兜底桶」而不是根因，`T1/T2/P3` 等探针码也只是正则/规则命中信号，不是已确认根因；`C3_KV_CACHE_BUST` 还受 `#511` 记录的 KV cache break 误报/漏报问题影响，可信度单独打折。
- **(g)** **经用户明确同意后**，才由有权操作 GitHub 的人创建 issue；`#553` 期间零新建 issue、零评论、零关闭其他 issue。

### 12.3 已知边界与相关 issue 编号

- **`#510`（三方评测父事项）**：保持打开。是否重跑付费评测、原始数据目录在哪里、预算是多少，都等用户决定；本次提交只关闭 `#553`（提交说明与 PR 正文里只对 `#553` 使用关闭关键字，`#510` 仅作编号引用）。
- **`#511`**：`wiretap_proxy.py` 的 KV cache break 统计在 Claude Code 移动 `cache_control` 断点时会产生误报，对 Codex Responses 接口的 `instructions`/`input` 变化可能漏报——这直接影响 `C3_KV_CACHE_BUST` 探针的可信度；此外 `#511` 还记录了容器环境中真实密钥配置的注意事项（本页只引用编号，不展开也不关闭 `#511`）。
- **`#504` Epic 与 `#479`–`#503` 各相关项**：只在文字里按编号引用，本次提交不关闭、不修改它们的任何状态。

**`MAST18` 命名与实际标签数（易误读）**：常量名叫 `MAST18_WEIGHTS`，但实测它有 **26** 个键（不是 18 个，也不是只有 14 个）：

- **14 个探针码**（会被 `classify_kiana_trial` 的规则/正则探针实际产生）：`H2_TIMEOUT_ORPHAN_PROC`、`H4_GATEWAY_RETRY_ERR`、`H3_SANDBOX_FALSE_DENY`、`H1_EVENT_STREAM_HANG`、`T1_EDIT_MATCH_FAIL`、`T2_PATCH_APPLY_FAIL`、`T3_BASH_ENV_OR_CWD_ERR`、`P1_NO_PROGRESS_LOOP`、`P2_INFINITE_SELFTEST`、`C1_COMPACTION_LOST_CONSTRAINT`、`C4_CROSS_WORK_LEAK`、`C3_KV_CACHE_BUST`、`P4_THINKING_EXPLOSION`、`P3_FALSE_COMPLETION`。
- 加上 **1 个兜底码** `U0_UNCLASSIFIED_VERIFIER_FAIL`（未命中上述 14 个探针的非 Passed 试次归入此桶），实际可能出现在报告里的码共 **15** 个。
- 其余 **11 个键**在 `MAST18_WEIGHTS` 里有权重定义，但**不由当前探针代码产出**（列出全部 11 个名字）：`C2_COMPACTION_LOST_ERROR`、`C5_STALE_EVIDENCE_COMPLIANCE`、`C6_MEMORY_POISONING`、`O1_BAD_ROUTING`、`O2_HANDOFF_LOSS`、`O3_DEADLOCK_OR_LATE_OVERRIDE`、`T4_LSP_STALE_BUFFER`、`V1_TEST_TAMPERING`、`V2_ZERO_TEST_BYPASS`、`V3_SPEC_CONFLICT_UNHANDLED`、`V4_RECOVERY_SIDE_EFFECT_REPLAY`。（核对：`14 + 1 + 11 = 26` 个键。）

**状态映射与分母规则（源码 `harbor_receipts.py` / `triage_engine.py`）**：

- `harbor_receipts.terminal_status` 异常类型映射：`AgentTimeoutError` → `agent_timeout`；`VerifierTimeoutError` / `EnvironmentStartTimeoutError` / `McpInfrastructureError` → `infra_error`；`NonZeroAgentExitCodeError` / `AgentSafetyRefusalError` → `product_error`；其他真值异常 → `unclassified_error`。注意普通 `TimeoutError` 若不在上述特判里，会落入 `unclassified_error`。
- `termination_reason` 映射：属于 cap/budget 名称 → `budget_exhausted`；`startup_error` / 以 `nonzero_exit_` 开头 / 以 `error_` 开头 → `product_error`；非 `completed`、`success` 或非 `None` 的其他值 → `unclassified_error`。
- `discover_trials` 映射到 outcome `status`：状态为 `budget_exhausted` / `product_error` / `agent_timeout` → `AgentFailed`；`infra_error` → `InfraError`；非 `completed` 或 `reward is None` → `Invalid`；`reward == 1.0` → `Passed`；其余 → `AgentFailed`。普通 `TimeoutError` 被归为 `unclassified_error` 进而归到 `Invalid`（会被踢出有效试次分母）。
- 因此 `pass_at_1 = passed / valid_trials`（分母是有效试次数）与原生账本 `success_rate_lower_bound = passed / 900`（分母是 900 计划席）口径不同，不能混比。
- **#805（最后核对 2026-12-29）**：`triage_engine.py` 的 `pass^k` 与 `pass_at_k_ref` 按每题全部有效试次，用无放回的组合估计（分别为 `C(c,k)/C(n,k)` 和 `1-C(n-c,k)/C(n,k)`），与 `crates/kiana-evals/src/metrics.rs` 口径一致；无效与基础设施失败不进入 `n`，任何题有效试次少于 `k` 时报告 `UNVERIFIED`。CLI 与 `summarize_agent` 都拒绝 `k < 1`。目录名和遍历顺序不参与样本选择。估计真实可靠性仍要求试次可比且独立。

**`triage_engine.py` 成本字段与 `three_way_final.py` 费用渲染**：

- `triage_engine.py` 只在 `agent_result.cost_usd` 有值时累加该试次成本；`summarize_agent` 的 `total_cost` **只有每一条** outcome 的 `cost_usd` 都非 `None` 时才给出数值，否则为 `None`；`cost_per_passed` 在 `total_cost is None` 或通过数为 0 时为 `None`（不会拿部分成本除以部分通过数冒充均价）。
- `three_way_final.py` 里当 `actual_billed_usd` 为 `None` 时，`render` 把它渲染为「未知」。

**适用范围局限（来自 `three_way_final.py` `render` 末尾局限说明段，源码 L518–527 附近）**：

- 环境边界：Linux 原生 CLI、指定模型网关、`high` 思考强度；下游模型权重、服务端运行期更新以及其他未测的模型组合仍有不确定性（分档校准另有单独说明，不外推为全模型结论）。
- 题目代表性：SWE 取自 6 个公开仓库各 10 题，这些公开仓库与题目可能已进入模型训练语料，题目记忆对本批成绩的影响无法量化剥离。
- 资源配额：候选运行容器为 **2 CPU / 2 GiB 内存**，独立评分容器为 **1 CPU / 4 GiB 内存**。
- 通过判据：满分确认要求冻结测试全过；交付是否按时、空补丁是否命中标签、补丁文件是否完整需分别核对，不能只看单一布尔值。
- 切换对照覆盖：来自 12 组通过命令行验收的任务和预写的阶段提示，只有串行（A→A→B）与交错（A→B→A）两种顺序；不含图形界面操作、文档协作以及跨多天停顿的真实用户场景（驱动器也未提供自由追问与用户补充渠道，无法估计现实中用户需要重述多少次）。
- 工程样本量与语言：6 个大型工程题全部是 Python 项目、每题 3 次重复，跨语言项目和其他类型的工程需求本次未测。

### 12.4 两张黑名单（分开遵守，都不要碰）

**黑名单一：付费 / 长时模型评测命令（本任务严禁运行）**

| 命令 / 脚本 | 为什么要禁 |
| --- | --- |
| `harbor run`、`harbor job start` / `harbor jobs start`、`harbor exec` | 直接运行 Harbor 评测或进入试次执行，消耗付费模型额度 |
| `harbor analyze`（默认模型 `--model claude-haiku-4-5`）、`harbor check`、`harbor jobs regrade`、`harbor trials regrade` | 会调用模型做分析/检查/重评分或付费评测，`harbor analyze` 本身就会花钱 |
| 已移除的空壳 `harbor jobs summarize` 和 `harbor trials summarize` | 运行后打印 `Use 'harbor analyze <...-dir>' instead.` 并退出码 `1`；**看到这条提示也不许照提示去跑 `harbor analyze`**，它就是诱导你跳进付费命令的陷阱 |
| 不带 `--dry-run` 的 `evals/tools/run_differential_harbor.py` | 付费编排器，非 dry-run 直接跑 Harbor 付费评测。即便 `--dry-run` 也必须指向全新临时 `--data-root`（本次任务连 `--dry-run` 也未运行） |
| Work 消融付费执行链：`evals/suites/engineering/heldout/ablation/execute.py`、`supervise.py`、`switch_runner.py`、`engineering_runner.py`，以及 `counterfactual_runner.py` 非 mock 运行、`native_work.py` 运行 | 全部是真实起试次、调模型的付费执行器 |
| `evals/suites/engineering/heldout/ablation/register.py --freeze`（以及非 mock 的 `register.py` 写入运行） | 改变冻结登记状态；且即便不带 `--freeze` 跑 `register.py` 也要求本机存在父计划清单文件（本机没有这些文件），它**不是**「无数据也能跑的离线自检」 |
| `docker pull` / 拉取 Docker 镜像 | 改动本机镜像环境且属于评测运行前置步骤，本任务不做 |

**黑名单二：本地写入 / 封存状态改变命令与破坏性操作（本任务严禁运行）**

| 操作 | 为什么要禁 |
| --- | --- |
| `seal_formal.py --publish`、`three_way_final.py --publish`、`register.py --freeze` | 会写入或新建封存/发布目录，改变正式封存状态（本任务只允许不加 `--publish` 的只读核验模板说明，连只读运行也只对不存在的 `/data/kiana-evals` 用脚本 B 核过） |
| 对 `reports/formal-900-sealed`、`reports/three-way-final-1260`（无论在哪个数据根下）里的任何文件或目录执行 `rm`、`mv`、`chmod`、`touch` 或编辑器覆盖保存 | 如 §4.3 所述，属主权限就能删改这些目录；任何触碰都会破坏 Evidence 完整性，完整性只能靠哈希核验，不能靠覆盖重写 |
| 在非临时目录运行会覆盖已有 `triage_report.json` / `triage_report.md` 的命令 | 原 `triage_engine.py` 无条件覆盖写输出；脚本 A 默认拒绝覆盖（退出码 2）正是为了防止误毁已有报告 |

## 13. 故障排查表（现象 → 命令与退出码 → 原因 → 正确处理）

使用下表前先看最左列定位现象，再核对「命令与退出码」，按「原因」理解机制后照「正确处理」执行。任何处理都不要改动原始 Evidence 文件本身，也不要删除封存或发布目录。

| 现象 | 命令与退出码 | 原因 | 正确处理 |
| --- | --- | --- | --- |
| 1. 裸跑 `triage_engine.py` 遇到非 UTF-8 编码的 `result.json` / `wiretap_summary.json` / `diagnostics.json` | 退出码 `1`，stderr `UnicodeDecodeError` traceback；`--out-dir` 未创建 | `discover_trials` 的读取只捕获 `(OSError, json.JSONDecodeError)`，漏了 `UnicodeDecodeError`；`read_text(encoding="utf-8")` 直接抛出 | 改用脚本 A（严格预检以退出码 2 干净报错且不建目录），或在 `$workdir` 副本里先修复文件编码 |
| 2. 裸跑遇到坏 JSON 的 `diagnostics.json` 或 `--counterfactuals` 文件 | 退出码 `1`，`JSONDecodeError` traceback，无输出目录 | `diagnostics.json` 在 L113–117 读取，早于 L121 的 `status=="Passed"` 判断（连已通过试次的坏 diagnostics 也会炸）；`load_counterfactuals` 的 `json.loads` 未捕获坏 JSON | 用脚本 A 预检（对坏 `diagnostics.json` 与非 dict JSON 以退出码 2 拦下） |
| 3. `exception_info="boom"`（字符串）、`agent_result`/`metadata` 为字符串、非 Passed 试次的 `diagnostics.json` 为 `[1]`/`null`、`tool_errors` 为字符串、`tool_calls_by_name` 非 dict、`wiretap_summary.json` 解析出 list、`kv_breaks` 元素为字符串 | 退出码 `1`，`AttributeError` traceback | 代码直接对非 dict 值调 `.get` / `.items()`，或对字符串 list 元素用 `b.get("where")` | 用脚本 A 预检（检查类型是否为 `dict`，不符合则退出码 2） |
| 4. `n_input_tokens` / `n_output_tokens` / `tool_errors.edit` / `assistant_messages` 的值是 `"abc"` 这类非数字字符串 | 退出码 `1`，`ValueError: invalid literal for int()` | 汇总时对这些字段直接调 `int(...)` 强转，字符串无法解析为整数 | 回到上游生成回执/诊断文件的环节核对数据格式；用脚本 A 预检提前暴露 |
| 5. `kiana.stderr.log` 或输入文件无读取权限 | 退出码 `1`，`PermissionError` | `stderr_path.read_text(errors="replace")` 的 `errors="replace"` 只处理解码错误，不捕获 `PermissionError`（权限拒绝照样抛） | 修正读取权限，或在 `$workdir` 复制一份可读副本再跑（**绝不修改原始 Evidence 的权限或内容**） |
| 6. `--agent` 传了不带 `=` 的字符串（例如 `--agent kiana`） | 裸 `triage_engine.py` 退出码 `1`（ValueError 解包 traceback）；脚本 A 退出码 `2` | 原代码 `name, path_s = spec.split("=", 1)` 只有一个元素导致解包失败；脚本 A 预检显式校验格式并转 `预检失败：...` | 一律写成 `--agent name=path`（如 `--agent kiana=/abs/path/to/jobs/kiana`） |
| 7. 上述第 1–5 项裸跑崩溃时，去磁盘看 `--out-dir` | 崩溃时退出码 `1`；`out_dir` 不存在或产物不完整 | 崩溃发生在 `triage_engine.py` 的 `main` L523 `out_dir.mkdir` **之前**，所以 `--out-dir` 根本未创建；若异常发生在 L523 之后（L524–528 写盘阶段），非原子的 `write_text` 可能只写了一半文件 | 每次复算换全新的 `$workdir` 子目录；只采信退出码为 `0` 的完整运行产出的文件 |
| 8. 裸跑传不存在或空的 `--agent` 目录，或参照全是 `InfraError`/`Invalid` | 裸跑**退出码 `0`**；报告里主评/参照 `pass_at_1` 为 `null`，回归为 `0`，榜单为空 | `discover_trials` 对缺失目录 `rglob` 返回空；`summarize_agent` 有效试次数为 0 时 `pass_at_1` 给 `None`；`ref_passers` 为空时回归不判 | 用脚本 A：agent 无有效试次时直接预检失败退出码 2，不会给你一份「0 回归」的误导报告 |
| 9. 主评和参照的题目完全不重叠（如目录传错了另一批数据集） | 裸跑退出码 `0`，0 回归假阴性 | 按 `task_name` 分组后共同有效题目集为空，配对循环一次都不执行 | 脚本 A 显式检查「每个参照与主评共同有效题目数 > 0」，空交集退出码 2 |
| 10. `--counterfactuals` 指向一个不存在的文件路径 | 裸跑退出码 `0`，报告里 `cf_flip_ratio` 变成 `null` | `load_counterfactuals` 对不存在路径直接返回空字典 `{}`，不报错 | 核对 CF 文件绝对路径；脚本 A 对不存在（或非文件）的 `--counterfactuals` 直接预检失败退出码 2 |
| 11. `wiretap_summary.json` 是损坏的 JSON（三个候选位置之一存在但坏了） | 裸跑退出码 `0`，静默丢失 wiretap 摘要，漏判 `C3_KV_CACHE_BUST` 等 wiretap 探针 | 原代码 L248–253 循环里 `except (OSError, json.JSONDecodeError): pass` 静默跳到下一个候选 | 用脚本 A：对 3 个候选位置里**所有**实际存在的 `wiretap_summary.json` 逐个严格解析并要求 `dict`，任何坏 JSON 退出码 2 |
| 12. `result.json` 是合法 JSON 但不是 `dict`，或者缺少 `task_name` 键 | 裸跑退出码 `0`，该文件被静默跳过，无告警 | `discover_trials` 过滤了非 dict 或 `"task_name" not in data` 的文件 | 对比脚本 A 预检打印的「`result.json` 文件数 vs 解析条数 vs 有效条数」三行计数；非 Harbor 文件缺 `task_name` 被跳过是正常的，但 Harbor 回执缺 `task_name` 说明回执本身不完整 |
| 13. 重复传同名 agent：`--agent kiana=/a --agent kiana=/b` | 裸跑退出码 `0`，但 `/a` 的数据被 `/b` 整体替换 | `agent_outcomes` 是普通 dict，后一个同名 key 直接覆盖前一个 | 脚本 A 对重复 agent 名直接预检失败退出码 2；检查命令行里 `--agent` 名字是否唯一 |
| 14. `--out-dir` 目录里已经有 `triage_report.json` 或 `triage_report.md` | 脚本 A 不带 `--overwrite` 时退出码 `2`；加 `--overwrite` 或裸跑原 CLI 时退出 `0` 并覆盖 | 原 CLI 无条件 `write_text` 覆盖同名文件；脚本 A 为防误毁旧产物默认拒绝 | 默认换新的 `$workdir` 子目录；只有确认旧文件是自己上一轮产物且不要了才加 `--overwrite` |
| 15. 脚本 A 退出码速查（不知道这次跑成了哪一步） | `0` / `2` / 其他整数 | `0` = 预检通过且子进程退出 0（或 `--precheck-only` 预检通过）；`2` = 预检失败（stderr `预检失败：...`）或 argparse 参数错（stderr `usage:`），两种情况均零文件写入、`out_dir` 未创建；其他码 = 真实 `triage_engine.py` 子进程返回码原样透传 | 退出码非 0 时先看 stderr 第一行区分「预检失败」还是「子进程 traceback」；只采信退出码 0 产物 |
| 16. `formal_report.py` 退出码 `0`，但报告 `total.unbound == 18` | 退出码 `0`，`total` 里 `unbound` 为 18、`passed` 分母或 `complete_tasks` 受影响 | 忘了传 `--second-public`（`reserved=False`，生成 `task='public-engineering-slot-2'`、`trial_id=None`、`status='unbound'` 的 18 行） | 在确认 Dask 第 5 个公开工程槽真实运行目录存在后，显式传 `--second-public evo-dask-high-formal-dec01-a` 重算；若真实数据本身缺 Dask 运行，如实保留「无完整结果，不可比，不给结论」，不要硬塞假绑定 |
| 17. `formal_report.py` 退出码 `1`（`ValueError` traceback） | 退出码 `1`，stderr 为 traceback | 显式传了未获准的 `--second-public`（`require(reserved, reason)` 拒绝）、run 目录名不是纯目录名、输入与输出路径相同、输出落在源 run 目录内，或计划/清单文件缺失损坏 | 核对 `--runs` 下 5 个 run 目录名与 `--second-public` 拼写；把 `--json` 和 `--markdown` 放到 `$workdir` 的不同文件 |
| 18. `formal_report.py` 连跑两次，输出的 JSON 文件 SHA-256 不一样 | 两次均退出码 `0`，文件哈希不同 | 报告 JSON 里写入 `read_started_utc` 和 `read_finished_utc` 读取时间戳，字节必然不同 | 这是正常现象；交叉核对用 `compare_formal` 重算比对，稳定内容哈希用 `formal-900-sealed/ledger.json` |
| 19. `compare_formal.py` 退出码 `0`、打印 `8 strata, 2 switching contrasts`，但输入含 18 个 `unbound` | 退出码 `0`，`paired.json` 有 `mean_difference` 和 `paired_bootstrap_95` 数字 | `compare` 的 `validate` 不拒绝 `trial_id=None` / `status='unbound'`，`complete_tasks` 可能只有 `5/6`，照样出均值与区间 | **不要引用其数字**。要交叉核对请先把输入换成封存 `ledger.json` 生成 `paired.json` 再传脚本 B `--paired`（若直接拿含 `unbound` 的现算报告生成 `paired.json` 传给 `--paired`，脚本 B 也会判不过：源账本含 `unbound` 时先报 `primary_unbound_present`，源账本已封存而候选来自未封存快照时 `source.sha256` 不等报 `paired_source_sha_mismatch`，`--only primary` 下退出码均为 3） |
| 20. `compare_formal.py` 退出码 `1`（stderr `ValueError` traceback） | 退出码 `1`（traceback 在 stderr） | 精确消息对照：`expected the 900-cell formal report`（`schema_version != 1` 或行数不为 900 或 `total.planned != 900`）、`unexpected track, model or product`、`invalid task, repeat, condition or status`、`duplicate trial: ...`（非 None `trial_id` 重复也报这条）、`unexpected planned task count for <track>`、`incomplete frozen design for <track>/<task>`、`bootstrap draws must be at least two and the seed must be an integer`（例如 `--bootstrap-draws 1`） | 使用符合冻结 `DESIGN` 的 900 席账本；`--bootstrap-draws` 传不小于 2 的整数、`--seed` 传整数 |
| 21. `compare_formal.py` 退出码 `2`（stderr `usage:` 或 `parser.error`） | 退出码 `2` | `input and both output paths must be distinct`（`--report`、`--json`、`--markdown` 三个路径 resolve 后必须互不相同），或漏传必填的 `--report`/`--json`/`--markdown` | 把三个路径分开放在 `$workdir`（例如 `formal.json`、`paired.json`、`paired.md`） |
| 22. `seal_formal.py`（不加 `--publish`）退出码 `0`，输出 `status: "sealed"` 或 `"ready_for_verification"` | 退出码 `0`，stdout 是状态 JSON，磁盘无新写入 | `"sealed"` = 已有封存且 `verify` 只读核对一致；`"ready_for_verification"` = 源已无未决项、可封存，但本次未加 `--publish` 所以没写盘 | 保持只读使用即可；如确需正式封存，须用户批准后在专门授权任务里加 `--publish`（本任务不做） |
| 23. `seal_formal.py`（不加 `--publish`）退出码 `3`，`status: "pending"` | 退出码 `3`（零写入） | (a) `unresolved > 0`：看 `groups` 里各 `track` 的 `state`/`count` 找出哪些席位还没终结；(b) `unresolved == 0` 但 `awaiting_final_public_matrix` 非空：还在等父级公开矩阵文件 | 回到源评测补齐真实终结处置或公开矩阵；绝不在数据不全时加 `--publish` 强行落盘 |
| 24. `seal_formal.py` 退出码 `1`（traceback） | 退出码 `1`，stderr 异常栈 | 典型如 `primary source plan changed`、公开矩阵或排除证据 SHA-256 不符、`primary_gate.indexed` / `compare_formal.validate` 失败：源计划或原始证据在封存后变动了，或已有封存目录内容损坏 | 只读排查具体差异文件路径与 SHA-256；**不要删 `formal-900-sealed` 重来**。补充口径：封存账本里技术排除席的原始 `status` 可以不在 `CLOSED`（`{'passed','failed','timeout','product_error','budget_exhausted','stale','unverified','infra_error'}`）集合内，因为技术排除由 `exclusion-*.json` 单独记录、`ledger.json` 保留原始 `status`——所以完整性门槛看 `unbound == 0` 与 `trial_id` 唯一绑定，而不是粗暴要求每行 `status in CLOSED` |
| 25. `three_way_final.py` 退出码 `2`、stdout `status: "invalid"`、`reason: "existing primary seal directory has no valid seal"` | 退出码 `2`，JSON 在 **stdout** | `<data-root>/reports/formal-900-sealed` 目录**存在**（哪怕是个空目录，`os.path.lexists` 也为真）但里面没有有效的 `seal.json`——通常是之前某次中断留下的残留空目录 | 只读查看该目录里有什么；**不要自己 `rm`**；确需挪开时必须先问用户，确认后由用户在授权任务里改名移走（改名移走，不是删除） |
| 26. `three_way_final.py` 退出码 `2`，`reason: "existing final publication lost required sources"` | 退出码 `2`，stdout 为 invalid JSON | `three-way-final-1260` 目标目录已存在，但 `seal.json` 或 Work 回执等必需来源现在缺失，`collect` 返回 `pending` 而目标目录 `lexists` | 先把原始证据来源恢复/挂载回原路径；**绝不覆盖或删除已有发布目录** |
| 27. `three_way_final.py` 退出码 `2`，`reason: "invalid reports directory"` | 退出码 `2`，stdout 为 invalid JSON | `<data-root>/reports` 不存在或是符号链接（`dest.parent.is_dir() and not dest.parent.is_symlink()` 不成立） | 先确认真实源数据根目录结构正确；在源齐备后由正式 `--publish` 流程在真实目录上确认（本任务不加 `--publish`）；不要用软链接伪造 `reports` |
| 28. `three_way_final.py` 退出码 `2` 的 Work / 原始证据核验类 `reason`（JSON 都在 stdout） | 退出码 `2`，stdout `status: "invalid"` | 精确对照：`missing or duplicate Work identities`（Work id 缺失或重复）、`original and counterfactual identities overlap`（Work id 与主评 id 重叠）、`Work execution belongs to a different primary seal`（执行协议绑了另一份主封存）、`frozen execution differs from verified primary dispositions or ledger`、`Work identity differs from its original registration or paired primary`（Work 行字段与登记/主评配对不符）、`Work receipt or evidence failed verification: <trial_id>`（`<trial_id>` 为实际试次 id）、`unexpected Work endpoint`、`invalid Work generation token observation`、`Work terminal denominator differs`、`original evidence digest changed: <path>`、`missing or linked original evidence: ...` | 原始回执或证据文件被移动、改过或软链接到了别处；把原始证据盘挂回**原路径**在原位置核验，不要改期望哈希去凑数 |
| 29. `three_way_final.py` 退出码 `2` 的包内容冲突 `reason` | 退出码 `2`，stdout `status: "invalid"` | `existing publication has conflicting inventory`（目录里多了或少了 12 个文件之一，例如混进了 `.DS_Store` 或手工加的笔记）/ `existing publication conflicts with verified sources: <name>`（常见 `<name>` 是 `analysis-source.zip`——源码闭包被改或 Python 版本不同；也可能是其他文件字节被改过） | 不要在发布目录里放任何额外文件；按包内 `sources.json` 的 Python 版本和对应干净 git 提交源码重算核对；确认被改过的文件需用户决定如何处理，**绝不覆盖发布目录**（§11） |
| 30. `analyze.py` 打印 `360 planned, no verified dispatch; report publication skipped`、退出码 `0`，但 `--json` 文件没更新 | **退出码 `0`**，stdout 打印跳过句，磁盘 `--json` 保持旧内容 | `claimed==0 and terminal_receipts==0`（典型场景：`execution-protocol.json` 缺失，`inspect` 在查 `dispatch.json` 之前先查协议 `proto`，于是 360 行全部落入 `state="identity_unverified"`、`issues=["missing_execution_protocol"]`） → 触发「不写文件」分支，**旧 `--json` 原样保留在磁盘上**（陈旧文件陷阱） | 检查 `$workdir` 是不是全新目录、核对文件 mtime；只读确认 `execution-protocol.json` 是否已生成；绝不拿旧文件冒充本次运行结果 |
| 31. `analyze.py` 退出码 `0` 且写了文件，但部分行 `issues` 非空或顶层 `claimed < 360` | 退出码 `0`，写出 `work.json` / `work.md` | `inspect` 对每行捕获 `(ValueError, KeyError, IndexError, TypeError, OSError)` 并把问题转成 `state="identity_unverified"` + `issues` 列表（逐行问题不外抛） | 脚本 B `--work` 和 `three_way_final.py` 都会拒绝这类结果；查看具体 `issues` 字符串定位缺失/损坏的回执，结论保持「无完整对照结果，不下‘更好还是更费’的结论」 |
| 32. `analyze.py` 退出码 `2`（stderr 有 argparse 错误） | 退出码 `2`（注意也可能在报 2 之前先因 `build()` 异常退出 `1`） | `the two report destinations must be distinct and outside source evidence`（`--json` 与 `--markdown` 相同，或落在 `{data/runs, data/datasets, data/counterfactuals, data/wiretap, register.HERE, trace_root}` 内），或漏传必填 `--json`/`--markdown`。注意 `analyze.py` **先跑 `build()` 再查输出路径**，源数据有问题时可能先抛未捕获异常以退出码 1 结束 | 把 `--json` 和 `--markdown` 放到 `$workdir` 下两个不同文件名；若先遇到退出码 1 则按下一行查 `build` 异常 |
| 33. `analyze.py` 退出码 `1` traceback（异常发生在 `inspect` 的逐行 try 块之外） | 退出码 `1`，stderr 异常栈 | 未捕获异常（如 `need`/`build`/`protocol` 里抛出的错误）。典型消息：`missing_or_unsafe_evidence`（文件缺失或是软链接）、`evidence_digest_differs`（SHA-256 不符）、`unbound_source_path`、`linked_source_path`（路径不在允许根下或跨链接）、`wrong_execution_freeze`、`runtime_identity_differs`、`execution_sources_incomplete`、`incomplete_sealed_primary`（主封存不完整）、`different_primary_matched_cell`（配对主评坐标不符） | 对照 `execution-protocol.json`、`plan_inputs` 的 4 个固定 SHA-256（见 §9.3）和原始文件路径逐项核查；不要绕过校验或修改期望哈希 |
| 34. `formal_usage.py` 退出码 `2`（stderr `formal_usage: error:`） | 退出码 `2`（`p.error`） | `report, tariff, trace inputs and output paths must be distinct`（报告、价表、trace 输入与各输出路径有重叠），或 `output overlaps a source run`（输出落在源 run 目录内） | 所有 `--json`、`--markdown` 输出统一放到 `$workdir` 下的独立新文件，不要指向输入文件或源目录 |
| 35. `formal_efficiency.py` 退出码 `2`（stderr `formal_efficiency: error:`） | 退出码 `2`（`p.error`） | `inputs and outputs must be distinct`、`usage belongs to a different primary snapshot`（`--usage` 的 `source_report_sha256` 与当前 `--report` 字节哈希不等；常见原因是用默认 `--usage` 指向了 `/data/kiana-evals/reports/formal-900-usage.json` 旧文件），或漏传必填的 `--markdown` | 用同一份 `--report` 在 `$workdir` 重跑 `formal_usage.py` 生成配套的 `usage.json` 再喂给 `formal_efficiency.py`，同时显式传 `--markdown "$workdir/eff.md"` |
| 36. `run_differential_harbor.py` 报 `CalledProcessError` / stderr 出现 `Partial artifacts under ...` | 退出码非 0：取子进程 `rc`（`rc > 0`）或 `128 - rc`（`rc <= 0` 被信号终止） | 它用 `subprocess.run(..., check=True)` 调 `triage_engine.py`，triage 子进程非 0 退出后 runner 捕获 `CalledProcessError` 并转换成上述退出码；原始部分产物仍保留在其 `triage_root` 下 | 本任务整理不要跑这个付费 runner；将来若在用户批准的评测里发生，去它打印的 `triage_root` 目录下找部分产物，用脚本 A 对 `--agent` 输入目录做预检定位导致崩溃的具体文件 |
| 37. 脚本 B `verify_evidence.py` 退出码 `3`（stdout 严格只有两行：结论行 + `reason: ...`，无任何数字、`%`、`[`、`]`） | 退出码 `3` | 对应 `--only` 部分的离线核验未过门禁（具体原因见下方「脚本 B `reason` 代码对照表」） | 按下一张表的 `reason` 代码逐项核对路径、哈希与绑定关系；只修复**源路径指向错误或读取环境**，绝不修改原始证据字节或哈希去凑通过 |

### 脚本 B `verify_evidence.py` 的 `reason` 代码对照表

脚本 B 在 `--only all`（默认）时两节分别打印各自的 `reason` 并取总退出码；`--only primary` 或 `--only work` 只看对应那一节。

| `reason` 代码（stdout 第二行 `reason: xxx` 中的 `xxx`） | 触发条件 | 正确处理 |
| --- | --- | --- |
| `primary_seal_missing` | `<data-root>/reports/formal-900-sealed` 目录或 `seal.json` 不存在，或它们是软链接（本机对 `/data/kiana-evals` 实测就是这个） | 核对 `--data-root` 是否指向真正的原生数据根目录（别指向仓库根或 Harbor jobs 目录） |
| `primary_seal_not_sealed` | `seal.json` 的 `schema != 1` 或 `status != "sealed"` | 这不是正式封存件（可能是草稿或半成品）；不要拿它当 900 封存账本 |
| `source_missing_or_linked` / `source_digest_mismatch` / `invalid_source_ref` | 引用文件缺失、是软链接、文件字节 SHA-256 与引用里的 `sha256` 不符，或引用结构本身不是合法 dict | 恢复原始未改动的普通文件到引用路径，并核对引用 JSON 格式与 SHA-256 |
| `primary_cells_not_complete` / `primary_trial_ids_incomplete` / `primary_unbound_present` | 账本行数不是 900 或 `total.planned != 900`；`trial_id` 为空/非字符串/有重复；或存在 `status == 'unbound'` / `unbound != 0` 的行 | 18 个 `unbound` 的半成品报告正是被这条拦下的；回到 `formal_report.py` 绑定真实运行（显式 `--second-public`）并经 `seal_formal.py` 流程核验，不在本任务里手工改账本 |
| `primary_design_invalid` | `compare_formal.validate` 抛出异常未通过 | 账本轨道/模型/产品/轮次结构不符合冻结 `DESIGN`；对照 §3 设计规模检查来源 |
| `primary_totals_inconsistent` | `ledger.total` 的 `by_status`/`passed`/`unbound` 与 `formal_report.summarize(rows)` 当场重算结果不一致 | `ledger.json` 被手改过或不是 `seal_formal.py` 生成的规范账本；用原封存盘上的 `ledger.json` 核对 SHA-256 |
| `formal_candidate_incomplete` / `formal_candidate_has_unbound` / `formal_candidate_design_invalid` / `formal_candidate_differs_from_seal` | `--formal` 候选报告行数/ID 不全、含 `unbound`、冻结设计校验未过，或某 `trial_id` 的 7 元组 `(track, task, model, condition, product, repeat, status)` 与封存账本不一致 | 候选报告来自另一次未封存快照或参数不同；改用封存账本本身或用相同参数从封存输入重算候选 |
| `paired_source_sha_mismatch` / `paired_numbers_mismatch` | `--paired` 的 `source.sha256` 缺失或不等于当前封存 `ledger.json` 字节 SHA-256（最常见原因：拿 `formal_report.py` 现算的 `formal.json` 当 `--report` 跑 `compare_formal.py`，时间戳使字节哈希不同）；或者 `all_products` 的 `passed/planned/terminal` 与当场重算不一致 | 直接以封存账本为 `--report` 重新生成：`python3 -B evals/tools/compare_formal.py --report <data-root>/reports/formal-900-sealed/ledger.json --json "$workdir/paired.json" --markdown "$workdir/paired.md"`，或改传发布包 `primary-paired.json`；现算的 `formal.json` 改用脚本 B `--formal` 单独核对 |
| `work_analysis_not_supplied` / `work_analysis_not_object` | 没传 `--work`（本机 `--only work` 默认实测即此），或 `--work` 指向的文件读出的 JSON 不是对象 `dict` | 传 `analyze.py` 完整输出 `--json` 文件或发布包里的 `work-analysis.json`（不要传只有汇总数字的 `summary.json`） |
| `work_registration_pin_mismatch` | `--work` 内记录的 `registration` 引用文件哈希不等于代码里写死的 `an.PIN` | 输入 Work 结果使用的登记文件与本代码版本冻结的 `registration.json` 不是同一份；核对源码提交与登记文件 SHA-256 |
| `work_registration_cells_invalid` / `work_rows_not_360` / `work_ids_not_unique` / `work_ids_differ_from_registration` | 登记本身不是 360 格；输入 `trials` 不是 360 行；360 个 `trial_id` 有重复；或 360 个 ID 集合不等于登记 ID 集合、或与主评 900 个 ID 有交集 | 输入不是这份登记对应的完整 Work 分析结果；确认 `analyze.py` 没有跳过席位或拿错输入 |
| `work_cell_identity_mismatch` | `an.same_cell(r, reg_by_id[tid])` 返回 False：字段值或类型与登记不一致（例如 `repeat` 变成字符串、`arm` 写错） | 数据行被手工改过或来自别的登记版本；用原 `analyze.py` 在正确数据根上重新生成 |
| `work_row_not_claimed` / `work_row_has_issues` / `work_row_sources_incomplete` | 某行 `claimed` 不是 `True`；`issues` 列表非空（例如含 `grade/missing_raw_grade`）；或 `sources` 缺 `dispatch`/`receipt`/`observation` 任一引用 | 该席位未认领完成或回执证据链不全；回源查具体 `issues` 字符串与对应试次目录（若属 `missing_execution_protocol` 场景，`analyze.py` 往往已在更早阶段跳过写文件，见 §13 第 30 行） |
| `work_endpoint_type_invalid` / `work_token_type_invalid` | 三个端点字段值不是 `bool` 或 `None`；或 `complete_generation_tokens` 不是非负 `int`（`True`/`False` 因是 `bool` 被拒，负数也被拒） | 上游观察解析格式不对，检查试次观察 JSON 生成逻辑 |
| `work_track_counts_mismatch` | `track` 计数不等于 `{"switch": 288, "engineering": 72}` | 轨道构成不对（例如把 6 个工程题而不是 4 个保留项目算进来了），核对数据来源 |
| `work_top_counts_mismatch` / `work_claimed_count_mismatch` / `work_receipt_count_mismatch` | 顶层 `planned`/`claimed`/`terminal_receipts` 不是 `360/360/360`，或顶层写的数与逐行实算 `claimed` 行数、`terminal_receipts` 数不一致（例如顶层写 360 但行里 `claimed` 全为 False） | 防止伪造顶层计数；脚本 B 以逐行真实数据与磁盘证据为准，不能用顶层摘要掩盖空行 |
| `work_protocol_missing` / `work_protocol_primary_ledger_mismatch` / `work_protocol_primary_path_mismatch` / `work_protocol_seal_mismatch` | `execution_protocol` 缺失或其 `ref` 文件哈希不符；`execution_protocol` 里记录的 `sealed_primary.sha256` 不是当前 `ledger.json` 哈希，或路径不是当前 `ledger.json` 路径；`primary_seal_sha256` 不等于 `seal.json` 字节哈希 | Work 绑定到了另一份主封存，或者数据根路径发生了搬迁/链接替换；在原数据根路径、用原来那份主封存核验 |
| `work_frozen_protocol_pin_mismatch` / `work_frozen_primary_hash_mismatch` | 磁盘上的 `execution-protocol.json` 里 `registration_sha256 != an.PIN`；或其中 `primary` 的 `seal_sha256`/`ledger_sha256`/`ledger_path`/`cells` 与实际封存不符 | 冻结执行协议与当前主封存对不上；核对原始 `execution-protocol.json` 是否被替换或来自不同批次 |
| `work_input_unreadable` / `primary_input_unreadable` | 非 `GateError` 的底层异常（例如文件读不了、JSON 语法损坏、`KeyError`/`TypeError` 等结构不符合预期）被兜底捕获转成固定 reason（保证 stdout 不泄露数字和路径） | 用 `python3 -B -m json.tool <文件>` 等只读方式检查具体文件是否合法 JSON、结构是否完整，确认磁盘读取权限 |

补充两条退出码 `2` 的说明：`verify_evidence.py --draws 1`（小于 2）或漏传 `--data-root` 时由 argparse 报错并以退出码 **2** 结束（stderr 打 `usage:` / `error:`，stdout 为空）；顶层发生意外环境异常（例如 `--repo` 指错目录导致找不到 `evals/tools` 下模块而 `ImportError`）时，脚本捕获后往 stderr 打 `参数或环境错误：...` 并返回退出码 **2**。这两种 `2` 与核验失败的 `3` 要分清。

## 14. Harbor 适配器 MCP 支持（#480）

（#480，最后核对 2026-12-26）

`evals/adapters/harbor/kiana_agent.py` 的 `KianaAgent` 声明 `mcp_servers=True` 与 `mcp_http_headers=True`，接受 Harbor 从题目配置（`environment.mcp_servers` 与 `agent.mcp_servers` 按名称合并）传入的 MCP 服务器：

- 题目带服务器时，适配器把服务器写入本次运行专用的用户级 `<KIANA_CODING_AGENT_DIR>/mcp.json`（`{"mcpServers": {...}}`），支持 `stdio` 与 `streamable-http`（Harbor 的 `http` 归一为 `streamable-http`，`sse` 按基础设施错误拒绝）。每个条目固定 `"exposure": "direct"`；HTTP 头值使用 Harbor 生成的 `${VAR}` 引用，并把解析后的环境变量注入预检和主运行环境。
- 带服务器时不再传 `--no-extensions` 与 `--no-mcp`；改用 `settings.json` 的 `extensions` 负向名单逐个关掉其他内建扩展（`llama.cpp`、`codemode`、`tool-search`、`ide-tools`、`git-tools`、`internal-docs`），保留 `mcp`，同时用 `--exclude-tools web_search,web_fetch` 关掉联网工具，保证两次运行带的工具一样。题目不带服务器时启动参数与之前逐字相同，旧成绩仍可比。
- 开跑前执行 `kiana mcp list --json` 检查每个服务器是否连上、暴露方式是否为 `direct` 以及工具数量；任何服务器连不上、缺失或状态不对都抛 `McpInfrastructureError`，不执行主运行命令（不产生模型请求），`harbor_receipts.py` 把该异常映射为 `infra_error`。
- `KIANA_MCP_ONLY_TOOLS=1`（`run_differential_harbor.py --mcp-only-tools`）追加 `--no-builtin-tools`，只保留扩展/MCP 工具，关掉读写文件和 bash 等内建工具。
- 题目断网（Harbor 的 `network_mode != public`）时，Harbor 调用 `set_web_tools_disabled(True, ...)`，适配器记录该策略并写入 metadata；联网工具已被排除。
- 带服务器时，metadata、`diagnostics.json`、`session.json` 步骤记录与 `harbor_receipts.py` 回执记录 `mcp_exposure`、`mcp_server_count`、`mcp_tool_count`、`mcp_only_tools`、`mcp_servers`（每个服务器的状态、工具名与模型可见名）和 `web_tools_disabled_by_policy`；预检失败时另有 `mcp_error`。`run_differential_harbor.py` 的 manifest 记录 `mcp_exposure`、`mcp_only_tools` 与每道题的 `task_mcp_servers`。默认暴露方式（#432）的对照另行安排。

## 15. Harbor 轨迹格式改为 ATIF（#485）

（#485，最后核对 2026-12-27）

`evals/adapters/harbor/kiana_agent.py` 现在把 `agent/trajectory.json` 写成 Harbor ATIF（`ATIF-v1.8`）并用 Harbor 的 `Trajectory` 模型校验，`capabilities.atif=True`；旧自家格式改名保留为 `agent/kiana-trajectory.json`。转换、压缩/多步/Work 子轨迹/坏尾行的具体规则和补转脚本 `evals/tools/convert_trajectory.py` 的用法见[验证页的 Harbor 轨迹格式一节](../12-validation.md#harbor-轨迹格式atif-485)。

---

本页只描述已核实的证据现状与不可比边界，所有状态与链接均通过仓库 Wiki 检查。
