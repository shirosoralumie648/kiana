# Kiana 普通会话、Work 与委派的配对消融（已离线预登记）

启动条件为正式 900 个席位完成对账并封存。登记时已知三方主测的部分结果，消融尚无任何试次。新实验单独建账，按冻结题集全取，避免按已知成绩选题。同一主会话关闭原生委派时，估计 Work 对任务切换和工程交付的影响。启用 Work 后，再估计开放原生委派对交付的影响。[主计划 §2、§7](../../../../docs/plans/plan/KIANA-CODEX-CLAUDE-CODE-EVAL.md)

| 条件 | 同一份 Kiana CLI 的设置 | 配对用途 |
|---|---|---|
| 普通会话，禁委派 | `KIANA_CONTINUITY_WORK=0`，不发 Work 命令。使用下面的基础工具并加 `--exclude-tools task` | 单主会话基线 |
| Work，禁委派 | `KIANA_CONTINUITY_WORK=1`，每个逻辑任务创建一次 Work，恢复时使用原 ID；基础工具及排除项同上 | 与普通会话配对，估计整套 Work 上下文机制的增量 |
| Work，允许按需委派 | Work 身份策略同上。在基础工具列表追加 `task,task_send,task_wait,task_interrupt,task_resume`，移除 `--exclude-tools task` | 仅工程题。与上一行配对，估计允许委派的增量，保留模型选择零次委派的试次 |

