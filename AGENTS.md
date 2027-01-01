# Kiana 开发规则

工作区包含 30 个 crate，产品和架构见 [Wiki](docs/wiki/00-README.md)。文档和代码不一致时，以代码、协议格式、迁移和 CI 为准。

## 开工

1. 第一次用这个克隆：`python3 scripts/precheck.py --install-hooks`
2. `git status --short --branch`。已有的改动不是你的，不重置、不清理、不顺手格式化。
3. `python3 scripts/gate_status.py`。红的先修，不在上面加新功能。未知不等于绿。
   开修前写上谁在修：`python3 scripts/gate_status.py --claim 名字`
4. `python3 scripts/rules_for.py 要改的文件…`，只看和这次改动有关的规则、教训和决定。
5. 要改行为的任务，先在 Wiki 写好做完是什么样，标上 `**在做**（#编号，最后核对 日期）`，再写代码。
6. 几个 Agent 一起干，先看[怎么分工](docs/wiki/10-engineering-operations.md#几个-agent-一起干)。

## 分支

- `next`：从 `origin/next` 拉分支，向 `next` 提非草稿 PR。CI 只编译，编过自动合。
- `dev`：派工前跑 `python3 scripts/gate_status.py --batch-plan`，约 10 条[切一批](docs/wiki/10-engineering-operations.md#一批一批进-dev)。验收时暂停普通派工。全检、走通、问过用户再合。
- `master`：用户现在能下载到的版本，默认分支。不直接改，发布功能版时自动前进到 `dev` 上全绿的提交。
- `release/v版本号`：大版本用，只修问题。先合回 `dev` 再发布。功能版的由 CI 建和删，不要碰。

一个大功能做完、用户能直接用上时，在进 `dev` 的 PR 里跑 `python3 scripts/release.py bump minor`，只修问题用 `patch`。合进 `dev` 变绿后[自动发布](docs/wiki/13-release-and-compatibility.md#自动发布功能版)，不用再问。普通小改动不改版本号。大版本（`major`）先问用户。

## 不能碰的线

全部规则和守住它们的检查在[规则表](docs/wiki/maintainer/rules.md)，最容易踩的是：

- 存盘、发给模型和走协议的 JSON 只用 `kiana-json`。改存盘格式要有带版本的迁移。
- 保持 `LocalSet` 和现有的 `!Send` 边界，能取消的调用一路传 `CancellationToken`。
- 依赖版本固定。改依赖方向或公开接口前先读[架构](docs/wiki/03-architecture.md)和[兼容](docs/wiki/13-release-and-compatibility.md)，协议和三个 SDK 一起改。
- Agent 和 Work 是两个独立入口，只共用底层。`third_party/codex/REVISION` 只在有意升级时改。
- 不为了变绿而跳过测试、加白名单、调高上限。真要放宽，写清原因、谁同意、哪天到期。

用户已经定下的事在[长期决定](docs/wiki/decisions/standing.md)。和它冲突时先问用户，不自己改。

## 收工

1. 从用户入口走到看得见的结果，确认真的能用。同一个提交里把 Wiki 改成实际行为，去掉“在做”标记，说明里写 `Closes #编号`。
2. 跑 `python3 scripts/precheck.py --fast`，编译交给 PR 的 CI。
3. 一个提交只做一件事。提交说明写三行，跑完的才算跑过：

   ```text
   终端里批准联网后，同一条命令能直接连上 (#287)

   跑过：cargo test -p kiana-sandbox，212 通过
   反证：去掉放行那一行，network_allow_retry 失败
   没试：macOS、真实模型
   ```

   修问题必须有“反证”。修红的提交再加一行 `Fixes-red: <测试或任务名>`。
4. 汇报时说清做完什么、没做什么、哪里没验证。设计稿和旧报告不能证明功能做好了。
5. 要提 issue 时，照 `.github/ISSUE_TEMPLATE/` 里对应的模板写。用接口提不会自动套模板，自己写齐各段并带上标签。

钩子会检查第 2、3 步。不用 `--no-verify` 绕过；钩子本身有错就修钩子。

## 复盘

用户说“复盘”时，按[复盘步骤](docs/wiki/maintainer/daily-review.md)做：先跑脚本拿事实，再写教训，最多给用户三个选择。同一个错第三天还在犯，就变成规则，并配上自动检查。
