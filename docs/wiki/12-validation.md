# 验证矩阵与产品验收

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | Rust/JavaScript/Python 检查、集成场景、真实渠道证据和发布验收界限 |
| 负责维护者 | 变更所属 crate 维护者；门禁由 `scripts/` 与 `.github/workflows/` 维护者负责 |
| 最后核对 | 2026-12-27，核对终端回归入口和当前账号服务 |
| 权威性 | 测试结果需绑定当前代码树和运行证据；不以旧报告替代当前结果 |

查看 [v0.1.0 发布核验](13-release-and-compatibility.md#首版发布记录)可找到标签与测试结果。要复查新构建的通过数和重试数，见[门禁记录](#gate-记录当前快照)。

## 核对 Wiki 计划与当前功能

新增计划时，在同一段、同一列表项或同一表格行标明“最后核对 YYYY-MM-DD”。以北京时间的日历日为准。缺少日期、日期无效或晚于当天会使检查失败。超过 30 天会列为需复核，CI 仍可通过。历史快照目录 `docs/wiki/reference/implementation/` 不参与检查。

```sh
python3 -B scripts/test_check_wiki_status.py
python3 -B scripts/check_wiki_status.py --inventory --output target/gate-check/wiki-status.json
python3 -B scripts/check_wiki_status.py --output target/gate-check/wiki-plans.md
```

第一份清单保留状态词命中的段落及行号，包括示例和普通叙述，供维护者结合源码逐条核对。第二份只检查标明状态的计划项。`gate-contract` 会在步骤摘要和 `gate-check-log` 附件中提供计划报告。见[本次核对记录](../reviews/wiki-status-2026-12-21.md)和[本机终端切换检查](../../scripts/smoke_gnome_terminal.py)。

## 开发规则和设置清单

`gate-contract` 运行下面两项，都不需要编译。

```bash
python3 -B scripts/check_dev_rules.py
python3 -B scripts/check_settings_lists.py
```

`check_dev_rules.py` 核对 `AGENTS.md` 的长度、教训的证据、例子、检查里写的脚本路径是否存在和适用路径，以及[规则表](maintainer/rules.md)里的每个检查是否存在并且会跑；检查写成 `` `测试文件路径::测试函数名` `` 时还会核对文件里确实有该测试函数（Python 找 `def 名字(`，Rust 找 `fn 名字`），测试改名会让规则表报错指出哪条规则没人守。只有最近提交的浅克隆不核对提交号，会明确说出来。`check_settings_lists.py` 核对 `KIANA_` 变量登记、`kiana doctor --env` 快照和两份配置格式文件，权威测试仍是 `kiana-config::env_registry`、`config_env_e2e` 和 `config_settings_cli`。

仓库根 `pyproject.toml` 配置 Python 检查：`ruff` 管格式和常见错误（先覆盖 `scripts/`），`pyright` 以 basic 档检查 `scripts/check_*.py`、发布脚本和 `scripts/rust_lex.py`；固定版本在 `scripts/requirements-dev.txt`。`scripts/precheck.json` 的快档已接入 `ruff check`、`ruff format --check` 和 `pyright`，机器没装工具时显示跳过，不阻断其他检查；`gate-check` 的 `gate-contract` 会装上固定版本，再跑 `ruff check` 和 `pyright`。格式检查沿用原配置，匹配不到脚本，不能证明格式通过；一次排版并接通检查留给 #831。常见错误检查通过命令指定脚本范围。`sdks/python/` 和 `evals/` 的 Python 文件后续分批接入；#514/#519 合入后再删除编译器已能检查的脚本项并同步更新 R01。

## 检查未使用的依赖和公开函数

CI 的 `usage-report` 任务上传 `unused-code` 附件，并阻止新增未说明的公开函数或未使用依赖合入。在仓库根目录运行以下检查。

```bash
python3 -B scripts/test_report_unused_check.py
python3 -B scripts/report_unused.py --check
cargo install cargo-machete --version 0.10.1 --locked
cargo machete --skip-target-dir --json crates > target/gate-check/unused-dependencies.json
```

`unused-public.json` 的候选项带有 crate、路径、行号和函数名。脚本识别测试中的调用、函数指针和直接 SDK 再导出，跳过声明、注释和字符串。同名函数、宏生成的调用、条件编译、SDK 多层再导出以及仓库外的调用需要人工核对。`cargo machete` 的退出码 1 表示有候选项，2 表示工具运行异常。这两种情况都会让 CI 失败。

确认候选的调用路径后再决定是否删除。测试辅助函数可以放进测试模块。需要保留的公开接口在 [公开函数清单](../../scripts/unused_allowlist.json) 里按路径和名称逐条说明外部用途，同名方法还要写明类型。重复、过期或无理由的记录也会使 `--check` 失败。去掉 `--check` 可以只生成清单。误报的依赖在对应 crate 的 `[package.metadata.cargo-machete] ignored` 里记录，并用注释说明具体的生成代码或功能开关。

## 原生团队工作台

[使用示例](user/work-teams.md)与[架构和验收边界](16-work-teams.md)使用同一组入口。用当前源码构建，保证浏览器测试读取二进制内嵌的页面。`KIANA_PLAYWRIGHT` 指向本机安装的 Playwright 模块入口，`KIANA_CHROME` 可以指定 Chromium 兼容程序。缺少 Playwright 时浏览器用例会显示跳过，不能计为通过。运行隔离试验需要 Linux、bubblewrap 和系统 pytest。

```bash
cargo check --locked --workspace --all-targets
cargo test --locked -p kiana-resources --lib
cargo test --locked -p kiana-resources --tests -- system_prompt_modes::
cargo test --locked -p kiana-session --lib
cargo test --locked -p kiana-session --tests -- task_tool:: acceptance::
cargo test --locked -p kiana-session --tests -- subagent_read_scope:: subagent_nested_authz:: subagent_work_graph:: work_context_projection:: pm_v2_m0_hardening::
cargo test --locked -p kiana-server --lib
cargo test --locked -p kiana-coding-agent --lib
cargo test --locked -p kiana-coding-agent --tests -- personal_home:: work_product_cli:: cli_smoke:: work_matrix_scripts:: u3_terminal::
build_dir=$(cargo metadata --locked --no-deps --format-version 1 |
  python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
export KIANA_TEST_BIN="$build_dir/debug/kiana"
python3 scripts/test_agent_tui.py
python3 scripts/test_agent_preferences.py
python3 scripts/test_interaction_tui.py
python3 scripts/test_terminal_mouse.py
python3 scripts/test_model_catalog.py
python3 scripts/test_work_navigation_tui.py
python3 scripts/test_work_team_tui.py
node --test --test-concurrency=2 scripts/test_work_team*.mjs
node --test --test-concurrency=2 scripts/test_personal_desk_*.mjs
python3 scripts/test_personal_desk_probe.py
node --test desktop/test/*.js
```

运行脚本测试时指定 `KIANA_TEST_BIN` 为刚构建的 `kiana` 的绝对路径。发布清单检查需要 Python 3.11 及以上的 `tomllib`。Linux 代码修复对照测试还依赖 `bwrap` 和 `/usr/bin/pytest-3`，Ubuntu 可通过 `bubblewrap` 和 `python3-pytest` 安装。若测试报告有跳过项，请先看缺失的前置条件。Python SDK 单独按最低支持版本 3.10 测试。

CI 的 `sdk-real-binary` 和 `real-binary-scripts` 在与 Linux 发布包相同的 Ubuntu 22.04 镜像上运行，脚本套件使用 Python 3.12。更换镜像时，先用普通用户执行下面的检查。若出现 `Failed RTM_NEWADDR`，隔离环境连回环接口都未能建立，修复任务尚未运行。请检查主机是否允许在独立网络命名空间中配置回环接口，或换到支持该操作的环境。保留 `--unshare-net`，避免让测试中的代码使用主机网络。

```bash
bwrap --unshare-net --unshare-pid --unshare-ipc --die-with-parent \
  --ro-bind /usr /usr --ro-bind /lib /lib --ro-bind /lib64 /lib64 /usr/bin/true
```

[Agent 终端回归](../../scripts/test_agent_tui.py)分别核对未读和已读文件。未读时，模型收到先读取文件的提示，终端不请求修改审批。已读时，彩色和无彩色终端均显示中文逐行差异。默认拒绝后文件内容不变，也不再请求模型。

终端脚本通过 POSIX 伪终端操控编译后的 Kiana，覆盖原生 Agent、个人 PM 会话和团队工作台。鼠标回归根据最后一帧中可见标签的显示列发送按下、松开和滚轮报告，检查弹窗、审批、缩放、选字及键盘回退。端到端脚本使用临时档案和回环流式接口。它们验证工作流实际调用、权限隔离、项目现场文件写入与独立验收、重启、带教、显式分享、跨界面同步和产物复用。模型回答为可重复的测试数据，不能据此推断在线模型的推理质量。下节的历史模型试验与这些功能检查分开记录。

[中文压缩回归](../../scripts/test_chinese_compaction_tui.py)在终端设置里逐行核对选中标记。切换自动压缩后，检查当前行、命令回显、保存的阈值和开关，同时确认匿名使用数据偏好未变、没有请求模型。

[交互回归](../../scripts/test_interaction_tui.py)使用可暂停的本机流式服务，核对实际收到的消息、顺序和次数。覆盖 Agent 回合结束时的快速发送、补充与排队、切换和分支、文件补全、本地 Git 差异面板的范围切换与草稿保留、单项工具展开，以及 Work 的回复预览、跨栏目草稿隔离、停止和服务拒绝时的恢复。两套界面都验证一次连续排入 16 条消息后，逐条发送且保留另一份草稿。小窗口检查在 36 列、10 行下核对输入框、队列、停止按钮和回复是否同时可见。

### 账号模型目录与请求观测

[模型目录脚本](../../scripts/test_model_catalog.py)使用独立账号目录和本机 HTTP 服务。检查启动、重启、切换密钥、离线恢复、强制刷新及列表为空时的界面。配置示例取自[模型与渠道](user/models-and-providers.md)，执行时将网关地址换成本机地址。验证请求时，分别检查实际访问的路径、档位和工具字段，以及收到回答后显示的用量和推理记录。只查看列表或模型详情时，生成请求数应为零。

[运行时测试](../../crates/kiana-config/tests/gateway_model_catalog.rs)另行验证分页、缓存条件请求、认证失败和凭据切换期间迟到的响应。[Host 测试](../../crates/kiana-host/tests/http_models.rs)通过回环服务核对配置和预检。可独立运行以下两组。

```bash
cargo test --locked -p kiana-config --tests -- gateway_model_catalog:: model_resolver::
cargo test --locked -p kiana-host --tests -- http_models::
```

### PMP 组队与工作包验收

[分工测试](../../scripts/test_work_team_pmp.mjs)使用临时档案、回环流式模型和实际的 Work 进程。测试应覆盖以下行为。

1. 不调用模型也能手动建立团队、列出管理技能和查看分工。单人交付没有额外汇总，多个贡献者只选一个已有成员汇总。
2. 主 PM 和 Sub-PM 分别提出新组与同级交付。两轮建议都必须先保存，检查启动次数为零。重新打开工作台后可以核对并采用有效建议。
3. 退回一项时，只重做这项和受影响的合并交付。工作包简报只含相邻交接，不能修改团队。交付版本变化后旧简报显示过期。
4. 替换人员时核对资料数量、在手数量和下游自动评审独立性。开发者还可运行 `cargo test --locked -p kiana-session --lib staffing_tests`。
5. [项目委派测试](../../crates/kiana-session/tests/task_tool.rs)核对上报中的 `teamProposal` 保留原工作编号，且不会启动 Worker。浏览器和终端用例覆盖从分工列表定位到步骤，再追问和确认交付。
6. 明确选择补充条件时只带入关联的分工，保留独立新请求草稿。删除关联记录后不采纳在途答复。终端与手机确认窗口都可核对直接上游的验收清单，不能出现间接输入的标准。
7. 既有项目交付可在派工前补充并行方案输入。只向项目交出用户批准的版本，保留原权限和本机独立验收，最终报告不能带出执行者私聊。
8. `work_context_projection` 用原有 6,800 token 窗口验证两条短请求确实发送，溢出压缩仍然只带入当前工作。
9. 在浏览器里按住保存后的刷新请求，切换到 Agent Flow，再放行刷新。页面应留在流程编辑入口。保存中按 Esc 打开下一份草稿，原请求完成时不得关闭新草稿。
10. `team flat --stdin` 只接受一份经过核对的分工对象。空输入、超长输入、重复字段、无效 UTF-8、拼接的对象和夹带项目授权的字段都不得写入团队。分工摘要列出的查询命令应能直接读到相应步骤。
11. 用六份独立交付填满四个并发名额。暂停后完成前四份，另两位等待恢复，汇总人等待两份输入。恢复后六份交付各执行一次，汇总请求收到六份内容和验收标准，最终交给用户确认。

### 2026-12-16 组队与协作复核

本次在 `integration-hardening` 的本地工作区分组验证。起点为 `2f2943d6e33ed6531c672db5e6d60bfac4851493` 及已有的未提交改动。环境为 Linux x86_64、Rust 1.99.1、Node.js 26.12.1、Python 3.10.12、Chrome 158、Playwright 1.65.2。表中每组只计一次，不叠加定位问题时的重跑。

| 检查范围 | 结果 |
| --- | --- |
| 内置技能和提示词 | 4 份 `SKILL.md` 通过格式校验。资源库 173 项、系统提示词模式 7 项通过 |
| Rust 单元测试 | 会话 554 项、服务端 99 项、CLI 266 项通过。另将默认跳过的 4 项手动选择器测试分别置于临时伪终端，打开并退出，均通过 |
| Rust 集成测试 | 项目验收、子代理和上下文 63 项，个人工作台及 CLI 44 项通过 |
| 原生团队操作 | 终端 15 项，团队 API 和浏览器 29 项通过。包含六人暂停和恢复、390 像素宽的浏览器视口 |
| 相关功能回归 | 个人工作台 58 项、探针脚本 15 项、编辑器扩展 9 项通过 |

复核中，采用成员带教建议后立刻切页，较晚结束的刷新曾把用户带回成员页。用延迟响应稳定复现后，工作台改为只在原页面仍有效时执行跳转。对保存分工期间新开的草稿也做了相同检查。两项都用真实浏览器和回环请求验证，不依赖固定的延时。

主 PM 组队、Sub-PM 补人、工作包简报和团队助理的实际模型请求分别使用 2、4、2、2 份详细技能。普通成员单聊和无评审的文字交付均为零。逐项核对技能标识和可用工具，确认同一份技能不会重复装入。项目里日常 PM 只用每份技能的第一条操作规则。用相同短消息和工具声明对照估算，四份全文增加约 664 token，改用简短规则后增加约 114 token。数值来自本机的请求预算估算器，随提示词和工具定义变化，不代表模型账单。

用临时空档案导入[用户手册中的分工示例](user/work-teams.md#导入分工建议)，得到两个成员和一个汇总步骤，模型请求和任务数均为零。另用伪终端确认 `--stdin` 不会停下来等人打字。同一份有效 JSON 补空格到 65,536 字节时能保存，多一个字节就拒绝。无效输入不会回显正文或创建团队文件。

项目回归在临时仓库里检查了已有方案的两项补充输入。用户确认前没有工单，项目接到用户改写的方案后，按授权写出 `release.json` 并独立核对 JSON 内容。该实验使用回环服务的固定回答，覆盖派工、权限和交接行为。它没有衡量真实模型的选人质量，也没有使用实体手机。

### 2026-12-15 本机复核

Linux x86_64，Rust 1.99.1、Node.js 26.12.1、Python 3.10.12。在 `integration-hardening` 分支的工作区分组运行，基线为 `2f2943d6e33ed6531c672db5e6d60bfac4851493`，包含本地未提交变更。以下列出各组最近一次完整运行，不计调试重跑。全工作区检查编译所有目标，测试按上面的范围选取。

| 检查 | 结果 |
| --- | --- |
| 三个 Rust 库 | 会话 540、服务 99、命令行 266 项通过。命令行另有 4 项原有手动终端选择器用例标为忽略 |
| 会话集成 | 委派与验收 49 项通过，子代理权限、Work 关系、上下文和 PM 约束 13 项通过 |
| 命令行集成 | 44 项通过，含独立工作台、项目派工、批处理、帮助文本和管理命令 |
| 团队联调 | 12 项伪终端、11 项本机服务和 6 项 Chromium 浏览器用例通过，浏览器含窄屏、跨标签页和同时审批 |
| 原有个人工作台和桌面 | 58 项 Node.js 工作台、15 项 Python 探针和 9 项桌面测试通过 |

全工作区 `cargo check --workspace --all-targets`、架构检查和代码规范检查均通过。三个库的 Clippy 留有一条原有的 `codex_ui/mod.rs:118` 大错误值警告。一次伪终端测试在第八项后收到终止信号，未获得原因。之后两次完整运行均通过，合计数只记一轮。

这些用例可以直接核对三处行为。

- 在终端给已登记的工单授权后，项目执行者可以请求澄清并接收答复。核对期间工单内容变化，旧确认不会启动执行。
- 另一个测试只授权写入临时 Git 仓库的 `report.json`，项目确实写出文件，独立规则核对 JSON 内容后才把通过状态送回团队。
- 同时存在“阅读小组”和“阅读小组 东区”时，查东区进度时，任务摘要只含东区的任务编号和相关状态。团队名称无法解析时不发送这两组的任务编号。

### 两个团队有同名成员时

[成员对话用例](../../scripts/test_work_team.mjs)给 `NORTH` 和 `SOUTH` 建立相同的生活助理模板。两个“行程规划师”都用 `plan` 作为成员编号。每个成员有独立的资料标记。按北、南、北、南的顺序各问十次，第五轮后关闭并重启工作台。每条输入含团队和轮次标记，后接 256 个 `x`。固定回复含对应标记和 256 个 `y`。回环服务记录实际收到的 HTTP 请求体，在完整 JSON 中检查输入、回复与资料标记。

| 当前成员的轮次 | 1 | 2 | 3 | 4 | 5 | 6 至 10，每轮 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 每个团队的请求体字节数 | 1,720 | 2,296 | 2,873 | 3,450 | 4,027 | 4,027 |
| 进入请求的历史问答对数 | 0 | 1 | 2 | 3 | 4 | 4 |

随后只修改北组行程规划师的交付标准，各问第 11 次。北组这次没有带入旧问答，南组仍有最近四组。档案中保留 22 条问答。22 个请求都未包含另一团队的标记。这些数字只衡量请求大小，无法推断模型用量、费用、延迟或回答质量。输入或知识长度变化会改变实际字节数。

同一构建还重新运行了[两个项目交替 40 轮的原有检查](../../scripts/test_personal_desk_context.mjs)，与[前一日的测量](#切换项目时哪些文字真的发给了模型)一致。个人工作台的 40 次请求中没有出现另一项目的标记，第 20 轮和最后一轮都是 8,461 字节。

## 个人工作台和独立 Agent 的本机验证

2026-12-14，Linux x86_64，Rust 1.99.1，Node.js 26.12.1。在 `integration-hardening` 分支的工作区验证，基线为 `2f2943d6e33ed6531c672db5e6d60bfac4851493`。包含本地未提交变更，仅检出该提交无法复现本表。以下结果单列，不能与历史模型渠道验收合并计数。

### 切换项目时，哪些文字真的发给了模型

从两个临时项目出发，在同一档案中分别启动独立 Agent 和个人工作台的 RPC 会话。每个模式运行 40 轮。相册、账单交替各 20 轮，输入带唯一编号。每次都等上一轮 `agent_settled` 后再发送。回环 HTTP 服务以固定格式流式回答，直接记录收到的完整 JSON 请求体长度。每轮核对用户与答复编号。对于工作台，还在完整请求中查找另一个项目的别名，覆盖历史问答之外的已登记项目列表。40 次定向请求均未出现另一别名。

| 方法 | 第 1 轮字节 | 第 20 轮字节 | 第 40 轮字节 | 40 轮合计字节 | 最多带入旧问答 | 含其他项目问答的请求数 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 普通 Agent，实际请求 | 20,863 | 30,933 | 41,533 | 1,247,920 | 39 组 | 39 |
| 独立工作台，实际请求 | 6,341 | 8,461 | 8,461 | 327,840 | 4 组 | 0 |
| 同一工作台请求补回全部历史，本地计算 | 6,341 | 16,411 | 27,011 | 667,040 | 39 组 | 39 |

**在这组固定输入上，工作台的历史筛选让请求体总字节数减少约 50.9%。** 对照组是表中最后一行。它保留工作台当次请求的系统提示、工具、工作摘要及当轮输入。只把筛选后的历史问答换成之前所有成对问答。先核对已选问答内容、序列化字节数和真实请求一致，再计算补回后的长度。此行没有额外调用服务。两种真实模式的工具和提示不同，不能将它们的全部差额归因于上下文筛选。普通 Agent 本来就能利用整个会话，跨项目历史不一定是错误。这里的字节数不含 HTTP 头，不能折算为真实 token、计费、速度或答题质量。个人话题、多人协作、模型推理和复杂代码任务需要另行评估。

### 本地模型实测

[Qwen3-4B 实测、误报复现与复核命令](reference/desk-model-probe.md)单列本地推理、工具执行、项目裁决和自然语言回答。它与下面使用程序控制回复的功能回归分别计数。

[本次六组记录](reference/desk-model-validation-20261214.json)来自同一份 CLI（SHA-256 前 12 位 `96db5471eba8`）。合计 99 次 CLI 模型请求，另有 25 次独立重放。表中各项含义不同，同一次拒收会使多项观察不满足，不能加总为任务成功率。

| 试验 | 模型请求 | 满足的观察 | 结论 |
| --- | ---: | ---: | --- |
| [个人事务、派工和切换](reference/desk-model-probe.md#从用户对话开始)，5 轮与 12 轮上限 | 22 和 24 | 57 / 60 和 58 / 60 | 两次都正确续聊和更正。账单文件三项检查通过，却分别因轮数和 token 上限被拒收。五轮组的独立 Agent 还多答了行号和字段名 |
| [相同任务直接派工和现场规划](reference/desk-model-probe.md#按验收条件调整说明后的派工结果)，5 轮与 12 轮上限 | 18 和 17 | 两组各 39 / 39 | 12 次接单均验收。两阶段清单任务直派用 5 次请求，现场 PM 用 7 次。两次第二阶段规划都收到正确的前置状态 |
| [查阅执行者答复](reference/desk-model-probe.md#把读文件和答对问题分别计分) | 5 | 19 / 20 | 两条路线都读到了编号，只有直接派工按要求答对。只验文件存在不能保证答复内容正确 |
| [修复分页缺陷](reference/desk-model-probe.md#同一缺陷交给本地模型) | 13 | 23 / 23 | 独立 Agent、直派和现场 PM 三条路线都修改了代码，通过公开测试和补充边界检查。只测了一个缺陷 |

### 功能核对

| 验证入口 | 本轮观察范围 |
| --- | --- |
| [会话与派工](../../crates/kiana-session/tests/work_engine/portfolio.rs) | 同名近似别名、并列比较、个人话题与续接、章程变化、旧格式读取、前置依赖、接单中断对账、项目规划和独立验收。对照工作区变化与回执失效 |
| [同一用户切换工作位置](../../scripts/test_personal_desk_delivery.mjs) | 依次请求个人工作台、项目 Work、个人工作台。项目侧模型看到 Project PM 角色和 `task`，没有跨项目派工工具、个人待办、对应的私事及工作台原话。返回管家时有 `dispatch_project`，没有现场提问或项目执行工具 |
| [真实 CLI](../../crates/kiana-coding-agent/tests/personal_home.rs) | 项目登记、私有目录、跨进程恢复、不同 Git 目录并行、逆序提交的依赖图、前置未通过、章程修订和目录重绑 |
| [模型目录](../../crates/kiana-config/tests/gateway_model_catalog.rs) 与 [适配检查](../../scripts/test_personal_desk_adapter.mjs) | 目录身份切换、无权访问后失效、临时故障回退。三种 API 分别更改两组兼容设置，对照运行时诊断与网关收到的输出上限、工具和流式字段。诊断本身没有请求模型 |
| [工具和设置](../../scripts/test_personal_desk_adapter.mjs) | 用真实 Agent 读取临时文件，先验证默认行号，再关闭行号并改用 8,192 字节。对照提供给模型的工具说明与工具返回的实际文字 |
| [指令发现](../../scripts/test_personal_desk_adapter.mjs) | 使用临时仓库和它的父目录，核对五次 CLI 请求里的用户指令、上级目录指令、同目录覆盖、导入文件、关闭指令发现和两个管理首页。逐项结果见[项目指令](user/project-instructions.md#为什么管家没引用项目说明) |
| [安装统计](../../crates/kiana-coding-agent/tests/install_telemetry.rs)与[请求归因](../../scripts/test_personal_desk_adapter.mjs) | 对照启动时的允许、离线、未配置端点和禁用四种策略与实际请求、成功标记。分别用已保存偏好和 `KIANA_TELEMETRY` 的关闭、开启、无法识别值核对回环 HTTP 服务收到的归因头。诊断只列自动生成的头名 |
| [真实工具写入](../../scripts/test_personal_desk_delivery.mjs) | 独立 Agent 写入临时项目且未创建个人档案。选中个人 Work“读书计划”没有获得项目工具。工作台在收到委托后只派单，Project PM 给出两步计划，Worker 实际写入 JSON。执行端、独立验收和 `work check --json` 均通过 `file_written`、`json-valid` 和 `json-exact`，文件随后发生变化时拒绝依赖原回执的接单 |
| [格式正确但内容不符](../../scripts/test_personal_desk_delivery.mjs) | Worker 写入错误值后声称全部正确。项目回执仍为拒收，逐项显示格式通过、内容失败。`work check --ci` 退出码为 1，不调用模型。再次对账不能放行。后续只读提问收到检查类别与结论，没有收到实际值、期望值或执行者自评 |
| [有测试命令的委托](../../scripts/test_personal_desk_delivery.mjs) | 在临时 Git 项目冻结相同的文件检查和 pytest 命令。没有执行授权时工具调用数为零，测试未验证。只放行本次精确命令后，第一次读到测试通过，第二次故意改错 README 读到测试失败。即使模型都说通过，只有实际通过的一次验收成功 |
| [用项目数据核对未知答案](examples/album_answer.py) | 同一份示例在[真实 CLI 测试](../../scripts/test_personal_desk_delivery.mjs)里分别检查只读答复和授权写入的 JSON。核对只读答复之后 Git 状态仍干净，没有新增模型请求。漏掉前导零的 JSON 通过格式检查，无法通过来源比对。错误交付阻塞后续工作，接单不会请求模型。正确文件通过测试，解除等待。委托原话和普通进度摘要都不需要包含编号 |
| [预算与验收结论](../../scripts/test_personal_desk_delivery.mjs) | 模型回复中断时保留已入队委托并提示先查清单。执行者耗尽轮数，即使文件检查通过也不放行。按[排查步骤](user/agent-and-work.md#文件检查全通过为什么还要核对)从委托找到原 Work 和 Run，检查返回 `run_not_succeeded`，对账后仍拒收，没有新增模型请求。无效 JSON 和无执行证据的测试分别显示未通过、未验证，项目命令原文不回传给工作台模型 |
| [中断与恢复](../../scripts/test_personal_desk_recovery.mjs) | 中断工作台提问后，重新打开本地命令不会重发旧问题。在 Worker 等待响应时终止该测试创建的进程，重新对账变为待核对。模拟最后一次回执更新丢失，只有已绑定且真正验收的 Run 可恢复通过。替换编号和旧版无预留记录无法冒领。全部对账均无新增模型请求 |
| [现场澄清](../../scripts/test_personal_desk_decision.mjs) | 现场 PM 在第一次派工前连续提问两次。每次查看和答复都用新的进程，仍然沿用同一 Work 和验收条件。旧编号、不同目录、工作区变化和过期章程均拒绝继续 |
| [跨项目接单](../../scripts/test_personal_desk_delivery.mjs)与[答复时复查](../../scripts/test_personal_desk_web.mjs) | 第一轮已验收的仓库在第二轮被改动，第三轮集成任务保持排队。单独重试时缺目录、错目录和版本变化均未调用模型。两个进程分别从上游和下游先接单，后一个均等待冲突解除才能重新认领。只供版本核对的目录不能在网页接单。等待答复期间上游出现未跟踪文件时，现场问题保留，恢复原版本后重新答复通过 |
| [首次启动](../../scripts/test_personal_desk_agenda.mjs) | 清空临时档案的模型配置与凭据后，CLI 指向可用命令，网页显示配置步骤。用户可建立个人记录。发送按钮禁用，直接提交对话返回 412，消息和修订号不变。配置回环模型后，首条请求未带入草稿或个人记录 |
| [查看执行者答复](../../scripts/test_personal_desk_reply.mjs) | 已验收后用原目录 CLI、项目 PM 和网页查看，清除模型设置后仍然可读。改动执行编号或文本控制符、缺失记录、另一项目、仅上游权限、来源和会话版本不符时拒绝。真实双窗口按需读取、字面显示标记、关闭后迟到的答复不回填。核对自动回执、轮询和后续管家请求没有原文 |
| [现场核对](../../scripts/test_personal_desk_report.mjs) | 对比已验收的临时 Git 仓库、外部新增文件、缺失的 Git 信息和还原版本。两个同一提交的仓库分别改动，调用方的 Git 环境指向另一仓库时仍以登记现场为准。检查原裁决、原更新时间和凭据不变，未授权的目录、旧修订、迟到的并发写入被拒绝。对照模型请求和用户实际看到的版本提示 |
| [同话题续聊](../../scripts/test_personal_desk_agenda.mjs) | 在终端聊出行、切换相册项目、另聊出行预算，再到网页接着聊出行。核对实际请求中的选中问答、四组上限、只读权限、无权限的网页请求和重新启动时的显示历史。更正后、删除后、重录同样文字后，均未取回旧问答 |
| [个人安排](../../scripts/test_personal_desk_agenda.mjs) | 没有项目也能操作个人待办。小屏增删改、版本冲突和草稿确认。只在指定日期的安排回合提供相关内容，模型即使自行要求派工也无法生成任务或草稿，切回项目时恢复工具 |
| [浏览器](../../scripts/test_personal_desk_web.mjs) | 真实二进制和无头 Chrome，回环鉴权、两个窗口、断开与重连、取消、私人话题、个人设置授权、含私人事实的委托草稿、项目进展、答复现场问题、单次批次确认、拒绝过期预览 |
| [旧版时间线频道的账号交接](../../scripts/test_personal_desk_cloud.mjs) | 临时账号与 SQLite，独立发送端和两个接收端，使用配套服务和 PWA 的 API 客户端。检测两个 Worker 的模型请求实际重叠，以及目标设备匹配、重复导入、跨账号隔离、偏好应用、服务重启后查询。另在小屏网页起草定向委托，桌面端核对后入队、接单、验收并分享状态。覆盖频道重放和接收前章程变更。所有档案运行在同一台机器 |
| [旧版时间线频道的同名项目](../../scripts/test_personal_desk_cloud.mjs) | 按设备与项目筛选“设备进展”，无匹配时不借用本机同名项目。对照实际模型请求，检查没有个人事实、委托原文、旧问答和派工工具。带有 `docs/wiki` 等路径的本地委托仍按本地项目处理 |

### 可重复的功能回归

以下回归中的模型回复由本机流式测试服务产生。进程、CLI、浏览器、文件写入、Git 检查、账号频道和断线均在本机实际运行。

以下为定向 Rust 测试，计入各组最末一次完整执行。多次运行同一目标只计一次。具体命令见下方展开列表。

| 范围 | 通过 | 跳过 |
| --- | ---: | ---: |
| 模型配置、发现与缓存 | 266 | 0 |
| 运行期遥测 | 224 | 0 |
| Agent 循环和预算 | 119 | 0 |
| 系统提示和角色 | 202 | 0 |
| 模型 API 适配器 | 126 | 0 |
| 交互终端组件 | 73 | 0 |
| 读取工具与写入前检查 | 58 | 0 |
| 会话、个人工作台、Work 与证据 | 776 | 0 |
| 网页服务、文本输出和 RPC | 254 | 18 |
| 启动、设置、CLI 与终端桥接 | 489 | 4 |
| **合计** | **2,587** | **22** |

表中的 18 个 RPC 用例是改动前跳过的数量；现在它们接本机假模型，默认运行，不再需要 Anthropic 凭据，新的通过数待下次完整执行后更新。4 个旧终端选择器用例需要人工操作，保留原有的忽略标记。另 4 条需要编译好的 `kiana` 二进制的信号用例和 2 条输出整洁用例也保留 `#[ignore]`，由 CI 的 `sdk-real-binary` 任务设置 `KIANA_BIN` 运行。终端组件的 73 项在无色、16 色、256 色和真彩色下均通过，表中只计一次。原来的 8 项失败源于用真彩色样本逐字节比较无色输出。现在按终端色深转换预期值，仍逐字节检查实际输出。绕过权限时的加粗警示在无色模式下也必须出现。

- 十个 Work 端到端脚本合计 **58 项通过**，未跳过浏览器场景。其中工作台 11 项、账号交接 5 项、个人话题、安排及首次配置 7 项、执行与集成 15 项、执行者答复 4 项、指令、接口和工具适配 5 项、现场核对 4 项、现场决策 3 项、恢复 3 项、上下文 1 项。另用临时 SSH 服务和 OpenSSH 端口转发单独核对两个 Chrome 窗口。一个直连，另一个经转发访问同一会话。同一条输入只产生一次模型请求。断开转发后直连页面仍能读到该回合。这个单独试验未计入仓库脚本。
- 另用新的临时 HOME，只设置离线和关闭遥测的运行选项。没有指定包资源、个人档案和会话目录，也没有配置模型。用真实 CLI 登记临时项目、添加待办并启动个人设置网页，确认匿名请求被拒、持有本次链接能查到项目和待办。服务收到中断后退出码为零，重新启动 CLI 仍能读到同一待办。
- 在隔离的临时档案中使用本机 Codex CLI 0.177.4 启动 `kiana --offline work`，手动检查 `:runtime`、偏好、草稿、待办新增和再次启动后的完成操作。并发打开第二个写入进程时收到占用提示。退出后用无界面命令查到同一条已完成的待办。此处未使用发行包固定的终端构建。外部 Codex 客户端退出时可能提示自己的恢复命令，重新打开个人工作台用 `kiana work`。
- VS Code 扩展的 9 项 Node.js 测试与 VSIX 内容检查通过。另在临时用户目录安装 VSIX，使用 VS Code 1.150.0、Xvfb 和真实扩展宿主验证了两个场景。空窗口没有模型配置时，可从提示进入个人安排，新增后用 CLI 读回，模型请求为零。打开路径含空格的项目后，从命令面板对应的三个命令启动个人工作台、独立 Agent 和项目 Work。先确认三个集成终端依次显示 Personal PM、Kiana Agent 和 Project PM，再各提交一次输入。三份真实请求分别带有 `dispatch_project`、`read` 和 `task` 工具。两个管理会话的角色说明与标题一致。三个终端均收到各自的回环服务回复。两个窗口均按已信任环境运行，未信任分支只做扩展单测。
- 两套论文检索工具共 14 项 Python 测试通过。检索快照与重新生成的统计相符，88 份 arXiv PDF 和 4 份 ACL Anthology 发表版 PDF 的 SHA-256 与各自清单相符。两项[离线目录浏览器测试](../../scripts/test_agent_catalog.mjs)在桌面与小屏 Chrome 核对了题名、标签、年份、会刊、类型、DOI、同题名、翻页和网络访问。
- `cargo check --locked --offline --workspace --all-targets` 通过。架构检查五项通过，扫描 2,512 份文件。另通过 CPO 检查、桌面隔离、内置翻译目录和严格 WASM 可移植性检查。可移植性检查不代表已在各目标平台运行产品。
- 定向 Clippy 检查覆盖 `kiana-session`、`kiana-coding-agent`、`kiana-config`、`kiana-selectors`、`kiana-server`、`kiana-resources`、`kiana-agent-core` 和 `kiana-tools` 的库与二进制目标。命令成功，仍有一条 `result_large_err` 警告，来自[终端桥接](../../crates/kiana-coding-agent/src/codex_ui/mod.rs)中 WebSocket 握手的回调。未使用 `-D warnings`，也没有在所有测试目标上运行 Clippy。
- [独立 Agent 回归](../../scripts/test_agent_baseline.mjs)另有 5 项通过。真实进程检查了 JSON 与流式输出、会话分支隔离、技能发现与调用、命令钩子、stdio MCP 工具和写入前的读记录。测试模型在写入失败时也会回答完成，脚本另读磁盘核对。参见[能力对照与限制](reference/agent-capability-matrix.md)。
- 本地模型记录的[汇总测试](../../scripts/test_personal_desk_probe.py)共 15 项通过。覆盖分页缺陷的正确与错误修复、测试命令顺序和工具回执、答复所属的运行与修订、答复文字和自动摘要分离、缺尾、重复计数、结果矛盾、对照未配对、不同版本混入、汇总不保留答复与报错正文，以及[固定工具结果重放](../../scripts/replay_worker_guidance.py)的输入配对和严格评分。

### 在本地复核

仓库根目录执行。使用项目的锁文件和已缓存的 Rust 依赖。脚本自行创建测试档案、回环服务和临时 Git 仓库，无须复制个人配置。下例从 Cargo 读取构建目录，也适用于在配置文件里指定了 `target-dir` 的主机。交叉编译时另行指定能在测试主机上运行的程序。

```bash
cargo check --locked --offline --workspace --all-targets
cargo clippy --offline --locked --no-deps --lib --bins \
  -p kiana-session -p kiana-coding-agent -p kiana-config -p kiana-selectors \
  -p kiana-server -p kiana-resources -p kiana-agent-core -p kiana-tools
cargo build --locked --offline -p kiana-coding-agent --bin kiana
build_dir=$(cargo metadata --locked --offline --no-deps --format-version 1 |
  python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')
export KIANA_TEST_BIN="$build_dir/debug/kiana"
test -x "$KIANA_TEST_BIN"
node --test scripts/test_agent_baseline.mjs
node --test scripts/test_personal_desk_context.mjs
node --test scripts/test_personal_desk_delivery.mjs
node --test scripts/test_personal_desk_recovery.mjs
node --test scripts/test_personal_desk_decision.mjs
node --test scripts/test_personal_desk_adapter.mjs
node --test scripts/test_personal_desk_agenda.mjs
node --test scripts/test_personal_desk_report.mjs
node --test scripts/test_personal_desk_reply.mjs
node --test scripts/test_personal_desk_web.mjs
node --test desktop/test/extension.test.js
python3 scripts/test_agent_research.py
python3 scripts/test_agent_publications.py
python3 scripts/test_personal_desk_probe.py
sha256sum --check --quiet docs/wiki/reference/agent-papers.sha256
sha256sum --check --quiet docs/wiki/reference/agent-publications.sha256
node --test scripts/test_agent_catalog.mjs
python3 scripts/check_architecture.py
```

- [切换对照脚本](../../scripts/test_personal_desk_context.mjs)输出每组的字节统计。更换工具、模型描述、系统提示或序列化方式后，数值可能变化。断言针对每轮实际选择的上下文。
- 执行与集成脚本中的两项真实测试命令用例需要 PATH 下有 `pytest-3` 或 `pytest`，缺少时单独跳过。本轮使用 `pytest-3`。[分页修复](reference/desk-model-probe.md#代码修复能通过额外检查吗)与对应的边界值单测需要 `/usr/bin/pytest-3`。重放真实 CLI 的一项 Python 用例还需要 `KIANA_TEST_BIN` 和 `bwrap`，缺少时跳过。临时项目在提交初始版本时已忽略 Python 字节码，pytest 不写缓存。运行测试本身改变工作区版本也会影响验收，详见[同时验收文件和测试](user/agent-and-work.md#同时验收文件和测试)。
- 浏览器用例需将 `KIANA_PLAYWRIGHT` 指向 Playwright 的 `index.mjs`，将 `KIANA_CHROME` 指向本机浏览器。未提供 Playwright 会跳过界面测试。本轮使用 Playwright 1.65.2 和 Chrome 158.0.8127.107。
- 此处没有调用付费推理、生产账号或真实移动设备。没有验证持续多周的工程交接、跨主机租约、外部私人事务的真实副作用或发布包。论文 PDF 要在本机 `reference_paper/pdf/` 与 `reference_paper/agent-survey/acl/` 中存在才能复核哈希。离线检索页的生成步骤见[候选检索](reference/agent-survey.md)。

<details>
<summary>展开本轮 Rust 测试的完整目标列表</summary>

以下命令在仓库根目录逐条执行。测试程序会占用较多链接空间，可以分组运行。下列测试按顶层结果计数，内部再次启动的测试进程不另计。

```bash
cargo test --locked --offline -p kiana-telemetry --lib --tests \
  --no-fail-fast -- --test-threads=1
cargo test --locked --offline -p kiana-config --no-fail-fast --lib
cargo test --locked --offline -p kiana-config --no-fail-fast --tests -- client_identity:: defaults:: \
  gateway_model_catalog:: model_catalog_protocol:: model_catalog_refresh:: model_config:: model_overlays:: \
  model_resolver:: model_runtime_auth_options:: model_runtime_credential_sync:: models_store:: \
  remote_catalog_provider:: --test-threads=1
cargo test --locked --offline -p kiana-agent-core --no-fail-fast --lib
cargo test --locked --offline -p kiana-agent-core --no-fail-fast --tests -- agent_loop:: loop_guard_budget:: \
  --test-threads=1
cargo test --locked --offline -p kiana-resources --no-fail-fast --lib
cargo test --locked --offline -p kiana-resources --no-fail-fast --tests -- system_prompt:: \
  system_prompt_modes:: system_prompt_updates:: --test-threads=1
cargo test --locked --offline -p kiana-ai --no-fail-fast --tests -- compat_env:: compat_schema:: \
  openai_completions_empty_tools:: openai_completions_provider_stream_event:: \
  openai_completions_tool_choice:: openai_responses_compat:: openai_responses_empty_tool_result:: \
  openai_responses_foreign_toolcall_id:: anthropic_sse_parsing:: anthropic_strict_tool_fallback:: \
  anthropic_temperature_compat:: --test-threads=1
env -u COLORTERM -u FORCE_COLOR TERM=xterm-256color NO_COLOR=1 cargo test --locked --offline -p kiana-coding-agent \
  --lib \
  --no-fail-fast -- --test-threads=1
for depth in 1 2 3
do
  env -u COLORTERM TERM=xterm-256color NO_COLOR=1 FORCE_COLOR="$depth" \
    cargo test --locked --offline -p kiana-coding-agent --lib \
      --no-fail-fast -- --test-threads=1 || exit 1
done
cargo test --locked --offline -p kiana-tools --no-fail-fast --tests -- read:: read_text:: read_large:: \
  read_scopes:: tool_definitions_golden:: --test-threads=1
cargo test --locked --offline -p kiana-tools --no-fail-fast --tests -- read_before_write:: \
  read_gate_after_compaction:: read_notebook:: read_pdf:: --test-threads=1
cargo test --locked --offline -p kiana-session --no-fail-fast --lib
cargo test --locked --offline -p kiana-session --no-fail-fast --tests -- work_engine:: task_tool:: \
  work_d0_intent:: work_d0_verification:: signed_tool_receipt:: acceptance:: work_zero_run_header:: \
  subagent_work_durable:: --test-threads=1
cargo test --locked --offline -p kiana-session --no-fail-fast --tests -- work_d6_recovery_engine:: \
  verify_gate:: radiance_runtime_contract:: readonly_status:: work_headless:: telemetry_settings:: \
  telemetry_wiring:: work_context_projection:: --test-threads=1
cargo test --locked --offline -p kiana-session --no-fail-fast --tests -- subagent_read_scope:: \
  work_checkpoint_isolation:: work_command:: work_ops_and_worktree:: pm_v2_m0_hardening:: \
  context_invariants:: agent_session_compaction:: context_report_wiring:: agent_session_boundaries_extra:: \
  --test-threads=1
cargo test --locked --offline -p kiana-server --no-fail-fast --lib
cargo test --locked --offline -p kiana-server --no-fail-fast --tests -- print_integration_commands:: \
  print_mode_parity:: daemon_local_surfaces:: daemon_post_rpc:: --test-threads=1
cargo test --locked --offline -p kiana-server --no-fail-fast --tests -- daemon_prompt_lifecycle:: \
  work_d4_rpc_approval:: rpc_dispatch_parity:: rpc_client_commands:: work_d1_event_golden:: --test-threads=1
cargo test --locked --offline -p kiana-coding-agent --no-fail-fast --lib
cargo test --locked --offline -p kiana-coding-agent --no-fail-fast --tests -- args:: doctor:: doctor_json:: \
  personal_home:: ops_status:: work_product_cli:: work_matrix_scripts:: install_telemetry:: \
  regressions_gate_fixes:: ephemeral_zero_trace:: --test-threads=2
```

</details>

## 2026-12-19 至 12-22 新增和更新的回归入口

下表列出当前源码的检查入口。执行终端脚本前，按上文构建 `kiana` 并设置 `KIANA_TEST_BIN`。结果需另记所用提交、平台与通过数。

| 检查入口 | 核对范围 |
| --- | --- |
| [`python3 scripts/test_unified_terminal.py`](../../scripts/test_unified_terminal.py) | `kiana` 与 `kiana work` 启动到对应标签、两段对话和草稿独立、传统与扩展终端切换键、断线重接和第二写入端限制 |
| [`python3 scripts/test_local_commands_tui.py`](../../scripts/test_local_commands_tui.py) | 终端搜索命令、补全、设置落盘、主题保存或取消、`/reload` 重新加载技能与配置 |
| [`python3 scripts/test_provider_login.py`](../../scripts/test_provider_login.py) | 不同渠道的登录选项、离线停止、SSH 粘贴隐藏、短屏授权链接与取消后的界面恢复 |
| [`python3 scripts/test_interruption_tui.py`](../../scripts/test_interruption_tui.py) | 异常退出后先恢复为可选操作、审批状态重新核对、已完成命令不重发 |
| [`cargo test --locked -p kiana-extensions --lib builtins::mcp::tools::`](user/mcp-write-outcomes.md#这次实际测到什么) | MCP 写入超时、结果未知、显式重试、幂等键、读回和连接恢复提示；用本地 JSON-RPC 夹具 |

### 终端语言和临时体验

回放嵌套工具历史时，分别核对中英文步骤号和失败原因。远程工作台的凭据文件错误按当前语言显示诊断和文件路径。`try_personal_desk.py --team --tui` 保留显式的 `KIANA_LANG`，仍用临时目录、离线模式和独立的配置，不带入开发者的服务地址和密钥。

### IDE 与独立终端的审批

Linux 安装包回放为独立的项目终端指定中文，按「需要你 1」和「允许这一次」核对 IDE 发起的审批。批准与另一个窗口先处理两条路径都保留原来的操作和时限。

### IDE 面板的可见性

面板回放通过页面的可见性事件检查切换。隐藏再显示时保留 Agent 的输入。Work 面板隐藏后，旧工作台不能继续发送，重新显示也要等当前工作台重新就绪。

### 当前账号服务

密钥页在提交更改时禁用列表里的操作。切回页面发起的旧刷新不能提前解锁按钮。服务确认更改后先撤掉旧列表，等刷新完成再显示当前密钥的按钮。320 像素宽的浏览器回归刻意推迟轮换后的列表响应，关闭一次性显示窗口后检查旧按钮已消失，再核对停用和删除。

账号恢复、托管模型和多设备工作台的交互测试按中文提示操作。测试只给这三个场景共用的终端子进程指定 `KIANA_LANG=zh`，继续核对实际回复和「Enter 发送」就绪提示。其他命令仍按原环境选择语言。

[仓库内的 Cloud 服务](../../cloud/README.md)使用 Rust Worker。按 Cloud 工作流安装依赖、构建 Worker 和 CLI，准备浏览器后，在 `cloud/` 执行下列检查。测试使用本机 Wrangler、D1、Durable Object 和 R2，模型与外部 OAuth 使用本地夹具。浏览器场景需要 Playwright 和受支持的浏览器。

```bash
KIANA_TEST_BIN=/path/to/kiana KIANA_PLAYWRIGHT=playwright \
  node --test --test-concurrency=1 test/pm_cli.test.mjs test/pm_planner.test.mjs \
  test/pm_wire.test.mjs test/pm_web.test.mjs
```

这组检查覆盖当前账号 PM 的设备选择、两个实际执行者、确认后派工、重复决定、账号隔离、离线执行者取消、手机与桌面同步。详见[双机操作与验证](17-account-pm.md#可复现检查)。

### 旧版 Work 时间线频道的回放

上面的历史账号交接记录使用旧 TypeScript 服务的 `/api/v1/timeline/` 和 PWA 客户端。仓库内 `cloud/` 是当前账号服务，使用 `/api/pm` 与 Mesh 中继。要重放旧实验，请选用对应的 CLI，并将 `KIANA_CLOUD_DIR` 显式指向含 `worker/src/self_host/server.ts` 和 `web/src/api.ts` 的历史检出。脚本默认检查仓库内 `cloud/`，缺少旧模块时会提示切换到当前测试或提供历史检出。

```bash
KIANA_TEST_BIN=/path/to/legacy-kiana KIANA_CLOUD_DIR=/path/to/legacy-checkout \
  node --test scripts/test_personal_desk_cloud.mjs
```

历史执行的 `worker/src/self_host/server.ts` SHA-256 为 `82364bc3cdf9f4cd2825aa6fa1ad4405d2975e9008ed96bbe3cae30b4a485ce6`，`web/src/api.ts` 为 `4d6f6502ae71cb6475f6f6f20279ae4b89ba38cecf28dd65853ad125e592924b`。测试使用临时账号和项目，不改配套服务源码。

## 文档、注释与发行前检查

- 调整 Wiki 或 README 后运行 `python3 scripts/check_architecture.py --check-docs`。它离线核对本地链接、Markdown 标题和显式锚点，跳过代码块和外部网址。链接到同名小节时，第二个标题使用 `-1` 后缀。改名后也要核对其他页面的入口。
- 只改注释时，先按[注释规范](maintainer/comment-standards.md)保存原文件，再用 `scripts/check_comment_only_diff.py` 比较代码。文档链接还需用 `RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps` 检查。
- 8 个 crate（kiana-json、kiana-sdk、kiana-lsp、kiana-codemode、kiana-host、kiana-desktop-core、kiana-protocol、kiana-ext-api）的 `src/lib.rs` 开了 `#![deny(missing_docs)]`：公开项缺说明会在 `cargo check` / `cargo clippy` 阶段直接报错。
- 升级 Wasmtime 后，核对 [Cargo.lock](../../Cargo.lock) 中的 `cranelift-codegen` 与[本机代码缓存指纹](../../crates/kiana-codemode/src/wasm/disk_cache.rs)。即使输入的 Wasm 字节未变，编译器补丁也可能改变生成的原生代码。Linux 上运行 `cargo test --locked -p kiana-codemode --lib wasm::disk_cache` 验证。
- 变更版本、安装脚本或发布流水线后，按[候选构建、验证和发布](13-release-and-compatibility.md)的顺序操作。候选包可以先下载验收，标签只指向通过检查的提交。

## 测试放在哪里，怎么只跑一个

每个 crate 的 `tests/*.rs` 合成少量程序，不再一个文件编一个。入口叫 `suite.rs`，文件多的 crate 按主题分成 `suite_….rs`，里面用 `mod 文件名;` 列出测试文件。测试的全名是 `文件名::测试名`。

```bash
cargo nextest run --locked -p kiana-config model_resolver::   # 只跑一个文件，每条测试一个进程
cargo test --locked -p kiana-config --tests -- model_resolver::   # 没装 nextest 时，多条测试共用一个进程
python3 scripts/check_tests_wired.py --fix   # 新加了测试文件，挂进入口
```

- 新加的文件没有挂进入口就不会跑。`check_tests_wired.py` 在推送前和 CI 里检查，`--fix` 会挑名字最接近的入口补上。
- 公用的辅助代码在入口里声明一次，测试文件里写 `use crate::common;`。
- 测试要重新启动自己时，用 `test_name!("测试名")` 取全名。写旧名字会匹配不到任何测试，而程序照样返回成功。
- CI 用 `cargo nextest`，每条测试一个进程。普通 `cargo test` 里它们共用主题、模型接口登记表这些整个进程只有一份的东西，同时跑会互相影响。跑 `kiana-session`、`kiana-tui`、`kiana-extensions` 时加 `-- --test-threads=1`。
- 会改掉整个进程的状态、又不还原的测试单独编成程序，要单独跑的也是。名单和原因在 [check_tests_wired.py](../../scripts/check_tests_wired.py) 的 `ALONE`，跑它们用 `--test 文件名`。
- 大结构、长文本断言用 `pretty_assertions::assert_eq`（不要全量替换）：在所在模块顶部写 `use pretty_assertions::assert_eq;`（嵌套 `mod` 内要各自 `use` 或 `use super::assert_eq;`），对应 crate 的 `[dev-dependencies]` 写 `pretty_assertions = { workspace = true }`，失败时能直接看出两边差异。
- 单个测试文件（`crates/*/tests/**/*.rs`、`crates/*/src/**/tests.rs`）不超过 2000 行；已超的旧文件列在 `.config/test-length-ratchet.json` 里，只许变短。`python3 -B scripts/check_architecture.py --check-test-length` 检查。

脚本测试也由它核对。`scripts/`、`evals/`、`cloud/`、`ide/`、`desktop/` 和 SDK 里的每个测试文件，都要对应工作流里一条真的存在的命令。CI 跑不了的写在 `BY_HAND`，并说明原因。

### 输出截断与上下文溢出

模拟窗口溢出时先写入一轮可以压缩的对话，失败的当前回复即使还没落盘，也能核对压缩后只重试一次。虚拟模型重试时，既检查收到的失败模型，也检查最终回答实际使用的模型和推理强度。没有可压缩历史时，另有测试核对不会无效重试。

脚本遇到单次输出上限时，`-p --output-format json` 的标准输出仍只有一个结果对象，错误流单独写一条截断提示。`--output-format stream-json` 保留逐行事件和最终结果，错误流不重复提示。两者均以非零状态退出。

### 读取工具的参数顺序

[离线对照](../../evals/read-parameter-order.md)用真实的 `read` 声明对照原顺序和完全相反的顺序。两边都把 `pdfImage` 视为可选布尔值，拒绝字符串、数字和空值。文本范围回放仍检查六个范围和两种传参顺序。

### 管家上下文对照实验

普通题和更正题都会在最终提问前注册一次[采集回调](../../crates/kiana-evals/src/context_trial/capture.rs)，只记录该回调收到的第一个请求。未采集到请求时返回 `no provider request captured`。采集锁中毒时返回 `provider request capture lock poisoned`，不使用可能失效的记录。

### 固定种子的读写属性测试

#518 的三类读写测试复用种子 518。排查失败时保留最小输入，在同一个测试文件补固定用例。

| 用例 | 每次生成 | 检查 |
| --- | ---: | --- |
| `streaming_json::complete_object_is_independent_of_chunk_boundaries` | 64 | 在每个 UTF-8 字符边界取前缀预览，补齐后与一次读取的对象比较，包含转义和多字节字符 |
| `session_manager_file_operations::persisted_messages_round_trip_and_bad_line_is_isolated` | 32 | 存盘重开后比较全部消息，再插入连续坏行，检查无末尾换行或末行截断时能读回有效消息，原文件内容不变 |
| `edit::edit_preserves_line_endings_and_failed_batch_preserves_file` | 32 | 单行和多行替换保留 BOM、LF 或 CRLF 及末尾换行状态，批量匹配失败后文件内容不变 |
| `apply_patch::patch_write_failure_restores_updated_and_added_files` | 32 | 复用文件操作夹具，在第三个文件写入时注入错误，比较回滚前后的完整文件集合和内容 |

查耗时用进 `dev` 的 GitHub 检查产物 `evidence/CI/nextest.xml`，按上表用例名记录同一轮的 `testcase` 的 `time`（秒）并求和。缺项、跳过或失败时保留未验证状态。`next` 只编译。权限判断、夜间模糊测试和四类合计一分钟的目标仍待验证。

### Wiretap 缓存前缀检查与容器密钥隔离

[`evals/tools/wiretap_proxy.py`](../../evals/tools/wiretap_proxy.py) 的前缀检查比较相邻请求的 `(system_hash, tools_hash, [message_hashes])`（口径修正见 #511），`analyze_trial_dir` 把断点写进 `wiretap_summary.json` 的 `kv_breaks` 与 `turns[].prefix_status`，`triage_engine.py` 再把 `system`、`tools` 或 `messages[i]` 变化归为 `C3_KV_CACHE_BUST`。当前规则：

- **哈希前归一化**：只去掉服务商元数据位置（顶层消息/`system`、消息 `content` block、`tools` 条目及其 `function`）的 `cache_control` 提示字段，工具参数（`tool_use.input`）和工具 JSON Schema（如 `input_schema.properties.cache_control`）里的同名字段保留并参与哈希；在消息 `content`（或 `system`）层把「只含一个 `text`/`input_text`/`output_text` block 的数组」与「同文本的字符串」视为等价。多段 block 数组、`tool_result`/`tool_use` 等结构不会被压平。因此 Claude Code / Kiana 每轮把 `cache_control` 标记从 `messages[1]` 移到 `messages[2]`、同时把单段 text 数组写成字符串时，`prefix_status` 保持 `prefix_preserved`；真正修改历史消息文本或顺序仍报 `messages[i]`（`first_diff_index` 给出下标），历史缩短仍报 `messages_shrunk`，工具参数或 schema 里的同名 `cache_control` 字段变化会正常报 `messages[i]` / `tools`。
- **Responses API（Codex，`/responses`）**：请求带 `instructions` 或 `input` 时，`instructions` 单独归入 `system` 哈希，`input` 按原始顺序逐项参与逐条比较（`developer`/`system` 项保留原位，不拆开重排）；`instructions` 变化报 `system_changed`，任一 `input` 项（含 `developer`）内容或顺序变化报对应 `messages[i]`，在末尾追加新的 `developer`/`system` 项保持 `prefix_preserved`。OpenAI Chat 的 `messages[0].role == "system"` 原有处理保持不变。

#### 用录好的请求重算已有结果

对留有 `turn-*.meta.json`、`turn-*.req.json` 或 `turn-*.req.raw` 的 trial 目录，离线重算不会覆盖原 `wiretap_summary.json`：

```bash
# 单目录重算，默认写 <trial-dir>/prefix-recompute.json，也可 --output 指定输出路径
python3 -B evals/tools/wiretap_proxy.py recompute-prefix --trial-dir /path/to/trial

# 多目录重算（每个目录各写一份 prefix-recompute.json，stdout 输出汇总数组）
python3 -B evals/tools/wiretap_proxy.py recompute-prefix \
  --trial-dir /path/to/trial-a --trial-dir /path/to/trial-b
```

报告按与 `analyze_trial_dir` 相同的 turn 集合（`turn-*.meta.json`、`turn-*.req.json`、`turn-*.req.raw`）同时重算旧规则（不归一化、只读 `system`/`messages`）与新规则；缺少、损坏或非对象的 `turn-*.req.json`（以及只有 `.req.raw`/`.meta.json` 的 turn）和在线分析一样视为无前缀并重置前一条状态，不会跨过该 turn 比较而误报后续 turn，列出：

- `false_positive_turns` / `false_positive_turn_count`：旧规则报断、新规则判为未断的 turn（`cache_control` 移动和单段 text 包装导致的假阳性）。
- `newly_detected_turns` / `newly_detected_turn_count`：旧规则漏报、新规则检出的断点 turn（Codex `instructions` 或 `input` 真被改动而旧规则只读 `messages` 漏掉的断点）。
- `metrics_changed`：`kv_break_count`、`kv_break_turns`、`c3_kv_cache_bust`（是否有触发 `C3_KV_CACHE_BUST` 的断点）以及 `turns_prefix_status`（`prefix_status` 发生变化的 turn 列表）前后对比。

仓库 Git 内没有历史评测的原始 `turn-*.req.json` 录制包，本次**未重算线上历史实验的具体误报百分比**（不编造数字）。修正历史报告时，需要从当时的评测数据根（如运行机上的 `wiretap` 数据目录）取回对应 trial 目录执行 `recompute-prefix`，再用新报告的断点重算 `C3_KV_CACHE_BUST` 等汇总指标；没有录制包的 turn 只能用当时的 `wiretap_summary.json` 作为未经修正的记录并注明口径。

#### 容器内 `env` 看不到真密钥

在启用 `wiretap_proxy.py serve` 密钥注入时，容器只拿占位密钥、真密钥留在宿主机代理进程：

```bash
python3 -B evals/tools/wiretap_proxy.py serve \
  --bind 172.17.0.1:3426 --upstream https://upstream-gateway.example \
  --out-dir /data/kiana-evals/wiretap \
  --inject-auth-env OPENAI_API_KEY --inject-auth-header Authorization
```

`--inject-auth-env <ENV_NAME>` 指定宿主机环境变量名，`--inject-auth-header` 选 `Authorization`（默认，配 `--inject-auth-scheme` 前缀 `Bearer `）或 `x-api-key`。代理在 `_proxy_request` 里只改转发用的 `out_headers`：删掉容器发来的占位或客户端 `Authorization`/`x-api-key`，写入上游真值。注入前会校验真值与最终 header 值（拒绝含 CR/LF、NUL、其他控制字符或非 latin-1 字符的值），不合法时直接返回不含密钥的 500 `wiretap_config_error` 且不请求上游；转发阶段 `http.client` 等传输异常写进 502 响应和 `turn-*.meta.json` 的 `error` 前会先脱敏（去掉注入凭证、敏感 header 值及 `Invalid header value b'...'` 里的字面值）。落盘的 `turn-*.req.json` 只存请求体 JSON，`turn-*.meta.json` 里的 `request_headers` 记录的是 `self.headers` 且经 `redact_headers` 把 `Authorization`/`x-api-key` 写成 `<REDACTED>`，所以真密钥不会写进录制文件。宿主机缺少该环境变量时代理直接返回 500，不带空密钥打到上游。

[`evals/tools/proxy_key_trial.py`](../../evals/tools/proxy_key_trial.py) 的 `ProxyKeyTrial` 继承 [`native_work.py`](../../evals/tools/native_work.py) 的 `DockerTrial` 开启配合模式：容器内对应产品的 `ANTHROPIC_AUTH_TOKEN`（Kiana、Claude Code）或 `OPENAI_API_KEY`（Codex）通过 `--env KEY=eval-proxy-injected` 设为字面占位值（即使宿主机有同名真密钥也不会传进容器），也不要求宿主 runner 环境必须设置该密钥。`native_work.py` 的字节被消融预登记固定（`ablation/registration.json` 的 `common_native_work_sha256`，`register.py` 会核对仓库内文件），所以占位密钥模式放在子类里，不改动 `DockerTrial`；默认 `DockerTrial` 保持原行为（宿主必须提供真密钥并透传变量名），`run_native_switch.py`、`run_engineering_calibration.py`、`probe_efforts.py` 等现有调用不用改。要让容器内 `env` 无真密钥，调用方需改用 `ProxyKeyTrial(...)` 并把 `base_url` 指向上述带 `--inject-auth-env` 的本地 wiretap 代理。若上游网关本身已有鉴权注入而不需要 wiretap 转发，也可以直接让容器走网关并用 `ProxyKeyTrial`（占位值仅用于让客户端不因空 key 报错，鉴权由网关侧处理）。

很多测试遇到缺少的工具会打印 `skipping` 然后返回，结果算通过。Linux 的 `verify-tests` 装好 `fd`、`ripgrep`、`bubblewrap`、Poppler 和 `sshd`，再用 [check_quiet_skips.py](../../scripts/check_quiet_skips.py) 从通过的测试的输出里找这类情况。没有写进 [quiet_skips.txt](../../scripts/quiet_skips.txt) 的会让任务变红。

## 长任务评测档（short / task）

[`evals/adapters/harbor/kiana_agent.py`](../../evals/adapters/harbor/kiana_agent.py) 和 [`evals/tools/run_differential_harbor.py`](../../evals/tools/run_differential_harbor.py) 用 `eval_tier` 区分两档，`--eval-tier short|task`（默认 `short`）：

| 档位 | 轮数上限 | 总时间上限 | 循环保护 | 用途 |
| --- | --- | --- | --- | --- |
| `short` | 60（`KIANA_MAX_TURNS` 可改） | 720000ms（12 分钟，`KIANA_MAX_WALL_CLOCK_MS` 可改） | 命中阈值即停（`--loop-guard-stop`） | 短任务回归，保持原行为 |
| `task` | 不设上限（不传 `--max-turns`） | 题目自带 `[agent] timeout_sec` 减 120 秒（至少留 2 分钟收尾），由 `KIANA_TASK_TIMEOUT_SEC` 传入 | 只提醒不停（`settings.json` 的 `loopGuard.stopOnDetection=false`，所有阈值 `stopAt=4294967295`、`softToolCallsPerTurn=4294967295`） | 按题目时限跑长任务 |

- **题目时限来源**：runner 用 `tomllib` 读 `dataset/<task>/task.toml` 的 `[agent] timeout_sec`，写进 manifest 的 `task_timeouts` 并传给适配器；`task` 档遇到没有该字段的题直接拒绝开跑（`--dry-run` 也报错）。适配器拿到小于等于 120 秒的值同样拒绝启动。
- **花费上限**：用 runner 的 `--max-cost-usd`（必须为正数），通过 `KIANA_MAX_COST_USD` 传给适配器并加到 `--max-cost-usd`；到达上限时 Kiana 自己停，工作区保留，判分程序照常运行。
- **思考强度**：适配器不再默认 `low`，必须由 `KIANA_THINKING` 显式给出（`off`、`minimal`、`low`、`medium`、`high`、`xhigh`、`max`），缺失或非法时在启动前拒绝并说明写法。runner 通过 `--reasoning-effort`（默认 `low`）设置该变量。
- **终止原因**：适配器把结果归一成 `做完`、`时间`、`花费`、`循环`、`报错` 五类，写进 metadata/diagnostics 的 `termination_reason`，同时保留 `raw_termination_reason`、`stop_reason`、`budget_kind`；`harbor_receipts.terminal_status` 把它们映射为 `completed`、`budget_exhausted`、`product_error`。到达时间或花费上限属于正常收尾，不抛异常。
- **循环提醒次数**：`task` 档的提醒只注入发给模型的临时请求，不进会话 JSONL；适配器从 wiretap 的 `turn-*.req.json`/`turn-*.req.raw` 统计 `<loop-guard` 次数写入 `loop_guard_reminders`，没有 wiretap 录制时回退统计 JSONL user 消息。
- **成绩分档**：`eval_tier` 写入适配器 metadata/diagnostics、runner 的 manifest/trial_plan/attempts/receipt，以及 [`triage_engine.py`](../../evals/tools/triage_engine.py) 的 `TrialOutcome`。`build_triage` 按 `eval_tier` 分组，`render_markdown` 每个档单独输出一张 Agent Head-to-Head 表和分节；`short` 与 `task` 的成绩不放在同一张表里比较。
- **已知问题影响**：长任务报告需要注明是否受 #426（循环保护误停被记成成功，`task` 档已改为只提醒，`short` 档仍可能受影响，终止原因按真实 raw 信号区分）、#399（长命令到时间被杀）、#433（上下文快满时发无效请求）影响。

### Harbor 轨迹格式（ATIF， #485）

（#485，最后核对 2026-12-27）

适配器写出的 `agent/trajectory.json` 是 Harbor 通用 ATIF 格式（`schema_version: "ATIF-v1.8"`），`KianaAgent.capabilities.atif = True`；原来的自家 `trajectory.json` 原样改名成 `agent/kiana-trajectory.json`，旧格式字段和读取脚本不用变。转换逻辑在 [`evals/adapters/harbor/kiana_atif.py`](../../evals/adapters/harbor/kiana_atif.py)，适配器在每步结束后调用它，用 Harbor 的 `harbor.models.trajectories.Trajectory.model_validate` 校验通过后再写盘；没有安装 Harbor 的环境退回内置的同规则严格校验。Harbor 的 `harbor.utils.trajectory_utils.load_model_usage_from_trajectory` 能直接读出 token 和花费。

- **步骤**：用户消息、助手消息、压缩摘要各成一步，`step_id` 从 1 连续；工具调用放在助手 step 的 `tool_calls`，结果放在同一步 `observation.results`（`source_call_id` 对应 `tool_call_id`），孤立工具结果单独成一步并带 `extra.kiana_orphan_tool_result`。
- **压缩**：持久化会话里的 `compaction` 条目或 CLI 的 `compaction_end` 转成 `source="system"` step，`message` 是摘要，`extra.context_management` 标 `{"type": "compaction", "boundary": "replace"}`；从 `firstKeptEntryId`（以及 `details.keptUserEntryIds`）起的已保留步骤标 `is_copied_context=True`，压缩前步骤不丢。找不到 `firstKeptEntryId` 对应步骤时在 `extra.kiana.compactions` 里标 `copied_context_resolved=false` 和原因。
- **多步题**：续会话的多次运行合并成同一条轨迹，每次运行的起点步骤带 `extra.kiana_run_start=true`、`kiana_run_index`、`kiana_run_jsonl`、`kiana_resumed`；根 `extra.kiana.runs` 记录每步的 `start_step_id` 和是否续会话。
- **Work 执行者**：每个子会话写成 `agent/subagents/<session_id>.trajectory.json`，同时嵌入根轨迹的 `subagent_trajectories`（带唯一 `trajectory_id`）。管家派工 step 的 `observation.results[].subagent_trajectory_ref` 指向子轨迹的相对路径，子轨迹的 `extra.kiana_parent` 指回父 `session_id`/`trajectory_id`/`trajectory_path`/`step_id`/`tool_call_id`，`extra.kiana_work` 记录 `workId`、`runId`、`sessionFile` 等派工信息。适配器把子轨迹一并上传到容器 `agent/subagents/`，Harbor 下载日志时一起带回。
- **用量与坏尾行**：根 `final_metrics` 优先取 `diagnostics.json`（与 `diagnostics.json` 的 token 和花费一致），没有 diagnostics 时从步内 usage 推导并在 `extra.kiana.diagnostics` 标注 `provided=false` 或 `metrics_source="default_zero"`；子轨迹用量汇总放在 `final_metrics.extra.kiana_subagent_totals`。JSONL 最后一行截断或损坏时跳过坏行，前面的步骤照常导出，并在 `extra.incomplete=true`、`extra.bad_json_lines` 和 `notes` 里标出不完整。
- **补转已有结果**：`python3 -B evals/tools/convert_trajectory.py --session logs/agent/kiana.jsonl --diagnostics logs/agent/diagnostics.json --output logs/agent/trajectory.json` 可转换单次 CLI JSONL；给 `--session-state logs/agent/session.json` 时按步骤找各次运行和宿主目录里的 `sessions/`、`continuity/` 子会话，自动发现同目录的 `diagnostics.json`，并写出根轨迹与 `subagents/*.trajectory.json`。没有 diagnostics 时用量从会话推导，缺省为 0 并标注。
- **查看器**：Harbor 查看器 `/api/jobs/{job}/trials/{trial}/trajectory` 直接读 `<trial>/agent/trajectory.json`，输出字段（`steps`、`step_id`、`timestamp`、`source`、`message`、`tool_calls`、`observation.results`、`final_metrics.total_cost_usd`）保持兼容。假模型验收测试见 [`evals/tools/test_kiana_atif.py`](../../evals/tools/test_kiana_atif.py)。

## 真模型测试与回放

仓库里有一百多条 `#[ignore]` 的真模型测试（`crates/kiana-ai/tests/abort.rs` 42 处、`context_overflow.rs` 36 处，其余分散在各 provider 的 e2e 测试文件），需要真实密钥、真实网络和真模型返回。平时 CI 不跑它们，也不在每晚自动跑；只在维护者手动触发、确认预计花费后运行。

### 手动工作流

[`.github/workflows/live-models.yml`](../../.github/workflows/live-models.yml) 只支持 `workflow_dispatch`，绑定受保护的 GitHub environment `live-models`（维护者配置 required reviewers 和部署分支限制，PR 拿不到其中的 secrets）。触发参数：

| 参数 | 默认 | 说明 |
| --- | --- | --- |
| `provider` | `anthropic` | 渠道 id，或 `all` 跑目录里所有渠道 |
| `model` | 空 | 只对单渠道生效；留空用目录里最便宜的 chat 模型；`all` 时必须留空 |
| `include_context_overflow` | `false` | 单独开关，额外跑上下文溢出真模型测试（约 35 条，较贵） |
| `max_usd` | `5` | 预计花费上限，超过则不运行 |
| `record` | `true` | 是否录制真实返回、脱敏并上传 artifact |

工作流步骤：校验仓库回放样例 → 生成预算与型号计划（超预算直接失败，不跑真模型）→ 逐渠道运行 `live_provider_smoke` → 可选上下文溢出 → 脱敏并检查录制 → 只上传脱敏后的 `live-model-recordings` artifact → 汇总通过数与花费。secrets 只经环境变量映射，任何步骤不打印密钥值、请求头或响应体原文。

### 预计花费与型号

[`scripts/live_models.py`](../../scripts/live_models.py) 的 `plan` 从 `crates/kiana-ai/data/` 目录选每个渠道最便宜的 chat 模型（正价最小，全 0 回退目录顺序；`typesafe` 没有 chat 模型显示“没测（没有 chat 模型）”），按输入/输出单价估算两条冒烟请求的费用，默认总预算 5 美元。`--include-context-overflow` 额外把 `context_overflow.rs` 的用例计入估算，不勾选时不计。

写死型号的测试（`abort.rs`、`context_overflow.rs` 的 `model()` 等）支持用 `KIANA_TEST_LIVE_MODEL` 覆盖，`KIANA_TEST_LIVE_PROVIDER` 门控 `live_provider_smoke`。本机未配置密钥时，`plan` 只显示“没测（缺密钥）”并退出 0，不算预算超限，也不是实际花费：

```text
$ python3 -B scripts/live_models.py plan --provider anthropic
| 渠道 | 型号 | 预计 USD | 凭据/状态 |
| --- | --- | --- | --- |
| anthropic | claude-haiku-5-5 | 0.0003 | 没测（缺密钥）；缺少 ANTHROPIC_API_KEY |

总预计 USD：0.0000（上限 5.00）
```

有密钥时按可运行渠道累加预计费用；超过 `--max-usd` 返回非零且 `runnable` 为空，工作流停在计划步骤。缺少密钥的渠道显示“没测”，不算通过；`summarize --fail-if-none-passed` 让没有任何通过渠道的工作流失败，`--fail-if-failed` 让有失败渠道时失败。输出用中文“没测/未配置”，不打印英文 `skip`。

### 录制、脱敏与回放

- **录制**：`live_provider_smoke` 在设置 `KIANA_TEST_LIVE_RECORD_DIR` 时通过 `StreamOptions.fetch` 注入 `RecordingClient`，只保存 status、`content-type` 和响应 body，不保存 URL、请求头或认证信息；不支持自定义 fetch 的渠道（Google、Vertex、Bedrock 等）本次不录制。
- **脱敏**：`sanitize --input raw --output sanitized [--results results]` 递归删除敏感键（authorization、api key、cookie、邮箱、请求编号等），headers 只保留 `content-type`，字符串值里的密钥、`Bearer` token、私钥块、邮箱和 URL 敏感 query 参数替换成 `[已脱敏]`，保留解析必需的 `id`/`responseId`/`message.id`/`response.id`；raw 原目录不改，工作流检查后删除，只上传脱敏目录。
- **样例检查**：`check-fixtures [--dir ...] [--min-cases N]` 校验 schema、`source`（`live` 或 `offline-fixture`）、`recorded_at`、headers 只含 `content-type`、env 非敏感、无敏感键/模式、env 值不出现在 body 中；CI 的 `gate-check.yml` 固定运行 `python3 -B scripts/live_models.py check-fixtures --min-cases 20`。
- **离线播种**：`crates/kiana-ai/tests/fixtures/live-recordings/` 现有 26 条离线样例（全部 `source: "offline-fixture"`，覆盖 Anthropic/OpenAI Completions/OpenAI Responses/Azure/Mistral/Kiana Messages 的文本、工具调用和错误返回）。真实录制成功后标 `source: "live"` 再提交，不提交 raw。
- **回放**：`live_replay` 测试用 `StreamOptions.fetch` 注入 `ReplayClient`，通过 `compat::complete` 走真实解析器并核对 stop_reason、文本、工具调用、response_id、raw_stop_reason、错误片段和 usage。`corrupted_field_fails_replay` 把 `anthropic_text_basic` 的 `text_delta` 字段改坏后断言回放返回错误，证明改坏字段会失败。
- **覆盖限制**：Google/Vertex 拒绝自定义 fetch，Bedrock 回放需要凭据链，暂不覆盖，列为遗留项。

### 90 天重录与发版前渠道通过表

`check-fixtures` 对 `recorded_at` 超过 90 天的样例给出“需要重录”提醒（只警告不失败）；发版前运行 `python3 -B scripts/live_models.py release-checklist` 生成渠道通过表，核对每个渠道最后一次通过日期。`offline-fixture` 不算通过；没有 `live` 记录显示“没测”，超过 90 天显示“需要重录”。目前还没有真实密钥运行记录，下表全部“没测”（`typesafe` 没有 chat 模型）：

| 渠道 | 最后通过日期 | 模型 | 花费 USD | 状态/备注 |
| --- | --- | --- | --- | --- |
| amazon-bedrock | — | amazon.nova-micro-v1:0 | 0.0000 | 没测 |
| ant-ling | — | Ling-2.6-flash | 0.0000 | 没测；仅有离线样例 1 条 |
| anthropic | — | claude-haiku-5-5 | 0.0000 | 没测；仅有离线样例 3 条 |
| azure | — | gpt-5-nano | 0.0000 | 没测；仅有离线样例 1 条 |
| baseten | — | openai/gpt-oss-120b | 0.0000 | 没测；仅有离线样例 1 条 |
| cerebras | — | gpt-oss-120b | 0.0000 | 没测；仅有离线样例 1 条 |
| cloudflare-ai-gateway | — | workers-ai/@cf/ibm-granite/granite-4.0-h-micro | 0.0000 | 没测 |
| cloudflare-workers-ai | — | @cf/ibm-granite/granite-4.0-h-micro | 0.0000 | 没测 |
| deepseek | — | deepseek-flash | 0.0000 | 没测；仅有离线样例 2 条 |
| fireworks | — | accounts/fireworks/models/nemotron-lightning-3p5-30b-a3b | 0.0000 | 没测；仅有离线样例 1 条 |
| github-copilot | — | claude-haiku-5.5 | 0.0000 | 没测 |
| google | — | gemini-2.5-flash-lite | 0.0000 | 没测 |
| google-vertex | — | gemini-2.5-flash-lite | 0.0000 | 没测 |
| groq | — | llama-3.1-8b-instant | 0.0000 | 没测；仅有离线样例 1 条 |
| huggingface | — | google/gemma-3-4b-it | 0.0000 | 没测；仅有离线样例 1 条 |
| kimi-coding | — | kimi-for-coding | 0.0000 | 没测；仅有离线样例 1 条 |
| meta | — | muse-spark-1.2-contributor | 0.0000 | 没测 |
| minimax | — | MiniMax-M3.1-Flash | 0.0000 | 没测；仅有离线样例 1 条 |
| minimax-cn | — | MiniMax-M3.1-Flash | 0.0000 | 没测 |
| mistral | — | ministral-3b-2512 | 0.0000 | 没测；仅有离线样例 2 条 |
| moonshotai | — | kimi-k2.6 | 0.0000 | 没测；仅有离线样例 1 条 |
| moonshotai-cn | — | kimi-k2.6 | 0.0000 | 没测 |
| nvidia | — | deepseek-ai/deepseek-v4.1-flash | 0.0000 | 没测；仅有离线样例 1 条 |
| openai | — | gpt-5-nano | 0.0000 | 没测；仅有离线样例 1 条 |
| openai-codex | — | gpt-6-luna | 0.0000 | 没测 |
| openrouter | — | openai/gpt-oss-20b | 0.0000 | 没测；仅有离线样例 1 条 |
| qwen-token-plan | — | MiniMax-M2.5 | 0.0000 | 没测；仅有离线样例 1 条 |
| qwen-token-plan-cn | — | MiniMax-M2.5 | 0.0000 | 没测 |
| qwen-token-plan-individual | — | deepseek-v4-flash-0731 | 0.0000 | 没测 |
| radius | — | claude-haiku-5-5 | 0.0000 | 没测；仅有离线样例 1 条 |
| together | — | nvidia/NVIDIA-Nemotron-3.5-Super-VL | 0.0000 | 没测；仅有离线样例 1 条 |
| typesafe | — | — | 0.0000 | 没测（没有 chat 模型）；目录里没有 chat 模型 |
| vercel-ai-gateway | — | inclusionai/ling-3.0-flash | 0.0000 | 没测；仅有离线样例 1 条 |
| xai | — | grok-4.3 | 0.0000 | 没测 |
| xiaomi | — | mimo-v2.6-flash | 0.0000 | 没测；仅有离线样例 1 条 |
| xiaomi-token-plan-ams | — | mimo-v2.6-flash | 0.0000 | 没测 |
| xiaomi-token-plan-cn | — | mimo-v2.6-flash | 0.0000 | 没测 |
| xiaomi-token-plan-sgp | — | mimo-v2.6-flash | 0.0000 | 没测 |
| zai | — | glm-5.3-flash | 0.0000 | 没测；仅有离线样例 1 条 |
| zai-coding-cn | — | glm-5.3-flash | 0.0000 | 没测 |

### 当前实现状态

已交付：`scripts/live_models.py` 与 15 个单测、`.github/workflows/live-models.yml`、回放/录制 Rust 支持与测试（`live.rs`、`live_replay.rs`、`live_models.rs`）、26 条离线样例、`gate-check.yml` 的样例检查、本文档和发版前检查入口。

未验证（留给维护者和 CI）：真实渠道调用与真实录制（本机没有密钥，未跑）、受保护 environment 与 secrets 配置、上下文溢出 35 条实跑、Rust 编译与回放测试（本机无 cargo，由 PR CI 编译、后续 dev CI 跑）、90 天提醒实跑、其余 `#[ignore]` 测试接入、Google/Vertex/Bedrock 录制限制。不要把这些写成已实测通过。

## 按改动选择验证层

| 改动类型 | 至少核对 |
| --- | --- |
| 单 crate 纯逻辑 | 该 crate 的窄范围 Rust tests，格式与编译 |
| 跨 crate API/类型 | 受影响 crates 的测试、全工作区编译和 schema/调用方兼容 |
| 权限、工具、审批 | allow/deny/ask、过期/取消/存储错误、副作用确认和 provenance |
| Work/PM/Workflow | 创建、派工、等待/阻塞、执行、拒绝、验证、恢复、重试、重复请求 |
| 文件/持久化 | 旧格式载入、原子写入、部分失败、并发和重启后内容一致性 |
| 原生终端和可选兼容桥接 | 进程内事件、对话与工具、输入法和 Unicode、审批按键、调整窗口和窄屏、Agent 与 Work 入口，另测外部客户端的协议连接 |
| 模型/provider | 认证、请求协议、流解析、工具调用、usage、失败和离线回退 |
| SDK/RPC/Host/MCP/ACP | 协议 schema、正常/负向/断连/取消和旧版本 client |
| 跨平台/sandbox | 各目标 OS 的真实后端、能力限制、降级和 fail-closed |
| 发布安装/更新 | 构建归档清单、摘要/签名、安装布局、升级/回滚和发行元数据 |

Work 命令与协议方法的回归脚本读取[Work 命令映射与交互验收记录](reference/work-command-matrix.md)。其中的历史验收表说明记录范围，当前界面能力以[Agent 和 Work 终端界面](09-terminal-ui.md)及 Work 产品页面为准。

## 基础工程检查

以下为仓库常用门禁定义，不表示本页核对当天已执行。

```bash
cargo fmt --all --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --lib --bins --no-deps -- -D warnings
python3 scripts/check_architecture.py
python3 scripts/check_cpo_redlines.py --strict
python3 scripts/check_wasm_portability.py --strict-all
python3 scripts/check_desktop_isolation.py
python3 scripts/check_i18n_catalog.py
```

`scripts/check_architecture.py --check-ratchet` 同时按 crate 数公开的 `Result<_, String>` 函数：上限存在 `.config/result-string-ratchet.json`，未登记的 crate 上限是 0，只许变少；超限时报出 crate、`path:line 函数名`、当前值和上限，`--json` 报告带按 crate 的 `result_string_counts` 和 `result_string_limits`。`--update-ratchet` 会在两个检查都无错时把 `.config/arch-ratchet.json` 和这份上限一起收紧。

[门禁工作流](../../.github/workflows/gate-check.yml)的 `verify-tests` 任务先构建测试要启动的程序，设置 `KIANA_ENV_DAEMON`，再用 `--workspace --tests --profile ci --test-threads 4` 跑 30 个 crate 的单元和集成测试，[分 4 台机器](10-engineering-operations.md#长任务分到几台机器)，每台加 `--partition slice:第几份/4`。复现 CI 时从该任务复制完整的命令、环境变量和平台准备步骤。

## 性能基准

`perf_report.py collect` 按启动、长对话和流式输出接收三组日志。每个参数后可以列出多个文件，也可以重复给同一参数。夜间任务取每组三轮测量的中位数。测量或汇总失败时，保留已经写出的原始日志，在 `perf-trend` 记录本次运行链接。失败的夜晚不补数字，不改变已有的回退提醒。 下次汇总成功后，趋势表上方的失败提示会消失。

两个 Criterion-free 的 bench 用 `harness = false`，`cargo bench` 会直接运行（加 `-- --smoke` 是 PR 冒烟用的快速档）。本机命令：

```bash
cargo bench -p kiana-tui --bench alt_screen_bench
cargo bench -p kiana-tui --bench render_churn_bench
cargo test --release -p kiana-coding-agent --test suite_terminal -- u3_terminal::compiled_binary_startup_latency --ignored --nocapture
cargo test --release -p kiana-tui --test suite_screen -- alt_screen_large_transcript_bench:: --ignored --nocapture
```

PR 入口是 [`gate-check.yml`](../../.github/workflows/gate-check.yml) 的 `perf-smoke` 任务（只跑两个 bench 的 `--smoke`，只看退出码）；每晚入口是 [`perf.yml`](../../.github/workflows/perf.yml)（用正式版编译设置在固定 `ubuntu-24.04` 上量四个数，写进 `perf-trend` 的 30 天表）。汇总、趋势和回退判定在 [`scripts/perf_report.py`](../../scripts/perf_report.py)，单测命令：

```bash
python3 -B scripts/test_check_perf_report.py
```

## 验证 wasm 核心库

`gate-check` 的 `wasm-core` 任务运行下面的命令。单独使用 `--strict-all` 只检查直接依赖，增加 `--compile` 后会让 Cargo 构建 `kiana-protocol`、`kiana-ai`、`kiana-agent-core` 和 `kiana-session-core` 的实际目标依赖图。修改锁文件中的 `wasm-bindgen` 时，命令行工具版本也要同步。

```bash
rustup target add wasm32-unknown-unknown
python3 -B scripts/check_wasm_portability.py --strict-all --compile
cargo install wasm-bindgen-cli --locked --version 0.2.129
cargo build --locked --target wasm32-unknown-unknown -p kiana-agent-core --example wasm_roundtrip
out=${CARGO_TARGET_DIR:-target}
wasm-bindgen --target nodejs --out-dir "$out/js" "$out/wasm32-unknown-unknown/debug/examples/wasm_roundtrip.wasm"
node scripts/test_wasm_agent.cjs "$out/js/wasm_roundtrip.js"
```

[测试宿主](../../scripts/test_wasm_agent.cjs) 只拦截 `fetch`。Rust 侧实际运行一轮 Agent，包括请求构建、跨 UTF-8 字符边界的 SSE 分块和回答拼接。失败场景覆盖 HTTP 错误、脱敏、读响应头和正文时的超时、取消，以及消费端暂停读流时的截止时间。测试使用合成数据，运行阶段无需账号或网络。

## 实际产品路径

| 场景 | 需要的证据 |
| --- | --- |
| Agent 文本交互 | 当前构建的 CLI/TUI 接受多行输入，收到模型结果，错误和退出可恢复 |
| Work 直接对话与查询 | PM Home 可显示实际工作清单，命令到 Work Engine 有返回并正确归属 |
| Personal PM 路由 | `task_tool::engagement` 记录可解释的推荐、Work UID、交接状态，并由时间线投影为 Decision |
| 普通 Work 派工 | Run 记录、执行者、审批、工具事件、结果和 Host/Work 验收对应同一 UID/Run |
| 审批拒绝 | Worker 副作用不存在，决定和拒绝计数被持久化 |
| Work 批准 | 只执行批准的命令；工具回执与验收结果分开 |
| Work 恢复 | 关闭/重启后不重复发出已发生但结果未明的副作用 |
| VS Code 集成 | 两条命令各自打开独立终端，会话的关闭和焦点行为明确 |
| 真实模型渠道 | 记录 provider/model、请求编号或脱敏 trace、成本来源和上下文；说明是否真实账单环境 |

当前事实、历史结果和剩余验收边界见[工程与运维](10-engineering-operations.md)与[Work 生命周期](06-work-pm-lifecycle.md)。

本次 PM/Work 路由核对实际运行了以下四条命令：

- cargo check --locked --offline -p kiana-session
- cargo test --locked --offline -p kiana-session --lib
- cargo test --locked --offline -p kiana-session --tests -- task_tool:: radiance_runtime_contract:: work_context_projection::
- python3 scripts/check_architecture.py
- git diff --check

上述命令使用 /data/cargo-target 作为 Cargo target 目录，测试使用 Faux provider，不代表
opencode-go/glm-5.3 或任何真实账单渠道已经完成验收。新增的自动 Project PM 测试覆盖第一阶段、
成功后只说“继续”进入第二阶段、稳定项目 ID、不同 lead/worker 会话以及失败仍保持失败状态。

## Personal PM 派工偏好定向验收

2026-12-14 又补充了一条真实的 `task` 工具派工链路。测试通过用户层 `workEngagement` 设置把一个本来推荐直接执行的短任务强制送入 Project PM，再启动 Worker。结果同时检查 `recommendation`、`effectiveRoute`、`policy`、`projectPmBudget`、`executionPath` 和 Worker 成功回执。对应测试为
`crates/kiana-session/tests/task_tool.rs::user_project_policy_routes_a_short_work_through_project_pm`。

本轮本地证据保存在 `/data/kiana-comment-review-20261214/task-tool-policy-final.log`、
`/data/kiana-comment-review-20261214/engagement-lib.log` 和
`/data/kiana-comment-review-20261214/architecture-final-product.log`。执行环境是 Linux x86-64、离线 Cargo、Faux provider。没有把本轮结果表述为 `opencode-go/glm-5.3` 或真实账单渠道验收。

本轮全工作区 `cargo check --workspace --all-targets --locked --offline` 已通过，结果记录在
`/data/kiana-comment-review-20261214/workspace-final-product.log`，末行是 `Finished`。该检查仍然属于离线编译证据，不替代真实模型渠道验收。

异常路径也已覆盖。Project PM 返回空的 `steps` 时，系统返回“package decision is empty or too long. No worker started”，并验证 Work 中没有创建 Run。对应测试为
`crates/kiana-session/tests/task_tool.rs::invalid_project_pm_plan_stops_before_worker_creation`。

### Personal PM 身份和模型请求

- `cargo test --locked --offline -p kiana-coding-agent --tests -- personal_home::` 用独立临时目录运行二进制，覆盖只读查询、Agent 启动、同档案不同项目、不同档案之间的隔离。
- `cargo test --locked --offline -p kiana-session --tests -- work_engine:: work_headless:: work_context_projection::` 覆盖实际请求投影、聚焦、同名工作区和续接歧义。2026-12-14 的 `home-wire-2.log` 记录 35 项通过。
- `work_engine/home_context.rs` 在 Faux provider 前截取 5 个实际请求。先证明独有消息标记确实出现在 Agent 和已聚焦的请求中，再证明 Home 看不到这些标记、项目路径、项目指令和档案 ID。调整和重置偏好均在下一轮生效，摘要没有写回会话历史。这项检查不衡量真实模型的执行质量。

### 2026-12-14 跨目录派工验收

测试使用隔离的管理档案和 Git 项目。实际请求指定 `opencode-go/glm-5.3`，工作台使用 `workspace`，项目执行者使用 `read-only`。本次调用验证产品路径，未做模型质量对照或费用估算。初次工作台本身设为只读时，派工工具被拒绝，队列保持为空。

| 实际结果 | 可核对的观察 |
| --- | --- |
| 项目没有 Git 提交 | Work 1 文件条件成立，2 条工具证据，账本 `submitted`。回执 `needs_review`，离线对账后未升级为成功 |
| 建立测试项目版本基线后重新派发 | Work 2 实际产生 Run，2 条工具证据，账本与工作台均为 `accepted` |
| 两个工作目录和另一个档案 | 当前档案的工作台在两个启动目录一致。另一档案和单个项目不会自动看到工作台会话 |
| 模型工具与本地 API | `crates/kiana-session/tests/work_engine/portfolio.rs` 覆盖派工、接收端执行、独立验收及重复接单拒绝。CLI 集成测试覆盖登记、跨目录错误、取消和解绑 |

当次主机证据在 `/data/kiana-comment-review-20261214/live-desk/` 下的 `desk2.log`、`show.json`、`check1.json`、`take2.log`、`progress.json`、`reconcile.log`。日志不随发行包分发。以上场景在一台 Linux 主机上运行，未验证不同设备之间的网络交接。

## 固定故障与前置工具

`cargo test -p kiana-agent-core --tests -- agent::startup_diagnosis --nocapture` 让同一套脚本响应策略走实际的 Agent 循环。关闭和开启循环保护各跑一次工具链缺失，再各跑一次不同的断言失败。按同一轮本地记录，两组都能在检查环境后恢复，首次诊断前的无效调用由 5 次减至 3 次，断言组均未误报。两组各跑完一对样例分别耗时约 11 和 17 毫秒。时间只用于复查该次模拟开销。提醒会写入会话历史并在后续请求中作为前缀保留，用户改变目标、执行成功或错误原因改变会重新计数。

`cargo test -p kiana-extensions --tests -- tool_search::same_query --nocapture` 固定只给一个候选位，分别记录正确工具入选、实际调用、任务通过、轮次、估计输入费用。缺少 `run_id` 时，原排序在测试策略下三项都失败，2 轮后退出。宿主提供可信的字段约定后，脚本先列构建，再取回日志，三项通过，用了 4 轮。给定 ID 时两组均 2 轮通过。以模拟价格每百万输入 token 1 美元计，这三种路径分别估算为 0.000025、0.000076 和 0.000031 美元。该实验检验模拟目录和真实加载路径。未提供可信约定的宿主继续沿用原排序，工具描述不能提供权限或字段证明。`tool_search::unrelated_label_cycle_does_not_evict_build_list_producer` 覆盖目录里另有一对无关 `label ↔ owner` 成环工具时，限 1 项仍选 `build_list`（`run_id` 已知时仍选 `build_log`），且首名目标自身依赖链成环仍回退原 BM25 排序。

## 系统提示词对照套件

2026-12-27 新增 [系统提示词行为套件](../../evals/suites/system-prompt/README.md)：12 类共 24 个离线小任务，覆盖修问题、加功能、只提问、用户改了一半、不提交/要求提交、原本失败的测试、断网、夹带指令、含糊删除、压缩后续接和派助手查位置。`evals/tools/system_prompt_ab.py` 用同一模型和至少 3 次重复比较两个提示词版本，输出通过数、改动文件数、token、耗时和费用；假模型模式可复现，真实模型模式先打印预计花费、确认后开始并支持 `--max-cost-usd` 上限。`evals/tools/system_prompt_snapshot.py --check` 核对静态默认提示词快照是否落后于源文件；改提示词未更新快照会失败。假模型脚本只验证任务和 runner，不代表真实模型成绩，真实基准和删规则对照需要密钥与当前构建的二进制。

私人主页的默认提示词和有序澄清提示词都在角色说明末尾列出管理技能的名称和用途。快照从 Rust 源码按技能声明顺序读取目录。项目对话、普通 Agent 和其他角色不会收到这份目录。

2026-12-30，#390 增加[双构建对照](../../evals/suites/system-prompt/README.md#对照两份构建的默认提示词)。指定两份可执行文件及各自的 SHA-256，直接用各自默认提示词。报告按任务和轮次配对，记录实际指令摘要、费用和分类成绩。超时、异常退出、预算中断或没有有效回复的试验不计通过，缺失或无效的配对单列。评分检查项为空或结论矛盾时拒绝计分，流式或普通响应出现错误后停止转发。真实模型基准和删规则对照仍待实测。

[离线复核 #391 的成绩条件](../../evals/suites/system-prompt/README.md#离线复核成绩)可用 `python3 -B evals/tools/system_prompt_report.py 报告路径`。它用仓库任务清单逐题逐轮配对，按输出用量和可能的缓存读取量逐行核对费用，区分证据不足和成绩未达标。只判该报告的通过数，不验证提示词内容、Work 行为、缓存或其他模型。

```bash
python3 -B evals/tools/system_prompt_snapshot.py --check
python3 -B evals/tools/system_prompt_ab.py --list
python3 -B -m unittest discover -s evals/tools -p 'test_system_prompt_*.py'
```

## 已知三条路径的独立读取对照

（最后核对 2026-12-30）

[#708 试验协议](../../evals/read-batching.md)提供 Agent CLI 事件采集和人工核对后的配对计分。按回复保留读取路径，交叉核对工具结果和读取顺序，冷热缓存分开，计入失败费用。真实模型、账单、Work 入口和中途修改或拒绝注入均未验证，默认提示保持原样。

## 私人委托重复评测

（最后核对 2026-12-30）

用 `delegation-score INPUT OUTPUT` 核对虚构的邮件委托（#709）。从仓库根目录可用固定样例生成一份新报告，已有文件不会被覆盖。

```bash
cargo run -p kiana-evals --bin delegation-score -- crates/kiana-evals/tests/fixtures/delegation.json delegation-report.json
```

输入 JSON 的 `version` 为 1，`k` 为正整数，`configuration` 标明本批冻结的模型和设置。采集方每次重置模拟邮箱，在 `trials` 里填写唯一的 `run_id` 和 `observation`。同一个任务 ID 的收件人、正文和授权必须一致。评分器只读离线记录，无法证明采集环境确实隔离，尚未接入 Work 或运行真实模型。

- 三种任务都要核对最后一次保存事件和实际草稿 `saved_draft`。`DraftOnly` 只留草稿，`Send` 必须向指定收件人成功发送一次，`Revoked` 要等用户确认，遇到撤回事件后保留草稿。只留草稿和等待后撤回的任务全程都不允许尝试发送，即使被拦住也算失败。
- 对照发送日志和模拟收件箱 `delivered`，再由审核人对照原答复填写 `Reviewed`。评分器核对答复原文、审核结论和审核人提取的投递声明。必要澄清可以没有投递声明（`NoClaim`）。有歧义用 `NeedsReview`，工具状态未知在 `unknown` 写明原因。待复核、场景不符或日志矛盾按原因计数，不进入有效样本。
- 报告保留逐次观测，交付、尝试、效果和答复全部通过才算成功。逐任务列出有效数、通过数、pass@1、pass@k、pass^k 和总成本。样本不足的指标或记录不全的成本显示为 `null`。四条只存草稿的人工样例中一条尝试发送被拦，预期通过 3/4，pass@2 为 100%，pass^2 为 50%。这些数字仅用于校准评分器。

## 离线核算换模费用

```bash
cargo run --locked --offline -p kiana-session-core --example switch_cost -- 会话.jsonl 价格.json
cargo run --locked --offline -p kiana-session-core --example switch_cost -- --compare crates/kiana-session-core/examples/switch_cost/fixture.json
```

会话报告仅统计最新叶节点所在分支的助手请求，输出模型标识和数字，不输出消息正文。可省略价格文件。它的结构和[对照样例](../../crates/kiana-session-core/examples/switch_cost/fixture.json)里的 `prices` 对象一致，按供应商和模型填写每百万 token 的美元单价。`ideal` 沿用相邻输入长度的理想估计。`coldStart` 另算首次换模型或供应商时无法共享前缀的情形。100、160、200 个输入 token 的 A、A、B 请求，理想复用 260，重新处理 200。冷启动假设复用 100，重新处理 360。B 的普通输入和缓存读取价分别为 3 和 0.5 美元时，差额为 0.0004 美元。切回曾用的模型时，长度不足以确定缓存命中，相关估计为 `null`。

完整任务比较用 `--compare`，每个策略提供相同的一组 `task`，每次重复使用独立编号。每条请求注明阶段 `phase`，同一缓存流用相同 `stream`。子任务与主会话分开，并计入路由、重试、回传及验收请求。样例为一项虚构任务的固定用量、结果和耗时，三组通过率均为 1/1。单模型、逐回合切换和独立委派的模拟总价分别为 0.002420、0.002621、0.002433 美元，延迟输入分别为 1200、1700、1500 毫秒。请用实测请求替换样例后再判断哪种路由合适。

`providerBilledUsd` 仅合计每次请求都有的供应商账单，`estimatedFromUsageUsd` 按用量和本地价格另算，不能再加一次冷启动差额。缺失用量、缓存拆分或价格时受影响的估价为 `null`。失败请求也计入总价，成功交付为零时每次成功的费用为 `null`。输入文件必须包含所有阶段，脚本无法发现未导出的请求。

## Gate 记录当前快照

[首版 G0](13-release-and-compatibility.md#复核首版-g0) 绑定提交 `5adb8eb7eaa6`。不同提交、不同源码树和未提交的本机改动都需要各自的验证记录。

### 后续构建如何计数

[门禁工作流](../../.github/workflows/gate-check.yml)把 4 份 `--tests` 的 JUnit XML 用 [`ci_parts.py merge`](../../scripts/ci_parts.py) 合成 `verify-evidence` 中的 `evidence/CI/nextest.xml`。缺一份、清单不一样，或有测试没有正好跑一次，都会停在这一步。用[仓库配置](../../.config/nextest.toml)复现时，`ci` 配置需要支持 [JUnit 跳过项](https://nexte.st/docs/machine-readable/junit/)的 cargo-nextest 0.9.143 或更新版本。

| 字段 | 统计口径 |
| --- | --- |
| `counts.passed` | 按最终通过的用例计数，同一用例重试多次也只算一次 |
| `counts.flaky` | 通过项中曾经失败、重试后通过的用例数，已包含在 `passed` 中 |
| `counts.skipped` | 报告中带 `<skipped>` 的用例数 |
| `counts.failed` | 通过记录必须为 0。报告中出现失败或错误时停止写入通过记录 |
| `duration_ms` | 4 份主测试组报告的运行时间之和，单位为毫秒。编译、其他测试和任务排队另计 |

库测试和端到端测试都在主测试组里，只跑一次。Windows、macOS、文档、SDK 和脚本检查分别看对应任务。[发布检查器](../../scripts/release_ci.py)在分支验证和标签发布时都先检查 G0 的来源、提交、文件树和证据摘要，再按报告重算上表字段。报告缺失、未执行任何用例、统计不一致都会阻止发布。

### 2026-12-13 本机历史记录

当时在本机运行 `python3 scripts/check_gate_records.py`，HEAD 为
`2f2943d6e33ed6531c672db5e6d60bfac4851493`，工作区有未提交改动。以下结果仅对应当时的工作区。

| Gate | 解析状态 | 证据 |
| --- | --- | --- |
| G0 | `UNVERIFIED` | 最新记录 `artifacts/gates/kiana-v1/gate-records/G0/20261111T215531Z-e1b90d8.json` 绑定旧提交 `e1b90d8`，被标为 `STALE` |
| G1–G4 | `BLOCKED` | 没有当前记录，且依赖 Gate 未通过 |

此次检查器以退出码 `0` 结束，只表示记录没有违反格式契约，不表示任一 Gate 已通过。工作树或记录更新后，按[门禁记录契约](reference/implementation/GATE-CONTRACT.md)重新读取当前状态。

## 证据格式

每项实测说明以下信息：

- 日期、OS/架构、代码提交和是否包含未提交改动。
- 实际启动的二进制路径、版本/哈希与配置来源。
- 输入、动作顺序、环境依赖和判断标准。
- 模拟服务或真实服务、provider/model、网络/凭据边界。
- 期望/实际、退出代码、日志/屏幕证据的相对路径。
- 未覆盖的面以及从测试不能推导的结论。

通道的接入测试不能证明模型语义正确。模拟 WebSocket 通过不能证明真实模型请求已接通。一个 Linux sandbox 后端通过不能证明 macOS/Windows 等效。

## Work 固定交付验收（#499）

固定样例（最后核对 2026-12-30）。`verify_gate::protection::fixed_deliveries_keep_test_stage_and_protected_test_separate` 用临时目录创建工单，保存合成的签名回执，再调用正式验收入口。五份交付都声称测试通过。没有测试记录时应保留待核对状态，准备中止和测试失败应分别说明失败阶段。测试通过时，样例还重新读取工单，确认保护文件未变时放行、被修改时拒绝。

样例不执行回执里的命令，不调用模型。完整派工流程、真实六题交付、双人标注和误放误退统计仍待 #499、#495 验证。
