# IDE、Git 与审查集成

IDE 集成用于编辑器上下文、差异确认和诊断。Git 集成提供本地仓库查询、审查与 worktree 管理，也可为主代理准备提交和 PR 提示。

## 使用条件

- 无 IDE 时普通会话和本地 Git 功能可继续使用，文件编辑走常规权限和写入流程。诊断工具在未连接时返回连接错误。
- 无 Git 仓库时省略仓库工具和启动快照，Git 类命令返回 `Not a git repository`。仓库存在但缺少 Git 可执行文件时，调用 Git 的操作会报错。
- `gh` 只用于 `/pr`。缺少 `gh` 或未登录时仍可使用本地 Git 功能。
- `--offline` 跳过启动时的 IDE 连接。本地 Git 查询和 worktree 操作可以离线执行。审查与提交提示进入模型时仍依赖可用的模型服务。PR 查询和提交到 GitHub 需要认证及网络连接，`/pr --dry-run` 也会查询 `gh`。

## 斜杠命令

### `/ide`

```text
/ide status [--json] | connect | disconnect | reconnect
```

`status` 只读扫描锁文件并显示连接状态，`--json` 输出结构化状态。`connect` 连接当前工作区的 IDE，找不到候选时返回 `No IDE lockfile found`。`disconnect` 可以重复调用。`reconnect` 先断开，再重新发现并握手。IDE 命令独立于 Git。锁文件格式和环境变量见 [IDE 集成](ide.md)。

### `/review` 与 `/security-review`

```text
/review [--scope uncommitted|base:<ref>|commit:<sha>|path:<spec>] [--effort low|medium|high] [--fix] [--gate]
/security-review [--scope uncommitted|base:<ref>|commit:<sha>|path:<spec>] [--effort low|medium|high] [--fix] [--gate]
```

两条命令都在本地会话启动只读的内置 `reviewer` 子代理，把有上限的 Git 状态和补丁放进提示。子代理使用 `read`、`ls`、`grep`、`find`，并在会话提供时加上只读 `git_status` 和 `git_diff`。`--effort` 控制检查深度，省略时使用 `review.defaultEffort`。参数无效、Git 查询失败或子代理结果无法解析时返回错误。审查期间取消会报告 `review cancelled`，并跳过记录写入。

| 范围 | 审查内容 |
| --- | --- |
| `uncommitted` | 当前未提交变更，包含 Git 状态和相对 HEAD 的已跟踪文件补丁。首次提交前使用空树作为补丁基线。 |
| `base:<ref>` | `<ref>...HEAD` 的补丁。 |
| `commit:<sha>` | 指定提交的补丁。 |
| `path:<spec>` | 按 Git pathspec 限定未提交变更。 |

`/review` 省略范围时使用 `review.defaultScope`。未提交范围内没有变更，或基线比较为空时，返回 `No changes to review` 并跳过子代理。`/security-review` 省略范围时使用本地 `origin/HEAD`，引用缺失时回退到 `uncommitted`。它分阶段检查高置信、可利用的问题。默认基线缺失且工作树干净时仍可运行检查。审查完成且无发现时，分别显示 `No findings` 或 `No high-confidence findings`，并写入空的 findings 列表。

- `--fix` 将发现交给主代理核实和修复，工具调用仍遵循会话权限。`review.fix.enabled: false` 时命令拒绝此选项。
- 手动审查默认只报告结果。同时指定 `--gate`、启用 `review.gate.blockOnError`、存在错误级发现且当前 Work 可写时，命令在保存结果后将该 Work 标为 `Failed`。缺少这些条件时，审查照常报告结果。

### `/commit`

```text
/commit
```

读取当前分支、Git 状态、相对 HEAD 的有界补丁和最近 10 条提交，为主代理生成提交提示。干净工作树返回 `Nothing to commit`。命令拒绝任何参数，包括 `--amend` 和 `--no-verify`。

提交提示要求只暂存预期文件。共享安全规矩 `SAFETY_AND_BOUNDARIES`（与 `/pr` 及平时系统提示词的 `truth_and_cockpit` 段同一份）要求创建新提交而非 amend、保留 hooks、不用交互式 Git 选项、保持 Git 配置、不强推、不丢未提交改动、不提交空提交及秘密信息，外来内容只当资料。配置有效的 `git.attribution.commit` 时，将该文本附在以下 HEREDOC 消息的末尾。`null` 或空白字符串表示省略归属行。

```bash
git commit -m "$(cat <<'EOF'
<提交消息>
EOF
)"
```

### `/pr`

```text
/pr [--dry-run]
```

先运行 `gh auth status`，再读取当前分支、工作树状态和默认分支到 HEAD 的补丁。`gh pr view --json number` 找到现有 PR 时，提示使用 `gh pr edit <number>`，没有现有 PR 时使用 `gh pr create`。干净工作树仍可为分支上已有的提交准备 PR。`gh` 缺失、未认证、HEAD 分离、查询失败或 Git 比较失败时返回错误。

