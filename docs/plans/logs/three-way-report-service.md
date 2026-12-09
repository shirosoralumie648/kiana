# 三方评测报告的刷新与恢复

正式报告由用户级 systemd 服务 `kiana-eval-reports.service` 运行。服务读取评测登记、回执、评分与用量证据，发布派生表。2026 年 12 月 1 日北京时间 20:03:26 服务恢复。21:52:22 在上一轮发布结束后重启报告进程，以每五分钟更新工程委派观察。当时的新主 PID 为 3210514。当前所有者的 PID、系统启动 ID 和进程启动时刻见[所有者记录](/data/kiana-evals/reports/observers/owner.json)。

| 周期 | 发布内容 |
|---|---|
| 60 秒 | 依次生成 900 格正式账本、健康采样、用量和配对分析、中文摘要。96 格 high 校准与档位附表独立刷新。 |
| 5 分钟 | SWE 成绩单、工程工件成绩单、108 个工程席位的原生委派观察、正式 / 校准 / 档位请求复核、活动总用量账。 |
| 15 分钟 | 432 格切换阶段、72 格保留工程独立审计、Pydantic 档位、CLI 原生镜像身份。 |

每次计算启动新的 Python 解释器，读取当时的分析代码。各组独立运行。一个组超出周期时等本次结束，再进行下轮。正式账本或用量发布失败时，保留上次成功的下游摘要。各表记录独立快照时间，摘要还核对用量、配对表和正式账本的 SHA。所有者持有整个服务生命周期的排他锁，单项运行日志和最近状态写入[观测目录](/data/kiana-evals/reports/observers)。

