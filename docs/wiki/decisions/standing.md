# 长期决定

用户已经定下、会影响很多改动的事。改动和它冲突时，先问用户，不自己改。

这里只写结论，最多 40 行。理由和细节在出处里。决定了不等于做完了，进度看对应的 issue。

| 编号 | 决定 | 日期 | 出处 | 影响的文件 | 什么时候可以重新谈 |
| --- | --- | --- | --- | --- | --- |
| D01 | Agent 和 Work 是两个独立入口，只共用底层 | 2026-12-18 | [产品模式](../02-product-modes.md) | `crates/kiana-coding-agent/src/agent_tui/**` `crates/kiana-coding-agent/src/app/**` | 用户提出 |
| D02 | Work 里用户只和一个管家聊天，查资料、派活、跟进都由它做 | 2026-12-22 | #278 | `crates/kiana-coding-agent/src/app/**` `crates/kiana-session/src/**` | 用户提出 |
| D03 | 管家自己保持一份短上下文，丢掉的随时查得回 | 2026-12-22 | #279 | `crates/kiana-session/src/**` `crates/kiana-session-core/src/**` | 有数据说明短上下文做得更差 |
| D04 | 用户能从正常入口用到，才算做完 | 2026-12-22 | #286 | `crates/**` `cloud/**` `ide/**` | 用户提出 |
| D05 | 用户能直接看到 Agent 每一步实际做了什么，不只听它自己说 | 2026-12-22 | #236、#242 | `crates/kiana-coding-agent/src/**` `ide/**` `cloud/web/**` | 用户提出 |
| D06 | 云端按 token 用量计费，不按次数；例外：上游按次收费的模型自带搜索按实际次数 × 目录单价单列计入费用和额度（用户批准，#277） | 2026-12-22 | #174、#180、#277 | `cloud/**` | 用户提出 |
| D07 | IDE 在 VS Code 的基础上做，操作习惯学 JetBrains | 2026-12-22 | #223 | `ide/**` | VS Code 上游不能满足必需功能 |
| D08 | 做完的改动先合进 `next`，只编译不测试；攒够一批再进 `dev` 跑全部检查；`master` 是正式版，`release/v…` 发布，任务分支合完就删 | 2026-12-26 | [分支](../10-engineering-operations.md#分支) | `.github/workflows/**` `scripts/devloop.py` `scripts/land_next.py` | 用户提出 |
| D09 | 大功能做完就自动发一个功能版，包括更新 `master` 和公开下载，不再问用户。大版本由用户决定 | 2026-12-22 | [自动发布](../13-release-and-compatibility.md#自动发布功能版) | `scripts/auto_release.py` `scripts/release.py` `.github/workflows/release*.yml` | 用户提出 |
| D10 | 先写好 Wiki 再写代码，写明还没做、在做还是做完了；做完要把内容和状态一起改对 | 2026-12-22 | [先写文档](../10-engineering-operations.md#先写文档再写代码) | `docs/wiki/**` `crates/**` `cloud/**` `ide/**` | 用户提出 |
| D11 | 先照顾自己写代码的人，其次是把事情交代给管家的人；团队和企业的新功能往后放 | 2026-12-26 | [给谁用](../product/users-and-experience.md#给谁用) | `docs/wiki/product/**` `.claude/workflows/**` | 用户提出 |
| D12 | Intel Mac 的 IDE 安装包改成每晚和发布前打，平时的 PR 和 `dev` 不等它 | 2027-01-01 | #1265 | `.github/workflows/ide.yml` `.github/workflows/nightly.yml` | 用户提出 |

新决定只在用户明确说了以后才加。Agent 自己的判断写在 issue 或 [ADR](README.md) 里，不写在这里。想改已有决定时写明原因、影响和证据，提进当天复盘的“要用户决定的”，同意后才更新对应行；不再成立或已被替代的旧决定和原日期移到[已退役或替代的决定](retired.md)。
