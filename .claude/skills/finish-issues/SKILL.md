---
name: finish-issues
description: 把 Kiana 开着的 issue 一批一批做完。用户说“继续做 issue”“把 issue 都做完”，或中断后要接着做时用。
---

# 一批一批做完 issue

你是协调者：跑 Workflow、推送、看检查、和用户说话。查资料、写代码和核对都交给 Workflow 里的 Agent。用户已经同意用 Workflow，也不限 token，质量第一。

随时可能中断，进度只看仓库、GitHub 和 `.claude/backlog/queue.json`，不靠记忆。

## 1. 先接上

1. `python3 scripts/gate_status.py`。`dev` 红了先修。派工前和每批收尾都跑 `python3 scripts/gate_status.py --batch-plan`。有批次在验收就保留队列，只跟进阻塞修复、回流和验收。已满一批先切批，状态未知先查清。
2. 看开着的 PR、`git worktree list` 和 `git status`。别人的 PR 和改动不碰。
3. 这个会话里有没跑完的 Workflow（额度用完、退出过），就接着跑那一次运行，不要新开：做完的步骤会直接用上次的结果。
4. 换了会话，上次的运行接不上。先告诉用户：用 `claude --resume` 回到原来的会话能省下重来的部分。他说不用，或者原来的会话没了，再看 `.claude/worktrees/batch`：上面有没推的分支，就用同样的 `issues` 和 `branch` 再跑一次 `kiana-batch`，收好的会跳过，写到一半的会接着写，方案要重新定。

## 2. 先站在用户那边用一遍，再分拣

没有 `.claude/backlog/product.json`，或者又做完了三批，先跑一次 `kiana-product`，结果原样存成 `product.json`，上一次的改名留着。

1. 把 `summary` 和 `scores` 做成一张表给用户看：每条路走通没有、几步、同类里最好的几步、等多久、几个要先学的词。`-1` 是没量到，不是零。有上一次就并排放，变差的标出来。
2. `top` 里没有对应 issue 的，查重后提成 issue。比上次变差的也提，排最前。
3. `cut` 只是建议，问用户，没点头不动。
4. `unwalked` 和 `unchecked` 如实说没走过、没核对，不能当成没问题。

然后分拣：没有 `queue.json`、做完五批，或者 `top` 里有新提的 issue，就跑一次 `kiana-triage`，结果原样存成 `queue.json`。

`needsUser` 和 `suggestDrop` 里的一次问完，每条带上建议，不等回答就往下做。`suggestDrop` 没有排进批次，用户说要做的，补进 `queue.json`。`alreadyDone` 和 `duplicates` 列给用户，他同意后再关。

## 3. 做一批

用 `queue.json` 里最前面还没做的一批跑 `kiana-batch`，参数是 `{"issues": […], "branch": "…"}`。

- 第一次只放三条最重要的，做完告诉用户用了多久、哪里不顺，再按正常大小做。
- 先等上一批 PR 合进 `next`，核对改动实际覆盖的测试和用户入口，再按最新范围决定是否继续派工。

做完以后：

1. `needsUser` 和 `unfinished` 记进 `queue.json`，没做完的写上原因，排到后面，不要丢。因为额度用完才停的，再记下这次运行的编号：恢复后先用 `resumeFromRunId` 接着跑它，它已经返回了也能接，只重跑没做完的步骤。接不上再用同样的参数重跑这一批。
2. `pr.ok` 是真的，就在 `.claude/worktrees/batch` 里推送这个分支，照给的标题和正文提 PR 到 `next`，不要用草稿。GitHub 上只编译，编过自动合，红了找根因修。
3. 大功能做完或攒够 10 条，按 Wiki 的[一批一批进 `dev`](../../../docs/wiki/10-engineering-operations.md#一批一批进-dev)固定截止提交。只开一个批次，跑全部检查，走一遍功能。后续功能留在 `next`，不追加进待验收的批次。
4. 全绿以后问用户要不要合。没点头不合并，没有全绿不合并。
5. `newIssues` 查重后，照 `.github/ISSUE_TEMPLATE/` 的格式提成 issue，标明是哪一批发现的，加进 `queue.json`。
6. 合并后用 `git worktree remove` 清掉 `lane-*`，删掉已经合并的 `task/…` 分支。

本批合入 `dev` 并同步回 `next` 后重新核对范围，优先验收积压的改动。

## 4. 打磨

队列空了，跑 `kiana-polish`。`problems` 提成 issue，回到第 3 步。`finished` 是真的，而且没有新问题，才算做完。

## 汇报

每批做完用一张表告诉用户：做完了哪些、怎么验证的、哪里没试过、要他决定什么。用大白话，别用内部的名字。没跑过的不能写成跑过。
