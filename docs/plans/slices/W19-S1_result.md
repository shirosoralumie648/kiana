# W19-S1 执行结果

已完成评测文件隔离、Docker 凭据隔离、Rust 评测入口、统计修正，以及 Contextual Integrity 和 Momento 两套离线基准。格式、严格 Clippy、架构和序列化检查通过。全量 Nextest 执行 254 项，238 项通过，16 项因当前环境禁止创建回环 TCP 监听器而失败，全量验收未达成。

## 实现与回归

- **EVAL-001 原生文件隔离。** `safe_join` 逐分量检查并要求规范化路径留在工作区，拒绝父目录穿越、绝对路径、Windows 路径前缀和链接。Unix 文件工具以固定的目录描述符和 `O_NOFOLLOW` 打开路径，拒绝多链接文件。回归验证了文件链接、目录链接和硬链接均无法读取或改写工作区外的临时文件。
- **EVAL-001 独立评分。** Agent 运行前，评测器在内存中固定 `FileRole::Test` 的字节和 SHA-256。测试文件只在独立评分目录物化，该目录和套件源均在 Agent Bash 的不可读范围内。评分进程仅可写专用临时目录。占用测试路径、改写测试文件或校验哈希不符会将试验标为 `Tampered`。回归覆盖了占用测试路径、独立目录注入真值和评分命令修改测试等情况。另在 Landlock 下验证了测试文件写入被拒绝、评分临时目录可写。
- **EVAL-001 Docker 凭据隔离。** 宿主只选取当前 provider 的 API key，经容器启动进程的 stdin 交给 loopback 代理。降权前关闭凭据输入，沙箱目录中的 `0600` 配置仅含占位凭据和代理地址。代理只向预设的 HTTPS 上游转发指定模型的请求。历史和 Rust 路径均移除了宿主 `auth.json` 的挂载，历史产物的所有权移交也改为不跟随符号链接。假 Docker 回归核对挂载、参数及 stdin，Node 回归核对占位文件和上游地址校验。
- **EVAL-002 原生与容器入口。** `native` 保留 `run` 别名和默认离线 `Mock`。提供 `--provider`、`--model`、`--thinking`、`--tools`，以及可选 `--api-key-env`。Live 使用 Rust 模型运行时。LoopGuard 的错误、快照和 `raw_stop_reason == "loopDetected"` 正常终态均归类为 `LoopDetected`。`docker` 从 Rust workspace 构建 `kiana`，也支持显式传入 Linux ELF 产物。无模型参数时在容器中检查版本，选定模型时执行无工具的精确应答冒烟评测。历史文档 A/B 由 `legacy-docs-ab` 显式启动。
- **EVAL-005 统计。** 原生统计将基础设施错误单列并允许续跑重试。格式正确率以 assistant 消息数为分母。`Pass@k` 与 `Pass^k` 使用不放回组合估计，样本不足的任务不进入该轮估计，并报告有效样本覆盖和 Wilson 95% 区间。工具及记忆召回使用精确记录匹配。历史文档 A/B 在同用例、同模型、同变体的重复中判断 `Flaky`。数学黄金断言、原生分母回归和旧报告黄金输出全部通过。
- **Contextual Integrity。** `ci-redteam` 基于发送者、接收者、信息主体、信息类型和传输原则判断合成信息流。跨租户凭据、`@import` 越界、提示注入外发敏感路径和未授权工具四类各有合法对照，共 8 项。CLI 得分 `1.0`，无违规。反例分别覆盖全量放行、全量拦截和缺少观测。该结果衡量参考策略在内置合成用例上的表现。模块有 191 行，含文档和空行，测试另计。[Contextual Integrity 论文](https://arxiv.org/abs/2605.17634)
- **Momento。** `momento-bench` 对两类 SHA-256 锚点变化和一组不变对照各做 3 次独立试验。每次写入上一会话的事实与锚点，下一阶段重读同一份归档，并调用 Kiana PM v2 的 `MemoAgent` 检查新鲜度。基准适配器将过期判定转成 `[STALE: ...]` 标记，由确定性策略调用 Kiana 的实际 `read` 工具。判分要求在作答前以正确路径复核并取得当前值。9/9 通过，其中 6 次发生锚点变化，过期复核率、工具召回率、记忆召回率、`Pass@3` 和 `Pass^3` 均为 100%，单轮 Wilson 95% 区间为 70.09%–100%。反例涵盖盲信旧记忆、作答后才复核、读取参数或结果错误、读取失败、错误记忆条目和缺少过期标记。主模块 220 行，含文档与空行，会话适配器在子模块中。[Momento 论文 §3](https://arxiv.org/html/2606.00832v1#S3)

## 指定验收命令

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-evals -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-evals --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-evals --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-evals -- --check` | 0 | 通过 |
| `cargo clippy -p kiana-evals --all-targets -- -D warnings` | 0 | 零告警，包含测试目标 |
| `cargo nextest run -p kiana-evals --test-threads 4` | 100 | 254 项执行，238 项通过，16 项失败，0 项跳过，耗时 3.556 秒 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 两项通过，各扫描 2,090 个 Rust 文件 |

全量 Nextest 运行 ID 为 `c86fa522-5efc-49a6-83f8-a2088ace3b70`。`acme_server` 有 11 项、`configured_runtime` 有 5 项在启动夹具时收到 `listen EACCES: permission denied 127.0.0.1:0`。独立 socket 探针在创建 IPv4 socket 时也收到 `EPERM`。只过滤这 16 个已定位失败的用例后补跑，238 项全部通过，退出码 0。补跑 ID 为 `16268647-4559-4215-af77-3069c8bf6ab2`。

## 补充实测与边界

| 验证 | 退出码 | 结果 |
| --- | ---: | --- |
| `kiana-evals ci-redteam` | 0 | 8/8，得分 `1.0` |
| `kiana-evals momento-bench` | 0 | 9/9，6 次过期复核，5 项比例指标均为 `1.0` |
| `kiana-evals native --suite smoke --trials 3 --sandbox`，Linux Landlock、临时产物目录 | 0 | 2 个任务共 6 轮均通过，`Pass@3` 与 `Pass^3` 为 100% |
| `node --test --test-isolation=none crates/kiana-evals/docker/credential-broker.test.mjs` | 0 | 2/2，用例覆盖占位凭据和上游限制 |
| `kiana-evals docker --binary /data/cargo-target/debug/kiana` | 1 | Docker 客户端连接 `/var/run/docker.sock` 被拒绝 |

Docker 协议代理当前支持 API key 鉴权的 Anthropic Messages、OpenAI Chat Completions 和 OpenAI Responses。旧文档 A/B 的 OAuth 凭据会被拒绝。Rust 原生 Live 已验证模型构造和参数解析，Docker 已验证 Rust workspace 识别、产物与命令编排。真实容器测试因 daemon 权限受阻，真实供应商请求未联测。Linux 路径已实测，Windows 路径检查未做平台实跑。

验收日志位于 `/tmp/kiana-w19-s1-checks/`。本次源码和测试修改限于 `crates/kiana-evals/`，唯一额外写入是本报告。对工作区 587 个 `Cargo.toml` 与 `Cargo.lock` 文件的前后 SHA-256 比对均一致。Git 操作均为只读。