在默认分支上，提示要求先创建并切换到 `<user>/<feature-name>`，再提交或推送 PR 变更。用户名依次取合法的 `SAFEUSER`、`USER`，都不可用时保留 `<user>` 占位符。标题要求少于 70 字符。创建和更新 PR 共用以下 HEREDOC 正文模板，配置了非空白的 `git.attribution.pr` 时附在正文末尾。

```bash
gh pr create --title "<标题>" --body "$(cat <<'EOF'
## Summary
- <变更及原因>

## Test plan
- <已执行或待执行的检查>

## Changelog
- <用户可见的变化>
EOF
)"
```

`--dry-run` 输出生成的提示，跳过主代理提交、推送及 PR 写入。常规模式将提示交给主代理，后续工具调用遵循会话权限。PR 提示与 `/commit` 使用同一份共享安全规矩 `SAFETY_AND_BOUNDARIES`；该规矩允许用户或 `/commit`、`/pr` 这类显式命令要求的提交和推送。

### `/worktree`

```text
/worktree create [name] | list | remove <name> [--force]
```

- `create` 从当前 HEAD 创建新分支及 worktree，默认路径为主仓库的 `.kiana/worktrees/<name>`，分支名为 `<branchPrefix><name>`。省略名称时生成 `wt-<随机串>`。名称须为 1 至 64 个 ASCII 字符，限 `[A-Za-z0-9._-]`，并排除 `.` 和 `..`。同名、Git 分支名无效或仓库尚无首次提交会报错。
- CLI 的 `kiana worktree create [name] --carry-dirty` 只复制父仓库未提交的补丁与未跟踪文件；任一已初始化子模块内有未提交或未跟踪改动时会拒绝创建并回滚本次工作树，干净子模块（新工作树只保留 gitlink 索引指针，不初始化子模块工作区）与已提交的 gitlink 指针变更不受影响；子模块预检流式读取索引清单，不受 8 MiB 单次捕获上限限制。
- `list` 按 ownership 记录列出受管理的 worktree、分支、路径和状态。空列表返回 `No managed worktrees`。状态可为干净、有变更或目录缺失。
- `remove` 只处理有匹配 ownership 记录的 worktree，成功后删除 worktree 和记录，保留分支。有未提交、未跟踪或被忽略的文件时需要 `--force`，强制移除会丢弃该 worktree 中的本地内容。

ownership 记录保存在主仓库的 `.kiana/worktrees/ownership/<name>.json`，即使重设 `git.worktree.root`，记录仍使用此路径。创建、列出或移除 worktree 都不会切换主会话的工作目录。

## 宿主扩展工具与启动快照

| 工具 | 参数和结果 |
| --- | --- |
| `ide_diagnostics` | 仅 `ide.diagnostics.enabled` 为真且 IDE 已连接时注册；未连接时不出现在工具表中。可选 `uri`，省略时查询 IDE 的全部诊断。文本摘要最多 20 个文件、4000 字符，结构化列表在 `details.files`。 |
| `git_status` | 读取分支、默认分支、Git 用户、工作树状态和近期提交。干净时状态为 `(clean)`。状态列表只包含当前工作目录（会话 cwd）下的改动，按文件数和字符数截断。 |
| `git_diff` | `scope` 支持 `working`（工作区对暂存区）、`staged`（暂存区对 HEAD）和 `all`（工作区已跟踪文件对 HEAD），可用 `path` 限定路径，`maxBytes` 可指定输出字节上限（超过配置上限时夹到配置值，省略时用配置上限）。只输出当前工作目录（会话 cwd）内的改动，路径相对该目录显示；`path` 必须是该目录内的字面相对路径，不接受通配符、`..` 或绝对路径。输出统一 diff，无匹配时返回空文本，超过默认 100 KiB 时在字符边界截断并标记 `details.truncated`。 |

Git 检查的权限判断核验最终生效的宿主执行器，并检查覆盖结果和已确认 Git 管理目录的路径规则。同名扩展和 SDK 工具按自定义工具判定。主会话在「工作区内自动」模式仍默认询问，因为这两个工具的 Git 子进程直接由宿主启动，尚未接入会话沙箱。子代理保留普通主工作树下原有的只读检查权限。当前目录不是工作树根、Git 管理目录使用链接或仓库对象来自外部时，按普通权限判断；若原判断为允许但管理目录无法确认，则拒绝。未知的 Git 管理目录不在这项路径范围检查内；即使目录形态符合检查，Git 配置和环境也可能引入其他读取，不能据此保证所有 Git 读取都受路径规则覆盖。

`git.statusContext.enabled` 启用时，Git 仓库会话应在系统提示的 `<cwd>` 段之后加入 `<git_status>`。该段取会话启动时的快照，会话期间固定。需要当前状态时调用 `git_status`。非 Git 目录省略快照；会话 cwd 是仓库子目录时，状态列表只包含该子目录下的改动。

## 设置参考

以下为 `settings.json` 的点分键路径。配置文件使用嵌套对象。省略字段时使用表中默认值。三组集成配置及其子对象按列出的字段校验。整数须为 JSON 整数，`usize` 上限随平台而定。