12 月 2 日 00:42:50（北京时间）开始，`kiana-eval-swe-grade-clocks-dec02.service` 旁听 SWE 原补丁评分容器的 Docker 启动与退出事件。采集器核对官方镜像、试次、原补丁及只读挂载，并核实启动命令正在向该原次的评分日志写入。发布时再核对日志、评分结果、退出码和文件摘要。首个取得完整事件的试次是 element-web 首题的 GLM / Codex，评分容器运行 101.39 秒。容器创建和事后的日志复制不计入这段时间。此前缺少事件的试次保留未知。00:50:51 重新加载采集器后，原启动记录与 Docker 留存的退出事件核对一致。[只读采集器](../../../evals/tools/swe_grader_clock.py) · [首份原容器计时记录](</data/kiana-evals/reports/swe-original-grader-clocks-v1/trials/0efdc9cf4b13b322b4b7fc5d610917c0c64f9028d3bfd07650f530baa34c55a7/ff01c178a805e89121bc7139f56d56c4d54e8b4a718483876bc1fbb4894e701d.json>) · [分阶段用时](three-way-formal-usage.md#原生交互实际运行与独立验收耗时)

独立服务 `kiana-eval-post-dask-claims-dec01.service` 等待 DVC、Dask 两份 18 席原矩阵与原补丁评分复核结束。随后以首批终答清单的 SHA-256 核验 36 个原始身份，封存新增的匿名终答及最终官方评分。首批已判读文本通过原试次 ID 和文本摘要复用。新文本由两位独立评审判读，原席证据或已知评分出现冲突时保留现场供核查。[首批终答与成绩](three-way-public-delivery-claims.md) · [增量取证说明](three-way-public-delivery-evidence.md)

查看当前身份、各项原始输出的路径和时间，以及真实活进程：

```sh
systemctl --user show kiana-eval-reports.service -p ActiveState -p MainPID -p ExecMainStartTimestamp
python3 -B evals/tools/report_watch.py status
journalctl --user -u kiana-eval-reports.service -n 40
```

服务已存在时，使用 `systemctl --user restart kiana-eval-reports.service` 重启。新建用户会话或宿主重启后，如同名单元已消失，可从仓库运行下列命令注册。服务脱离终端，遇进程异常由 systemd 重启。

```sh
systemd-run --user --unit=kiana-eval-reports --property=Restart=on-failure \
  --working-directory=/home/ctyun/code/kiana \
  /usr/bin/python3 -u -B /home/ctyun/code/kiana/evals/tools/report_watch.py serve
```

`plan` 打印确切子命令和周期。遇仍在运行的旧脚本时，服务检查 Python 入口与发布目标，避免并发写同一报告。原先从标准输入启动并处于休眠的脚本需要宿主先核验所有权，在 `serve` 后逐角色传 `--external ROLE=BOOT:PID:START`。其中 BOOT 为当前 Linux boot ID，START 为 `/proc/PID/stat` 的第 22 字段。旧进程退出或 PID 被复用后，服务自动接手该角色。

CLI 漂移核对两份冻结登记、原始二进制摘要凭据和本地 Docker 镜像标签的实际 ID。服务同步调用只读的网关元数据采样入口。采样器先检查存档时间，达到间隔后才向既有网关执行 GET /v1/models，记录两模型的六个配置字段。报告分别保存 HTTP 采样状态、原始采集时间、SHA 和 35 分钟新鲜度。观测时间过期意味着当前配置未知。原生 CLI 状态和原始 GET 历史分别存于[最新镜像核验](/data/kiana-evals/reports/native-cli-image-observation.json)和[网关元数据观测](/data/kiana-evals/reports/gateway-metadata-observations.jsonl)。

[统一入口](../../../evals/tools/report_watch.py) · [专项回归](../../../evals/tools/test_report_watch.py) · [正式摘要](three-way-summary.md)

## 正在运行的评测进程

SWE 正式队列的两个原协调器及当时仍在运行的四个宿主子进程，已由宿主用户级 `kiana-eval-swe-coordinators-dec01.scope` 接管。接管前后分别检查了 PID、启动时刻、父子关系、会话及原调度锁。两个协调器持续持有原锁，原生 CLI 继续在各自的 Docker 容器内工作。该 scope 独立于桌面终端，其生命周期取决于成员进程。进程异常退出后的判定依据仍是原协议、候选目录、旁路和回执。[接管前登记](</data/kiana-evals/jobs/swe-coordinator-scope-dec01/intent.json>) · [接管后逐进程记录](</data/kiana-evals/jobs/swe-coordinator-scope-dec01/complete.json>)

| 用户级单元 | 当前职责 |
|---|---|
| `kiana-eval-swe-prefetch-dec01.service` | 在数据盘准备排在前面的两份 SWE 官方压缩镜像，保留 20 GiB 可用空间，窗口上限为 4 GiB。 |
| `kiana-eval-swe-candidate-events-dec02.service` | 按原候选席位保留 Docker 启动、内存耗尽及退出事件，便于追溯容器自动移除后的异常。 |
| `kiana-eval-final-publication-dec02.service` | 每四分钟检查原 900 席封存与 360 份消融回执。齐备后复核、出版最终报告并退出。[等待记录](/data/kiana-evals/jobs/formal-then-work-ablation-dec01/final-state.json) |
| `kiana-eval-swe-public-rechecks-dec01.service` | 根据上游任务声明、原无网双对照及候选派发记录，核查是否需要在上游声明的公开评分环境复验。 |
| `kiana-eval-dask-continuation-dec01.service` | 按原计划运行 Dask 恢复时尚未派发的七个试次。 |
| `kiana-eval-dask-grade-review-dec01.service` | 在原补丁和评分失败原因得到确认后独立重评。 |
| `kiana-eval-dask-publish-dec01.service` | 从原始回执、补丁和具名测试核对 Dask 全部 18 个试次，再发布终表。 |

可以使用 `systemctl --user status kiana-eval-swe-coordinators-dec01.scope` 查看当前进程树，使用 `systemctl --user list-units 'kiana-eval*'` 查看同轮服务。每份成绩仍以该试次的原始回执和独立验收为准。

候选容器事件自 12 月 2 日北京时间 02:21:45 起保存。首批为 Element Web `923ad432` 的三个 GLM high 原生 CLI。采集器用正式协议、试次 ID、工作区和 home 挂载、镜像、原生程序、模型参数、资源限制与网络确认归属。每个事件关联容器 ID 和 Docker 的纳秒时钟。容器级 OOM 表明该内存组发生过内存耗尽，确认内核终止了哪个进程还需查阅内核日志。采集开始时已自动移除且缺少可绑定启动记录的容器会留作未知。[采集器](../../../evals/tools/swe_candidate_events.py) · [按原试次归档的事件](/data/kiana-evals/reports/swe-original-candidate-events-v1/trials)

最终出版服务于 12 月 2 日北京时间 02:32:54 启动。可运行 `python3 -B evals/tools/three_way_final.py --data-root /data/kiana-evals` 读取缺少的输入或复核已出版的报告。封存门槛为已核验的原 900 席主账和全部 360 条消融终态回执。报告允许合法终态保留不可判或计量未知。包内包含机器表、360 条逐席消融分析、价表，以及带摘要和复算说明的分析源码 ZIP。来源文件改变或既有包与复算内容冲突时，服务保留原包并在状态文件记录原因。[最终出版器](../../../evals/tools/three_way_final.py) · [等待与复核状态](/data/kiana-evals/jobs/formal-then-work-ablation-dec01/final-state.json)

## 运行途中如何核对用量

从三条轨道、两个模型、三款 CLI 的 18 个组合各取一份有请求留存的终态试次。每组选择已有计量请求数最少的一席，共 262 个实际请求。在临时目录解开该次复核使用的分析源码 ZIP 后，用仅加载随包源码与依赖的新 Python 进程逐席复算。18 份计量结果与工作树版本逐字节一致，重打源码 ZIP 的 SHA-256 也与原件一致。[18 份试次的来源与复算摘要](/data/kiana-evals/reports/three-way-analysis-replay-smoke-v1.json) · [与该次记录摘要一致的源码 ZIP](/data/kiana-evals/reports/three-way-analysis-replay-smoke-v1-source.zip)

候选仍在生成时，计量器核对扫描开始时已有的请求文件。已验证的部分计入当期下界，扫描期间才到达的端点记录留待下一轮。原生 SWE 试次还须核对候选配置、会话、模型路由和已有的请求端点。12:58 UTC 的一次复算中，Claude Code 的 32 个请求均可计量，Kiana 的 19 份请求正文中有 18 个可计量，第 19 个当时尚缺端点证据。

Dask 的 GLM / Codex 第二轮展示了另一种时间差。正式账本采样时原生回执还是 `running`，在用量采样前已更新为 `submitted`。复算旧回执 SHA、核对原补丁和实际请求地址后，296 个请求可归回同一原试次，合计 36,181,467 个逻辑 token，网关估价下界为 1.3343 美元。用量归属和交付评分各自采证。两次复算、用于核对旧回执的原快照及其文件摘要均已保留。[复算档案](</data/kiana-evals/reports/usage-reconciliation-20261201/index.json>) · [最新整场用量账](three-way-campaign-usage.md)
