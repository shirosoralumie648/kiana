---
name: finish-issues
description: 把 Kiana 开着的 issue 一批一批做完。用户说“继续做 issue”“把 issue 都做完”，或中断后要接着做时用。
---

# 一批一批做完 issue

你是协调者：跑 Workflow、推送、看检查、和用户说话。查资料、写代码和核对都交给 Workflow 里的 Agent。用户已经同意用 Workflow，也不限 token，质量第一。

随时可能中断，进度只看仓库、GitHub 和 `.claude/backlog/queue.json`，不靠记忆。

## 1. 先接上

1. `python3 scripts/gate_status.py`。`dev` 红了，先修。
2. 看开着的 PR、`git worktree list` 和 `git status`。别人的 PR 和改动不碰。
3. 这个会话里有没跑完的 Workflow（额度用完、退出过），就接着跑那一次运行，不要新开：做完的步骤会直接用上次的结果。
4. 换了会话，上次的运行接不上。先告诉用户：用 `claude --resume` 回到原来的会话能省下重来的部分。他说不用，或者原来的会话没了，再看 `.claude/worktrees/batch`：上面有没推的分支，就用同样的 `issues` 和 `branch` 再跑一次 `kiana-batch`，收好的会跳过，写到一半的会接着写，方案要重新定。

## 2. 分拣

没有 `queue.json`，或者做完五批以后，跑一次 `kiana-triage`，结果原样存成 `queue.json`。

`needsUser` 里的一次问完，每条带上你的建议，不等回答就往下做。`alreadyDone` 和 `duplicates` 列给用户，他同意后再关。

## 3. 做一批

用 `queue.json` 里最前面还没做的一批跑 `kiana-batch`，参数是 `{"issues": […], "branch": "…"}`。

- 第一次只放三条最重要的，做完告诉用户用了多久、哪里不顺，再按正常大小做。
- 上一批的 PR 还没合并，就把 `base` 设成上一批的分支，不要干等。

做完以后：

1. `needsUser` 和 `unfinished` 记进 `queue.json`，没做完的写上原因，排到后面，不要丢。因为额度用完才停的，再记下这次运行的编号：恢复后先用 `resumeFromRunId` 接着跑它，它已经返回了也能接，只重跑没做完的步骤。接不上再用同样的参数重跑这一批。
2. `pr.ok` 是真的，就在 `.claude/worktrees/batch` 里推送这个分支，照给的标题和正文提草稿 PR 到 `dev`。同时只开一个 PR：上一个没合并时，先留在本地。
3. 盯着检查。红了找根因修，推送前跑 `python3 scripts/precheck.py`。
4. 全绿后转成可以评审，问用户要不要合并。没点头不合并，没有全绿不合并。
5. `newIssues` 查重后，照 `.github/ISSUE_TEMPLATE/` 的格式提成 issue，标明是哪一批发现的，加进 `queue.json`。
6. 合并后用 `git worktree remove` 清掉 `lane-*`，删掉已经合并的 `task/…` 分支。

等检查的时候接着做下一批。

## 4. 打磨

队列空了，跑 `kiana-polish`。`problems` 提成 issue，回到第 3 步。`finished` 是真的，而且没有新问题，才算做完。

## 汇报

每批做完用一张表告诉用户：做完了哪些、怎么验证的、哪里没试过、要他决定什么。用大白话，别用内部的名字。没跑过的不能写成跑过。
