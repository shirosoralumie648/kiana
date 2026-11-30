# Work 运维手册

## 1. 启用与快速开始

Work 账本、后台任务、审批 Broker 和验收记录依赖 continuity。需要这些能力时，在 `settings.json` 显式启用：

```json
{
  "continuity": { "enabled": true }
}
```

部署也可设置 `KIANA_CONTINUITY=1`，并通过 `KIANA_CONTINUITY_DIR` 指定状态目录。无头模式、Rust SDK 和 `kiana exec` 默认关闭 continuity。复现故障或运行 CI 时，使用独立状态目录，并确保生产账本的会话和证据由获授权的任务生成。参见 [设置指南](../../guide/settings.md) 和 [无头模式指南](../../guide/headless.md)。

WP24 v2 覆盖 Work v1 只读消费端和工作台交互机制。Work CLI 的 `schemaVersion: 1` 是独立的只读投影版本。v3 控制面使用带 `schema_version: 3` 的协议封套，客户端按该协议消费 `ForegroundSnapshot` / `ForegroundDelta` 并提交受控命令。集成时分别解析两种格式，禁止将 CLI 投影（包括 `runCount`、`activeRunId`）回灌控制面或作为协议消息发送。无头文本中的 `/work` 也有自己的命令和退出码规则。

本手册记录 Wave D-1 的交付契约。准备好带证据的会话后，从列举、查看、检查到导出依次执行：

```bash
kiana work list --session "$SESSION_ID" --json
kiana work show "$WORK_ID" --session "$SESSION_ID" --json
kiana work check "$WORK_ID" --session "$SESSION_ID" --ci
kiana work audit "$WORK_ID" --session "$SESSION_ID" --out "$AUDIT_PATH"
```

## 2. Work CLI 与退出码

| 命令 | 用途 |
|---|---|
| `kiana work list [--session ...] [--all] [--state <state>] [--json]` | 列出 Work。JSON 的 `works` 按创建时间、Work ID 升序排列，空会话返回空列表。 |
| `kiana work show <id-or-uid> [--session ...] [--json]` | 按 Work ID 或 UID 查看摘要、运行记录及终态结果。 |
| `kiana work check <id-or-uid> [--session ...] [--workdir <path>] [--json \| --ci]` | 离线检查验收条件。`--json` 与 `--ci` 互斥。 |
| `kiana work audit <id-or-uid> [--session ...] [--out <path> \| --stdout] [--force] [--json]` | 从账本和已有证据生成确定性审计包，可原子导出到指定文件。 |

自动化应显式指定 `--session`，并按下表处理进程退出码。读取旧账本仍遵守只读原则，活会话受所有者锁保护。遇到占用时，等持有者释放锁后再读，禁止通过删除锁或修改账本绕开检查。

| 退出码 | 含义 | 自动化处理 |
|---|---|---|
| `0` | 命令成功，或检查通过 | 可继续后续步骤。 |
| `1` | 检查已确定失败（缺失目标文件/证据缺失或摘要不符），或非检查命令的一般运行时错误 | 按失败项处理并保留报告。 |
| `2` | 无法判定或缺少可核验条件/证据（含 `tests_passed:`、`no_criteria`、`workdir_unknown`、`path_outside_workdir`、`not_terminal`、`needs_manual_reconciliation`/`awaiting_approval` 阻塞） | 补充证据或人工对账/审批，保持门禁关闭。 |
| `3` | 活会话锁占用（`owner.lock` 被存活进程持有） | 等待持有者退出后重试，禁止删锁。 |
| `4` | Work 或指定会话未找到 | 核对会话、Work ID 或 UID。 |
| `5` | 非法 CLI 参数（含 `--ci` 与 `--json` 同时传入、未知 `--state`）或 `--out` 目标已存在/为符号链接且未传 `--force` | 修正参数或输出路径后重试。 |
| `6` | 存储/账本损坏、不可读或审计文件原子写入 I/O 失败 | 保留原始数据，按存储或磁盘故障处理。 |

