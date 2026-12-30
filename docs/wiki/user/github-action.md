# GitHub Action

Kiana 官方 GitHub Action 在 GitHub Actions 里用固定版本的 Kiana 审查 PR、分析 CI 失败，或按有写权限者的点名修问题。入口是仓库根目录的 `action.yml`，三份可直接复制的示例在 `examples/github-action/`。

## 快速开始

在 Agent 终端的项目目录里输入 `/setup-github`，先看 `.github/workflows/kiana.yml` 的预览，按 `Y` 写入（`Esc` 放弃）。它写的是 `examples/github-action/review.yml` 的内容：PR 打开、更新或重新打开时自动审查。

也可以手动把 `examples/github-action/` 里的三份文件复制到 `.github/workflows/`，再改 `uses:` 的版本 tag：

```yaml
- uses: shirosoralumie648/kiana@v0.1.1
  with:
    task: review
    version: v0.1.1
```

`version` 必须是固定的版本 tag（例如 `v0.1.1`），不接受空或 `latest`。

## 密钥放哪

模型密钥放在 GitHub 仓库的 **Settings → Secrets and variables → Actions**：GitHub 加密保存，只在运行时以 `${{ secrets.* }}` 注入，fork 的 PR 拿不到，也不写进 YAML。工作流里用环境变量传给 Kiana，例如：

```yaml
env:
  ANTHROPIC_API_KEY: ${{ secrets.ANTHROPIC_API_KEY }}
```

没有配置任何模型密钥时，动作会在调用模型前跳过并退出 0。

## 三份示例

| 示例 | 触发 | task | 说明 |
| --- | --- | --- | --- |
| `examples/github-action/review.yml` | `pull_request`（opened、synchronize、reopened、ready_for_review） | `review` | 草稿 PR、来自 fork 的 PR、作者不是 OWNER/MEMBER/COLLABORATOR 的 PR 都跳过。同一 PR 的旧运行会取消。 |
| `examples/github-action/diagnose.yml` | `workflow_run`（completed）、`issue_comment` | `diagnose` | 只在 `workflow_run.conclusion == 'failure'` 且 `head_repository` 是本仓库时运行；评论里写 `/kiana diagnose` 也能点名。 |
| `examples/github-action/fix.yml` | `issue_comment` | `fix` | 评论里写 `/kiana fix` 点名。脚本先用 GitHub API 确认评论者有写权限（admin/maintain/write），权限不足或查询失败时不检出代码、不调用模型。 |

三份示例都显式写了 `permissions:`，并给动作传入三个预算上限。示例按 Linux/macOS runner 编写并做了本地静态验证；真实 GitHub Actions 与 macOS/Windows runner 尚未验证（`Validate`/`Run` 步骤的 `shell: bash` + `python3` 在 Windows 上依赖 Git Bash 里的 Python）。

几个示例里的限制：

- `diagnose.yml` 的 `workflow_run.workflows` 写的是示例名 `["CI"]`，要改成你仓库里实际的工作流名字。
- `diagnose.yml` 额外要了 `issues: write`：`issue_comment` 的 `/kiana diagnose` 要在 issue 上写评论。只用 `workflow_run` 时不需要这条权限。
- `fix.yml` 由 PR 评论触发时 `actions/checkout` 默认检出默认分支，改的是默认分支并另开草稿 PR，不会更新原 PR。
- `review.yml` 只给了 `pull-requests: write`：用它发 PR 评论（`issues` 评论写接口）是否够用，还没在真实 GitHub Actions 上验证；不够时评论会写失败（只打 warning，行内 review 和 step summary 仍工作）。

## 输入与输出

`action.yml` 的输入：

