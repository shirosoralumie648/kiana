# SWE 正式镜像的两题预取实测

`$KIANA_EVALS_DIR` 指向本地持久化评测数据根目录。运行复核命令前，将 `KIANA_EVALS_DIR` 设为保存这些原始回执与工件的目录。

**可将未来两题的已压缩 OCI blobs 提前保存在 `/data`，在任务轮到时再载入 Docker。** 试验主机为 Docker CLI 29.1.3，后端为 containerd snapshotter，镜像目录在根卷的 `/var/lib/docker`。测量时根卷可用 12.54 GiB，数据卷可用 84.33 GiB。Docker schema-2 与 OCI v1 的两个独立微型归档均成功 load，原 manifest 的 `仓库@sha256` 可以直接 inspect。只在 OCI index 登记 canonical digest 的第三个归档也成功，删除这一引用即可回收合成镜像。真实大镜像的完整下载、传输时间和加载峰值仍待运行验证。[主机与匿名网络测量](evidence/ghcr-prefetch-probe.json)

| 两个冻结的 NodeBB 镜像 | 首份 manifest 往返 | 压缩层 | 非零偏移范围 | 含 HTTPS 建连速率 |
|---|---:|---:|---:|---:|
| `4327a09d`，manifest `462fdee4…` | 2.763 秒 | 23 层，818.63 MiB | 2 MiB，HTTP 206 | 0.402 MiB/s |
| `84dfda59`，manifest `6a20a96f…` | 2.443 秒 | 23 层，898.44 MiB | 2 MiB，HTTP 206 | 0.336 MiB/s |

两份 manifest 的原始字节均与冻结 SHA-256 相符。两个范围均起始于 4 MiB，服务端确认了起止位置与完整 blob 长度。总共读取 4,203,727 字节。两题只共享一个 32 字节的层，所需压缩层约 1.677 GiB，另加 manifest 和 config。短连接测量不能直接推算大对象带宽。主机另有一次普通 Docker pull 重试仅用 85.7 秒。可节省的关键路径时间取决于提前量与镜像准备是否重叠，首次全量运行仍需对比墙钟。[限量探针](../../../evals/suites/swe-pro/probe_prefetch.py)

## 离线缓存和派发接入

独立工具限原 60 题，每个窗口可指定一到两题。它用匿名 GHCR 公共令牌，仅向固定仓库发送认证，跟随 GitHub 官方 blob 主机重定向时剥离认证，不读 Docker 登录配置或代理凭据。下载保持单路并发，支持中断文件的精确 Range 续传。每个成果必须通过冻结 manifest、压缩大小、config 平台、各层摘要验证。默认压缩缓存上限 4 GiB，数据盘至少保留 20 GiB。轮换只删除这个有格式标记的缓存内部、已离开窗口的摘要文件。第一题验证完成后即可读取，第二题仍能继续预取。[缓存与归档实现](../../../evals/suites/swe-pro/prefetch.py) · [离线回归](../../../evals/suites/swe-pro/test_prefetch.py)

1. 在源任务仍执行对照或候选、两道目标题尚未派发时使用 `python3 -B evals/suites/swe-pro/prefetch.py fetch --task <原正式题号一> --task <原正式题号二>`。预取会检查固定清单和实际队列，只写数据盘。目标开始派发而其下载尚未完成时，生产者放弃该次窗口工作，保留可续传文件。
2. 下次启动主调度器或恢复调度器时，在既有命令中附加 `--prefetch-cache $KIANA_EVALS_DIR/oci-prefetch-v1`。参数默认为关闭。当前任务保有派发锁，登记镜像归属并通过双盘空间检查后，调度器按题号和冻结 manifest 校验窗口，流式导入摘要寻址的 OCI 归档。生产者与 Docker 都须正常退出，且 Docker 对原官方摘要的 inspect 必须返回同一 RepoDigest、Linux/amd64 及有效镜像 ID。该步骤不会在根卷暂存大型 tar，Docker 内容库和解包层仍使用根卷。[主调度入口](../../../evals/suites/swe-pro/run_suite.py) · [恢复入口](../../../evals/suites/swe-pro/recover_queue.py) · [消费与精确摘要检查](../../../evals/suites/swe-pro/cache_import.py)
3. 单题工作目录的 `cache-import/attempt-*.json` 记录缓存窗口 SHA-256、两端退出码、导入时刻及精确摘要核验。已就绪标记与冻结记录不一致、归档损坏、流失败或无法确认摘要时，调度器再查磁盘余量并按原规则向官方仓库拉取。原 `image-pull/attempt-*.json` 只计官方拉取。若此前有可重试的官方故障，实际成功的缓存导入会记录该次官方回执的 SHA-256，后续恢复可据此辨认故障的解决时间和方式。先前回执保留，后来的新官方故障仍按原额度计数。[拉取与恢复准入](../../../evals/suites/swe-pro/pull_retry.py)
4. 已有本地对照且未通过、没有可复用的有效对照，又未显式请求重试时，调度器直接返回 `control_review` 并执行原有归属清退。对于主机上旧调度器重启后又花 397.6 秒拉取镜像的 NodeBB `00c70ce7`，这会避免为同一份待复核的对照再次获取镜像。通过的本地或外部对照仍可复用，明确重试时增加新的对照回执。[缓存及对照分流回归](../../../evals/suites/swe-pro/test_cache_import.py)

对 SWE-Pro 目录运行 `python3 -B -m unittest discover -s evals/suites/swe-pro -p 'test_*.py'`，本次 64 项全部通过。微型合成镜像的导入兼容性和匿名网络测量已在主机验证。真实题目的压缩缓存导入耗时和导入期间根卷峰值需从首次启用该参数的派发实测。