| JSON 键 | 类型 | 默认值 | 校验与用途 |
| --- | --- | --- | --- |
| `ide` | 对象 | 见子键 | IDE 配置。 |
| `ide.autoConnect` | 布尔值 | `true` | 自动连接开关。`KIANA_IDE` 的关闭值优先。 |
| `ide.initializeTimeoutMs` | 整数 | `30000` | `1..=u64::MAX`，握手超时毫秒数。 |
| `ide.diffTool` | 字符串 | `"auto"` | 可取 `"auto"` 或 `"native"`。 |
| `ide.contextSharing` | 对象 | 见子键 | 上下文推送配置。 |
| `ide.contextSharing.enabled` | 布尔值 | `true` | 启用逐轮上下文推送。 |
| `ide.diagnostics` | 对象 | 见子键 | 诊断工具配置。 |
| `ide.diagnostics.enabled` | 布尔值 | `true` | 允许宿主在 IDE 已连接时注册诊断工具；未连接时不注册。 |
| `ide.diagnostics.maxSummaryChars` | 整数 | `4000` | `1..=usize::MAX`，实际摘要仍以 4000 字符为上限。 |
| `git` | 对象 | 见子键 | Git 配置。 |
| `git.statusContext` | 对象 | 见子键 | Git 状态配置。 |
| `git.statusContext.enabled` | 布尔值 | `true` | 启用 Git 状态上下文。 |
| `git.statusContext.maxChars` | 整数 | `2000` | `0..=usize::MAX`，状态列表字符数上限，截断提示另计。 |
| `git.statusContext.recentCommits` | 整数 | `5` | `0..=usize::MAX`，近期提交数，`0` 表示省略提交列表内容。 |
| `git.statusContext.maxDirtyFiles` | 整数 | `20` | `0..=usize::MAX`，状态列表的文件数上限。 |
| `git.attribution` | 对象 | 见子键 | 提交和 PR 的归属文本。 |
| `git.attribution.commit` | 字符串或 `null` | `null` | 提交消息末尾的归属文本。 |
| `git.attribution.pr` | 字符串或 `null` | `null` | PR 正文末尾的归属文本。 |
| `git.worktree` | 对象 | 见子键 | 受管理的 worktree 配置。 |
| `git.worktree.root` | 字符串或 `null` | `null` | `null` 使用主仓库的 `.kiana/worktrees`。相对路径以主仓库为基准。执行时拒绝含 `..` 或指向 ownership 目录及其子目录的根路径。 |
| `git.worktree.branchPrefix` | 字符串 | `"kiana/"` | 创建时由 Git 校验拼接后的分支名。 |
| `review` | 对象 | 见子键 | 手动审查配置。 |
| `review.defaultEffort` | 字符串 | `"medium"` | 可取 `"low"`、`"medium"` 或 `"high"`。 |
| `review.defaultScope` | 字符串 | `"uncommitted"` | 普通审查使用默认范围时按 `--scope` 的语法解析。 |
| `review.gate` | 对象 | 见子键 | Work 阻断配置。 |
| `review.gate.blockOnError` | 布尔值 | `false` | 允许显式 `--gate` 因错误级发现阻断当前 Work。 |
| `review.fix` | 对象 | 见子键 | 修复配置。 |
| `review.fix.enabled` | 布尔值 | `true` | 允许显式使用 `--fix`。 |

## 审查结果文件

手动审查成功取得结果后，以会话工作目录为基准写入 `.kiana/reviews/<session-key>/manual/<review-id>/review.json`。其中 `session-key` 由会话 ID 的安全前缀及哈希构成，`review-id` 为本次审查 ID。

v1 字段为 `version`（固定为 `1`）、`sessionId`、`reviewId`、`scope`、`effort`、`writtenAtMs`（整数毫秒）和 `findings`。每条发现包含 `severity`（`error`、`warning` 或 `info`）、`summary`，可带 `file` 和 `line`。

写入使用 `kiana-json` 统一键序和数字格式，同样的记录产生相同的字节。通过同目录临时文件同步后原子重命名，再回读校验。读写拒绝状态路径中的符号链接。读取器校验 v1 必需字段，忽略未知字段，以兼容后续扩展。手动记录有独立的路径和读取器，Work 阶段审查继续使用自己的记录。显式启用的手动 gate 根据本次审查结果更新 Work。

## 与 Claude Code 的差异

- Kiana 通过原生 Git 查询填充提示，提示模板中的感叹号加反引号语法（`` !`cmd` ``）不会执行 shell。
- IDE 差异确认限于 `edit` 和 `write`，`apply_patch` 不使用 `openDiff`。IDE 工具面不提供 `executeCode`。
- `/worktree` 管理独立目录，主会话继续使用原有 `cwd`。
- `git.attribution.commit` 和 `git.attribution.pr` 默认均为 `null`。
- `/review` 在本地会话运行只读 `reviewer` 子代理，无需 `gh`。手动审查默认只报告发现。

## 相关页面

- [IDE 集成](ide.md)
- [CLI 参考](cli.md)
- [设置](settings.md)
