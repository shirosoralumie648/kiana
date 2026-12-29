# 同一渠道的多个账号

本页讲什么：在同一个模型渠道上保存并使用多份凭据时，账号别名、授权来源、计费归属、固定绑定、明确同意切换、在途请求归属、子任务继承、失效暂停、凭据刷新、脱敏和持久化的实际行为。

## 在 Agent 文本命令中固定 OpenRouter 账号

用 `kiana auth login --provider openrouter --account 工作 --api-key-stdin` 从标准输入保存一份经过验钥的 API key。用不同别名保存第二份。重新登录时使用相同别名会更新该账号的 key，原有会话绑定仍指向同一个账号。省略 `--account` 时，登录使用原来的渠道凭据。

```sh
kiana --app agent -p --no-tools --no-extensions --no-mcp --no-memory \
  --provider openrouter --model MODEL --session-id SESSION_ID --account 工作 '你的问题'
```

`MODEL` 使用支持 Chat Completions 的内置模型完整 ID，`SESSION_ID` 使用会话 UUID。以后用同一个会话 ID 恢复时可以省略 `--account`。通过 `kiana auth switch-account --session-id SESSION_ID --account 个人` 切换该会话的后续请求；已固定账号的在途请求保留原账号，其他会话保留各自的绑定。渠道默认登录的变化不会重写固定绑定。

每次准备好鉴权后，命令在 stderr 显示实际使用的账号别名、已保存凭据和未知的上游计费归属。找不到账号、绑定或有效凭据时，受影响的请求暂停。备用渠道、环境变量和其他账号均不会接管该请求。重新保存正确的 key 后可继续使用原会话。

首个入口仅支持本机 Agent 文本命令和 OpenRouter 的内置 Chat Completions 接口。固定账号会话的 Work、子任务、定时唤醒、交互终端、模型钩子、模型摘要、扩展和自定义渠道接线仍由 #578 跟踪。该入口需要持久凭据存储，且不能开启会话连续性配置。

## 账号别名和身份

同一渠道下每个账号有可辨认的别名（例如 `A`、`B`），可以显示相同邮箱，但别名必须不同（去首尾空白后比较，最多 64 个字符，不能含控制字符）。账号 id 由渠道、别名、邮箱和登记时的稳定信息（凭据里不含密钥的账号标识）推导，形如 `acct_<16 位十六进制>`。

刷新访问令牌或刷新令牌只更新该账号的凭据和凭据类型，不会生成新账号，也不会改变账号 id、别名、邮箱或已有绑定。

## 展示信息

`AccountSummary`、`ScopeBindingView` 和 `RequestAccountSnapshot` 提供单行展示文本，包含以下信息：

- **别名和账号 id**：例如 `别名 A（acct_…）`。
- **授权来源**：`已保存凭据（api_key/oauth）`、`环境变量 <变量名>`、`转发服务 <服务名>` 或 `未知`。
- **上游计费归属**：只有直连服务且账号有邮箱或稳定证据时显示账号；经过转发服务、上游未报告或没有可核实证据时明确显示 `未知（原因）`，不猜测。
- **状态**：`正常` 或 `已失效（原因）`。

## 固定账号与明确同意的切换

- 作用域（委托、会话或子任务）在某个渠道上可以绑定为 `Fixed { account_id }`（固定使用某个账号）或 `FollowDefault`（跟随渠道默认账号）。
- 固定绑定不受修改渠道默认账号影响；`FollowDefault` 在解析时取当时的默认账号。导出的绑定文档恢复后保持相同绑定；在途请求在恢复时清空。
- 把已有固定绑定切到另一个账号必须提供 `ExplicitUserApproved { target_alias }`，且去掉首尾空白后的别名与目标账号别名一致；`Implicit`、别名不匹配、或试图把固定绑定改回跟随默认都会返回 `ExplicitConsentRequired`。目标与当前固定账号相同时是幂等的。
- 切换只修改该作用域的绑定；`begin_request` 生成的在途请求快照（`RequestAccountSnapshot`）不可变，切到新账号后旧请求仍归原账号，新请求才使用新账号。
- 子任务通过 `bind_child_scope` 创建时继承父作用域当时生效的账号并固定下来，同时记录 `parent_scope` 和 `inherited = true`。之后父作用域切换账号或修改默认账号，不影响已创建的子任务；重复绑定子作用域返回 `ScopeAlreadyBound`。

## 旧凭据失效时暂停

- 账号凭据失效（`invalidate_account`）后，该作用域的解析返回 `AccountError::Paused`，请求级包装器返回名为 `AccountPaused` 的 `AuthError`。
- 账号已登记但底层存储里找不到对应凭据时同样返回暂停错误（`凭据不存在，步骤已暂停`）。
- 显式绑定请求只读取固定账号的复合键，读不到凭据时返回暂停。未绑定的 Agent 会话继续使用原有认证流程。
- 重新写入或刷新该账号凭据后，账号恢复为 `Active`，暂停解除。

## 刷新令牌不等于换人

底层的 `refresh_credential` 和请求级凭据存储写回新凭据后会更新账号的凭据类型和授权来源，但保持账号 id、别名和邮箱不变；通过包装器刷新时，回调执行完会同步登记新凭据里的密钥用于脱敏。

## 摘要、日志和检查点

- 摘要和 `Debug` 输出只包含别名、账号 id、授权来源、计费归属和状态，不包含原始 API key、访问令牌或刷新令牌。
- 脱敏器登记已知凭据里的密钥值，`redact_text` 先替换已登记密钥（按长度从长到短），再替换常见密钥样式（`Bearer` 令牌、`sk-` 密钥、`sk_live_`/`sk_test_`、GitHub 令牌、Slack 令牌和 `AIza` 密钥）。
- `redact_checkpoint` 对字段名像密钥的 JSON 字段整体替换为 `[已脱敏]`，其余字符串按文本规则脱敏。

## 持久化

账号元数据、渠道默认账号和作用域绑定保存在 `<agentDir>/account-bindings.json`，复用 `auth.json` 的同步文件锁与 `0600` 权限。文档格式带版本号（当前版本 1），未知版本、重复账号、重复别名、指向不存在账号的默认值或固定绑定都会被拒绝。`AccountBindingsStore` 的 `save` 先校验再写，`update` 在锁内完成读取、修改、校验和写回。绑定文件不保存任何原始密钥；凭据本身仍由所选的 `CredentialStore` 管理（多账号凭据使用 `account::<渠道>::<账号 id>` 复合键）。