基础参数为 `--provider eval --model "$MODEL" --thinking high --session-id "$SESSION" --permission-mode bypass --no-extensions --no-mcp --no-memory --offline --output-format json -p --tools read,bash,edit,write,grep,find,ls`。每试次独立工作区、HOME 和主会话，每个用户事件启动新 CLI，普通与 Work 两臂均恢复同一个主 session ID。Work 臂使用 `/work create`、`/work use <id>` 和 `/work focus`；切换时 A、B 各有一个 Work，工程题仅一个。独立的臂配置适配器在同一个冻结 NativeClient 上追加 CLI 参数和环境变量，复用其创建、恢复及 Work 焦点回执验证。源码会把对 `task` 的排除扩展至整个委派工具族。保留 Bash 可运行工程测试，因此“禁委派”指 Kiana 原生工具边界；另起模型进程或无法归属的网关请求须标为协议偏离。[CLI 工具配置](../../../../crates/kiana-coding-agent/src/cli/args.rs#L1275) · [委派排除](../../../../crates/kiana-session/src/agent_session/session_init.rs#L38) · [Work 开关](../../../../crates/kiana-session/src/continuity.rs#L276) · [身份恢复](../../../tools/native_work.py#L58)

**固定模型、上下文和预算。** 两个独立层为 `workbuddy/deepseek-v4.1-flash`、`workbuddy/glm-5.3-flash`。同层所有臂复制相同的 provider profile。声明上下文均为 1,000,000 tokens，输出上限分别为 128,000 和 131,072。各 CLI 显式附加同一 `--config-json '{"compaction":{"enabled":true,"reserveTokens":16384,"keepRecentTokens":20000},"background":{"maxConcurrency":8}}'`；使用隔离配置且无模型级压缩阈值覆盖，固定 `KIANA_CONTINUITY_BACKGROUND=1`、`KIANA_BACKGROUND_CONCURRENCY=8`。Work 可改变注入内容与实际压缩时点，两者都是待观察结果。主控固定 high，原生子代理另建 Agent，初始 `thinking_level: None`；逐请求核对实际档位，按需委派臂只解释为包含子代理自身推理与上下文策略在内的整体效果。冻结源树、镜像、CLI、驱动、模型表、配置、事件、检查点策略及独立 grader 的 SHA-256。使用相同网关与资源，工程 5,400 秒、切换整组 900 秒，沿用冻结检查点和同一墙钟起止，不另加累计 token 上限。[模型表](../../../adapters/harbor/gateway_models.json) · [压缩默认值](../../../../crates/kiana-config/src/settings/defaults.rs#L262) · [压缩触发](../../../../crates/kiana-session/src/agent_session/compaction.rs#L289) · [子代理初始状态](../../../../crates/kiana-session/src/subagent/runner.rs#L236) · [切换](../../work-switch/formal/run_matrix.py#L139) · [工程](run_matrix.py#L89)

**并发解释。** 后台最多八个槽位由各臂共享同一配置，前台委派走另一条执行路径。工程第三臂估计开放原生委派工具的整体效果，包含零次、串行多次与并行使用。实际子代理数、重叠时段和子代理思考档位从记录提取，记录不完整时记未知。主控加恰好一个 worker 需要额外的独立约束，将来另行预登记。[前后台分流](../../../../crates/kiana-session/src/subagent/task_tool.rs#L485) · [子会话工具](../../../../crates/kiana-session/src/agent_session/subagent.rs#L37)

**分母、终点与复核。** 切换全取正式 12 组 × 两种事件顺序 × 两个模型 × 三次重复 × 两臂，共 288 席。工程全取 NetworkX、TinyDB、DiskCache、Click × 两个模型 × 三次重复 × 三臂，共 72 席。冻结任务、模型、事件顺序、重复号和臂对应的 trial ID，按重复轮换臂序。工程主终点为按时完整通过独立 grader，超时已交付补丁和分项通过数另列；切换主终点为冻结策略下整组通过，另列 A 恢复、各阶段成绩及两臂各自的串行减交错差。各模型分别报告计划分母、完成数、原始胜平负和按任务等权的配对差，两臂三次重复齐全才纳入该题配对。有至少两题时按题有放回配对重采样 5,000 次，随机种子 20261201，以 2.5% 和 97.5% 分位数给出区间。逐次保留工具清单和调用、Work/父子会话与 run ID、worker 数和重叠区间、压缩事件、逐请求模型/思考档/用量及与时间戳关联的原始验收。缺证、协议偏离和公共故障均保留原席位并单列，实际发生委派的子集仅作描述。并行峰值需要完整起止记录，缺失记未知。[父子身份](../../../../crates/kiana-session/src/subagent/transcript.rs#L30) · [压缩事件](../../../../crates/kiana-session/src/agent_session/compaction.rs#L623)

## 执行清单与复现

机器清单将两份主测 ledger 中 144 个切换 Kiana 身份和 24 个工程 Kiana 身份展开。每一席保留源 `primary_trial_id`，另有独立 `trial_id`、实际模型、事件顺序、轮次、臂位置与结果子目录。同一组的各臂按清单次序逐一派发。切换从主测的 72 个「题 × 模型 × 轮次」区组沿用两种事件顺序，再按「主冻结题序号 + 模型序号 + 事件顺序序号 + 轮次 − 1」对两臂循环移位，各臂各有 72 次排第一。工程同理，三个重复内每臂在每个位置各出现一次。各索引从零开始，轮次从一开始。源 trial 只用于配对，全部 360 席另行生成回执。[机器清单](ablation/registration.json) · [计划生成与校验](ablation/register.py)

底图沿用两轨相同的 Docker image ID。运行前以此 ID 检查容器内 CLI 的版本与 SHA-256，预期为 0.1.0 与 `5831252c38bbb261a8b1a7160a6157f8ba3914d3a0a59da0ec51403754402290`。本次离线重算使用同 SHA 的本机发行二进制。生成器会复核两份主测计划、工具快照、16 道题的种子树和 grader、切换事件与工程题面及对照；工程另保留固定上游 commit 和归档摘要。两轨各自冻结的 NativeClient 仅在复制符号链接的策略上有差异，本次统一使用工程主测留存的版本，并检查全部切换种子没有符号链接。各臂共用同一模型表（SHA-256 为 `88ca200ff44d97584608ab4c209ac7e6cc071d958f8637da45224702909fdbcd`）。[臂配置与会话适配](ablation/arms.py)

从仓库根目录运行以下两个离线命令，可逐项复核登记和执行回归。第一条默认读取 `/data/kiana-evals` 的已冻结主测输入和 `/data/cargo-target/release/kiana`，可用 `--data-root`、`--binary` 指向等价副本。初始登记使用 `--freeze`，会拒绝覆盖已有清单。离线入口只读主测计划、原题、工具与对照，生成或校验清单，不派发工作。

```sh
python3 -B evals/suites/engineering/heldout/ablation/register.py
python3 -B -m unittest discover -s evals/suites/engineering/heldout/ablation -p 'test_*.py'
```

正式 900 席对账封存后，消融成果须落在独立的 `/data/kiana-evals/counterfactuals/kiana-work-ablation-v1/{switch,engineering}/<trial_id>/`。按身份关联独立的 `kiana__<trial_id>` 网关旁路记录。切换原检查点函数会按产品名生成通用交互标签，后续封存应使用本登记的臂身份及实际 CLI、会话和 Work 回执记录交互条件。模型执行前还须在调度端核验主测封存、底图内二进制和证据采集；这些检查与本次离线登记分阶段完成。