> **路线图 R6 例外。** `kiana work` 保留退出码 `2` 专门表示「无法判定 / 证据不足」（不与参数用法错误 `5` 混用），CI 统一按未通过处理并依据 JSON 报告区分失败项。认证命令中的 `invalid_state` 属于认证契约，应按实际入口解读退出码。本表与 [Work 门禁示例](../../../examples/ci/work-gate.yml) 逐项一致。见 [路线图 §8](../../plans/ROADMAP.md#8-需要用户决策的点来自主计划-72)。

### 离线检查

`work check` 只读取本地账本、证据和工作区文件。它不会联网、启动测试子进程、重跑验收或写回账本。`file:<relpath>` 按 Work 工作目录解释，检查目标文件及条件中声明的约束，拒绝越界路径。`tests_passed:<spec>` 只能依赖与该条件相符的已有可信证据，缺少可用证据时返回不可判定。摘要不符等已证实的证据完整性错误属于检查失败。缺少条件、缺少工作目录或仍未结束的运行也可能使检查无法判定。禁止在证据不足时生成 `Verified`，通过离线检查也不会改变 Work 的验收状态。

`--ci` 在 stdout 输出单行 JSON，无 ANSI 和进度信息。报告使用 `schemaVersion: 1`，包含 `ok`、`status`、`exitCode` 及适用的 `failures`（`code`、`detail`）。同时传入 `--ci` 和 `--json` 属于用法错误。

### 审计导出

审计包由 `kiana-json` 按稳定顺序序列化为 `{bundleVersion: 1, digest, payload}`。`digest` 是规范化 payload 字节的 SHA-256（64 位十六进制）。相同输入生成相同字节，运行、审批、验证、验收和隔离记录按稳定顺序输出。转录扫描上限为 8 MiB，达到上限时标注 `transcript.truncated`，跳过的坏行计入 `skippedLines`。导出前脱敏凭据等 secret，路径使用相对路径或 `basename+sha256`。

`--out` 在目标目录内原子写入，Unix 文件权限为 `0o600`，默认保护已有目标。写入失败时保留已有文件，目标路径上不会留下半写入的包。账本与原始转录保持只读。

## 3. Worktree 隔离与清理

| 命令 | 运维行为 |
|---|---|
| `kiana worktree create [name] [--carry-dirty]` | 创建受管理的 worktree。同名复用保留已有修改。显式传入 `--carry-dirty` 可携带父工作树的未提交修改和未跟踪文件。 |
| `kiana worktree list` | 查看受管理 worktree 的分支、脏状态、会话及孤儿标记。 |
| `kiana worktree remove <name> [--force]` | 删除指定 worktree。脏工作树默认拒绝删除，显式 `--force` 可能丢弃未提交文件。 |
| `kiana worktree sweep [--dry-run] [--force]` | 清理符合条件的孤儿 worktree。`--dry-run` 只输出清扫计划。 |
| `kiana --worktree[=<name>]` | 启动时创建或复用 worktree，并在其中运行。命名值用等号传入，例如 `kiana --worktree=feat-x`。与 `--resume` 组合时拒绝启动且不创建 worktree。 |

**脏变更携带保证。** 应用失败时回滚本次新建的 worktree 和分支，父工作树的修改、未跟踪文件和 stash 保持原状。

**信任继承。** 只有父仓库已经受信时，新 worktree 才继承该信任决策。父仓库未受信时隔离目录也按未受信处理，禁止加载项目受信配置。继承过程不为新路径写入独立信任记录。

**孤儿清扫。** 默认跳过脏 worktree，显式 `--force` 才允许将脏孤儿纳入清扫。活会话、保留的隔离记录、无法获取锁或元数据损坏仍应保留。先用 `--dry-run` 检查拟删除项和保留原因。

## 4. Enterprise、Managed 与 MDM

Wave D-1 托管配置契约在管理员配置装配点读取 `/etc/kiana/managed.d/*.json`、`managed-settings.d/*.json` 与 `/etc/kiana/enterprise.d/*.json`、`enterprise-settings.d/*.json`（Windows 位于 `%ProgramData%\kiana\`）。每层先读基础配置，再按文件名的 ASCII 字节字典序读取 drop-in。Enterprise 的优先级高于 Managed。拒绝符号链接、非普通文件、全局可写文件和无法安全读取的文件。对内容做严格 schema 校验，跳过错误条目并记录结构化诊断。拒绝规则单调累积，后续文件或更高优先级的允许项不得撤销已生效的拒绝。

### 路线图 R7 的临时标识

| 平台 | 临时标识与行为 |
|---|---|
| macOS | 偏好域 `com.kiana.agent`。按用户、设备、文件顺序采用首个有效来源。 |
| Windows | 机器策略键 `HKLM\SOFTWARE\Policies\Kiana`。先读机器策略，其次为文件，最后才考虑用户策略。 |
| Linux | MDM 探测安全空操作，仅应用文件配置，无探测子进程。 |

上述标识在正式发布前仍需确认，发布后应保持稳定。MDM 探测时限严格为 5000 ms。超时后终止并回收探测进程，记录来源和 `probe_timeout`，安全回退至有效的文件策略。空或无效 MDM 载荷会整段丢弃并记录来源及原因，安全回退至文件与 Enterprise 策略层（这些层中已生效的拒绝约束继续保留）。参见 [路线图 §8](../../plans/ROADMAP.md#8-需要用户决策的点来自主计划-72)。

## 5. TUI 工作台键位与斜杠入口

下表按 [键位注册表](../../../crates/kiana-config/src/keybindings/mod.rs) 列出默认绑定。`InteractiveMode` 已接入全部 `app.work.*` 键位动作、全视口响应式工作台叠加层（`F2` / `F4–F10` / `/work board|inbox|receipts|evidence|budget|decisions|memory`）、`Alt+1..9` 候选焦点切换（受 `workbench.readonly` 保护），以及在 `workbench.enabled: true` 且存在 Work 时挂载在编辑器上方的内联四层完成条；其余 `/work` 文本/写命令仍在聊天区返回并自动刷新工作台投影。详见 [交互模式指南](../../guide/interactive-mode.md#work-工作台)。

| 默认键位 | 动作 ID | 斜杠等价命令 |
|---|---|---|
| `F2` | `app.work.board` | `/work board` |
| `F4` | `app.work.inbox` | `/work inbox` |
| `F5` | `app.work.approvals` | `/work approvals` |
| `F6` | `app.work.receipts` | `/work receipts` |
| `F7` | `app.work.evidence` | `/work evidence` |
| `F8` | `app.work.budget` | `/work budget` |
| `F9` | `app.work.decisions` | `/work decisions` |
| `F10` | `app.work.memory` | `/work memory` |
| `Alt+1` | `app.work.focus.1` | `/work use <id>` |
| `Alt+2` | `app.work.focus.2` | `/work use <id>` |
| `Alt+3` | `app.work.focus.3` | `/work use <id>` |
| `Alt+4` | `app.work.focus.4` | `/work use <id>` |
| `Alt+5` | `app.work.focus.5` | `/work use <id>` |
| `Alt+6` | `app.work.focus.6` | `/work use <id>` |
| `Alt+7` | `app.work.focus.7` | `/work use <id>` |
| `Alt+8` | `app.work.focus.8` | `/work use <id>` |
| `Alt+9` | `app.work.focus.9` | `/work use <id>` |
| 仅斜杠入口 | — | `/work facts` |
| 仅斜杠入口 | — | `/work subpm` |

`F3` 保留给 `app.session.preview`（会话预览），`Ctrl+T` 保留给 `app.thinking.toggle`（切换 thinking 块显示）。终端拦截组合键或报告键位冲突时，可尝试当前构建中已接入的斜杠入口。

## 6. 审计校验、严格诊断与 CI 门禁

1. 运行 `kiana doctor --strict --json`。严格模式下，坏的托管 drop-in 等配置诊断会使检查失败并退出 `1`。保留结构化诊断，修正策略文件或探测问题后再继续。
2. 用 `git status --porcelain=v1 --untracked-files=normal --ignore-submodules=none` 检查工作树，用 `kiana work check "$WORK_ID" --session "$SESSION_ID" --ci` 检查 Work。工作树有意外变更或离线检查返回非零时阻止通过。
3. 导出审计包后，运行 `python3 scripts/check_work_audit.py "$AUDIT_PATH" --json`。该脚本校验信封版本、字段和 payload 摘要。脚本退出 `0` 表示校验通过，`1` 表示包无效（例如 `digest_mismatch`），`2` 表示输入路径不可用。摘要校验用于检查包完整性，不能证明审批、验收或来源身份。
4. 由受控门禁执行器调用 [门禁记录写入脚本](../../../scripts/write_gate_record.py) 写入 `kiana.gate-record/v2`（`--schema v2 --identity-digest <sha256> --stack-inputs-json ... --scope full_workspace|e2e|eval|mixed`，旧版 v1 记录仅保留只读兼容），并用 `scripts/check_gate_records.py` 核验提交、树、运行身份、栈输入、证据摘要、适用范围及过期/失效状态。使用 `scripts/capability_ledger.py` 生成与核对能力台账，跟踪缺失或漂移。契约详见 [评测与门禁设计](../../plans/design/work-design/modules/22-eval-and-gates.md)。

[Work 门禁示例](../../../examples/ci/work-gate.yml) 和 [审计校验脚本](../../../scripts/check_work_audit.py) 已随 Wave D-1 交付。示例工作流使用 `contents: read`、以完整 40 位 SHA 固定 Actions，且不使用 `pull_request_target`，并在工作树、检查或校验任一步失败时显式退出 `1`。

## 7. 安全边界与路线图决策

- **G7 验收旁路收口。** 裸 `/work accept`、`/work reject` 和旧 RPC 方法 `work.verify`、`work.accept`、`work.reject` 已移除或拒绝。兼容 TUI 可用 `/work rework <id> [reason]` 记录返工请求，保留当前生命周期状态。验收经 v3 控制面的 `work.command` / `acceptance.*` 提交，由 AcceptanceGate 作出裁决。离线检查和 TUI 的 `/work verify` 均须遵守证据门禁。
- **R11 回环限制。** MVP 控制面仅绑定回环地址，传入 `--serve-allow-remote` 也拒绝非回环地址。远程访问、TLS 和配对接入留待 MVP 之后。见 [CLI 指南](../../guide/cli.md)。
- **R8/R9 桌面签名与更新。** 发布契约要求使用受控更新源，安装前同时验证 SHA-256 与签名，校验失败即拒绝安装。校验通过后原子替换，更新失败时回滚到上一个可用版本。没有 macOS 真机时，公证的 AC 标人工验收并记录待验证项。取得真机后再留存签名、公证和安装验收证据。见 [路线图 §8](../../plans/ROADMAP.md#8-需要用户决策的点来自主计划-72)。

## 8. WP24 延期认证边界

以下各项共同依赖 WP-D3（独立验收、集成与非编码 profile）和 WP-D6（恢复、身份、数据生命周期、评测门禁和真实产品入口）合入并通过 Work v3 模式认证，同时要求 WP21（审批、竞态和焦点）与 WP23（多客户端）的对应 AC 通过。

| AC | 状态 | 解锁后所需证据 |
|---|---|---|
| AC41 | `deferred` | 满足共同前置条件，使用真实 TUI、daemon 和协议完成从焦点、审批到验收与收件箱的全链路。 |
| AC42 | `deferred` | 满足共同前置条件，验证后台迟到结果不抢焦点、不覆盖已有裁决。 |
| AC43 | `deferred` | 满足共同前置条件，验证重启恢复与会话重连，未决写操作不自动重放。 |
| AC44 | `deferred` | 满足共同前置条件，验证 TUI 和 Desktop 真实跨端交接、过期写入拒绝及单写者约束。 |
| AC50 | `deferred` | 满足共同前置条件，验证 Desktop P01–P19 对等、五路由及桌面安全边界。 |
| AC51 | `deferred` | 满足共同前置条件，在 AC41、AC44 可用于测试后按预注册脚本开展真实参与者测试（12 人，TUI 与 Desktop 各一轮），留存原始数据与分析并达到门槛。 |

解锁前可先实施测试并保留证据，结果仍记 `deferred`，不计入通过。禁止以 mock 协议、单端结果或自动化机制测试替代所需的真实入口、多端或参与者证据。详见 [WP24 v2 认证边界与验收条件](../../plans/plan/v2/WP24-work-productization.v2.md)。