| 输入 | 必填 | 默认 | 说明 |
| --- | --- | --- | --- |
| `task` | 是 | | `review`、`diagnose` 或 `fix` |
| `version` | 是 | | Kiana 的固定版本 tag（例如 `v0.1.1`） |
| `max-cost-usd` | 否 | `"1"` | 单次运行的花费上限（美元，正数） |
| `max-turns` | 否 | `"20"` | 单次运行的最大轮数（正整数） |
| `max-wall-clock-ms` | 否 | `"600000"` | 单次运行的最大墙上时钟（毫秒，正整数） |
| `release-public-key` | 否 | `""` | 可选的发布清单签名公钥，透传为 `KIANA_RELEASE_PUBLIC_KEY` |

输出：

| 输出 | 说明 |
| --- | --- |
| `result` | Kiana 的最终结果文本（截断到 1000 字符，换行换成空格）；预算耗尽时为 `budget`，运行失败时为 `error`，跳过时为 `skipped` |
| `cost-usd` | 这次运行的 `total_cost_usd` |
| `stop-reason` | Kiana 返回的 `stop_reason` |
| `budget-exhausted` | 是否因预算耗尽停止（`true`/`false`） |

输入不合法（task 不认识、version 是 `latest`、预算为空或非正数）会在安装之前失败。

## 安全默认

- **review 和 diagnose 只读**：`--tools read,grep,find,ls`（不含 `bash`）、`--permission-mode read-only`、`--sandbox read-only`。不靠“只读权限”兜底，而是工具白名单直接排除命令执行。
- **fix 能改文件但不能碰工作流和 .git**：`--tools read,grep,find,ls,edit,write`、`--permission-mode accept-edits`、`--sandbox workspace-write`，另加 `--deny 'glob:actions=write:.github/workflows/**'` 和 `--deny 'glob:actions=write:.git/**'`。改动涉及 `.github/workflows/**` 时脚本会拒绝提交和推送。
- **不合并**：fix 只把改动提交到 `kiana/fix-<编号>-<运行 id>` 分支，推上去后建**草稿** PR，不会合并；没有改动就不建 PR。
- **权限检查**：`issue_comment` 点名先查评论者的仓库权限（admin/maintain/write），机器人自己的评论、不是 `/kiana <task>` 的评论、task 对不上、来自 fork 的 PR 都跳过；`pull_request` 只认 OWNER/MEMBER/COLLABORATOR 作者的 PR。
- **一条评论**：同一条 issue/PR 上 Kiana 的评论带固定标记 `<!-- kiana-action -->`，每次更新那一条，不刷屏。review 的 findings 只对 diff 新增行发评论区行内评论，行号对不上的降级并进汇总评论。
- **预算**：三个上限每次调用都显式传给 `kiana -p`。到达任一上限（`stop_reason` 为 `costCapped`、`timeCapped`、`turnCapped`、`tokenCapped`，或 `subtype` 为 `error_budget`）时，`budget-exhausted` 输出 `true` 并以退出码 1 结束，评论里写明上限、已用和没做完什么。
- **日志脱敏**：`GITHUB_TOKEN` 和密钥类环境变量（各 provider 的 API key / token，加 `KIANA_API_KEY`）的值会在写评论、行内 review、摘要、草稿 PR 正文、跳过原因和输出前抹成 `***`，并用 `::add-mask::` 遮住命令行。区域、profile、凭证文件路径这类非密钥的 provider 配置不脱敏（否则会把正文里的普通词替换掉）。
- 每次运行的结果、花费和没做的事也写进 `$GITHUB_STEP_SUMMARY`。

## 排查

- 动作显示「已跳过」：看跳过原因。常见的是没有配置模型密钥、PR 是草稿或来自 fork、评论里没有 `/kiana <task>` 点名、评论者没有写权限。
- 退出码 1 且 `budget-exhausted` 为 `true`：预算耗尽，调大 `max-cost-usd`、`max-turns` 或 `max-wall-clock-ms` 再试。
- 找不到 `kiana`：安装步骤失败，检查 `version` 是否是可下载的固定 tag。
- 完整参数、退出码和 JSON 输出见[无头模式与三语言 SDK](headless.md)和 [CLI 参考](cli.md)。
