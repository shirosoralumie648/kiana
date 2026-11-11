# SEC-01 执行入口授权审计

- 审计对象：`integration-hardening`，代码基线 `e1b2dde`（本文随后续文档提交更新）
- 方法：逐入口源码追踪（file:line）+ 定向集成测试 + 真实 `kiana` / `kiana-rpc`
  二进制 E2E；不是签名认证。
- 信任边界：扩展 JavaScript 是**宿主可信代码**，可以直接调用 `exec` 等宿主能力；
  本审计约束的是「一次工具调用在执行边界上是否使用发起者的 Agent/Work 授权」，
  不把恶意宿主代码等同于模型/工具调用。

## 1. 结论

在 Kiana 的工具执行路径内，未发现可绕过当前 Agent/Work 授权边界的入口。
子代理内由扩展发起的嵌套调用（`ctx.executeTool`、`ctx.tools[i].execute`、
`create*Tool().execute`）在最终执行点统一落到发起者的
`NestedToolDispatcher`，使用该子代理的 `tools`/`disallowedTools` 与
`SubagentPermissionContext`；父会话路径使用 `PermissionEngine` 与安全地板。
`base_tools_override` 不再凭工具名继承内建特权。

## 2. 入口矩阵

| 入口 | 执行边界 | 判定依据 | 证据 |
|---|---|---|---|
| 模型发起的工具调用（主会话） | `Core::before_tool_call` → `permission_before_tool_call` | `PermissionEngine`（地板→Deny→受保护目录→Approved→Ask→Allow→模式默认）+ hooks | `kiana-permissions/tests/security_baseline.rs`、`extension_authz.rs`、`dynamic_shell_access.rs`；E2E-PERM |
| 模型发起的工具调用（子代理） | `SubagentRuntime::dispatch_tool_with` | 子代理工具池 + `SubagentPermissionContext` + 审批 Broker/headless fail-closed | `subagent_nested_authz.rs`、`base_tools_override_authz.rs`、E2E-NESTED |
| `ctx.executeTool`（无子代理作用域） | `Core::execute_nested_tool_call` → `NestedToolCallRunner` → `run_tool_call` → `before_tool_call` | 与主会话模型调用相同（权限、hooks、嵌套记录） | `agent_session_boundaries` 嵌套调用用例 |
| `ctx.executeTool`（子代理作用域） | `NestedToolScope::execute` | `allows_tool` + 子代理权限引擎；Ask 在 headless 下 fail-closed | `subagent_nested_authz.rs`、E2E-NESTED |
| `ctx.tools[i].execute` | `start_execute_tool`（`runner/context.rs`） | 有作用域 → dispatcher；否则 `check_tool_permission`（父引擎） | E2E-NESTED（`ctx.tools` 取 `write` 直接执行被拒） |
| `create*Tool().execute` | `virtual_modules::start_tool_execute` | 有作用域 → dispatcher；否则 `check_tool_permission` | E2E-NESTED（`createBashTool`） |
| 交互式 `!cmd` | `handle_bash_command` → `bash_permission_refusal` → `user_bash` → `execute_bash` 再检查 | 安全地板 + 权限引擎；扩展返回 Result 不能绕过 | `bash_compact.rs`；RPC/交互 facade 测试 |
| RPC `bash` | `rpc_mode::handle_bash_command` → `bash_permission_refusal` → `execute_bash` 再检查 | 同上；拒绝时零执行 | `rpc_mode.rs`（代码路径）；E2E-C 覆盖 RPC UI 的权限 select/拒绝往返 |
| SDK `execute_bash` | `AgentSession::execute_bash` | `bash_refusal`（含 shellCommandPrefix 的实际执行文本） | `agent_session.rs` |
| `base_tools_override` / SDK 自定义工具 | `tool_is_builtin` + `custom_tool_names` + `tool_permission_refusal` | 覆盖工具/扩展工具非内建，默认 Ask；Allow 规则不能覆盖危险/动态 shell | `base_tools_override_authz.rs`、`extension_authz.rs` |
| MCP 工具 | 扩展工具注册表 → 模型调用或嵌套调用 | 同一权限引擎；annotations（destructive/openWorld）参与判定 | `security_baseline` 的 MCP destructive 用例 |
| 后台 bash / 后台 Worker | 原工具调用已授权；后台任务继承同一命令/Work | 无独立授权入口 | `background` 测试；`subagent_work_background` |

## 3. 本轮关闭的缺口

1. **SEC-01-05**：`base_tools_override` 伪装内建。override 键进入
   `custom_tool_names`，按非内建默认 Ask，不能凭 `read`/`bash` 名称继承特权。
2. **SEC-01-06**：子代理嵌套调用回父表。`NESTED_TOOL_SCOPE` 在工具执行期间安装；
   `ctx.executeTool`、`ctx.tools[i].execute`、`create*Tool().execute` 三个入口在
   最终执行点使用发起者 dispatcher。task-local 不会跨 `spawn_local` 传播，
   所有派生点（`SessionThreadToolExecute`、`JsCallback::call_async_send`、
   `start_execute_tool`、`virtual_modules::start_tool_execute`）都显式捕获并恢复
   `NESTED_TOOL_SCOPE` 与 `CWD_OVERRIDE`。
3. **SEC-01-07**：交互式 `!cmd` 与 RPC `bash` 在扩展 `user_bash` 事件前检查；
   `execute_bash` 对 `shellCommandPrefix + command` 的实际执行文本再检查。
4. **子代理认证**：子 Agent 继承父 `getApiKey` 解析器并复用会话原始流函数
   （ModelRuntime 鉴权，含 OAuth/headers），不再出现真实 provider 的
   `No API key for provider`，也未把凭据解析绕过。
5. **子代理内 JS 工具执行**：扩展/SDK 工具在会话 `LocalSet` 上执行
   （`SessionThreadToolExecute`），修复 `Agent::begin_run` 的 `tokio::spawn`
   任务调用 `spawn_local` 直接 panic 的问题；作用域在 future 首次 poll 时读取，
   避免过早捕获导致嵌套调用退回父表。
6. **延迟回调不丢作用域（独立审查 Finding 1）**：`ExtensionContext` 在创建时
   捕获 `NESTED_TOOL_SCOPE` 与 cwd 覆盖；`ctx.executeTool` / `ctx.tools[i].execute`
   在 task-local 消失时使用上下文内的 dispatcher。`create*Tool()` 创建的工具在
   线程本地 registry 中同样保存创建时的作用域。JS 定时器在工具 execute 返回后
   再发起嵌套调用时仍受子代理工具池约束。`NestedToolScope` 还带发起 Run 的
   active 标志：Run 进入终态/Drop 后，所有被 JS 保留的上下文与工具对象一律
   fail-closed（`Nested tool ... no longer active`），不会用旧权限快照执行。
7. **授权桥 fail-closed（独立审查 Finding 5）**：`before_tool_call` 的
   `dispatch_local` 返回 `None`（会话 LocalSet/权限上下文不可用）时映射为
   `block=true`，不再复用“无 hook”的放行语义。
8. **bash 前缀一致（独立审查 Finding 6）**：交互式/RPC 的 `!cmd` 预检查使用
   `shellCommandPrefix + command` 的实际执行文本，与 `execute_bash` 一致。

## 4. 残余限制（不构成授权旁路）

1. **JS→工具→扩展 dispatch 的引擎重入**：父会话 JS 工具（无子代理作用域）调用
   `ctx.executeTool` 并继续进入扩展 `tool_call` 分发时，会与
   `JsEngine::pump_completions` 的单消费者完成队列互锁，表现为卡住而不是执行。
   子代理作用域下的拒绝在进入 dispatch 前完成，因此 SEC-01 的产品证据不受影响。
   这是可用性/引擎并发限制，不是授权放行；修复需要引擎完成队列支持多驱动者。
2. **Worker 级 Interactive 审批**：`task` 仍固定 `WorkApproval::Headless`，
   Ask→Deny；E2E-C 覆盖主会话 Ask→RPC 审批。RPC `work.approve/deny` 的 Worker
   路径目前只有进程内测试。
3. **可信扩展宿主代码**：扩展脚本可直接使用宿主 `exec` 等 API；这是宿主信任
   边界，不属于工具调用授权模型。
4. **默认沙箱**：SEC-02 的进程级读隔离仍未默认启用（见主文档 §6）。
5. **同线程多活跃会话（独立审查 Finding 2）**：扩展直接执行工具的权限钩子是
   线程局部单例；同一线程后构建的会话会覆盖前一个。产品二进制是单会话；SDK 若在
   同一线程并发持有多个 `AgentSession`，需要按 runner 绑定检查器。本轮未改，
   已记录为嵌入约束。
6. **审批绑定中的快照项（Finding 3）**：`profileHash`/`policyVersion`/
   `permissionMode` 取自 subagent runtime 的不可变快照，批准后重算必然相等；
   参数摘要与 resource scope 的比较仍有效。等待期间父策略收紧不会被发现。
7. **子代理不跑 PreToolUse/扩展 `tool_call` 钩子（Finding 4）**：子代理工具只经
   子代理权限引擎；宿主若把额外拒绝规则放在 hook 里，子代理不会执行。本轮把
   hook 视为深防御而非授权层，已在文档明示。
8. **attestation 自签自验（Finding 7）**：`SubagentTurn` 在同一处 push 后立即
   verify，是诊断/防篡改链而非独立控制；与父会话共用 pending 槽可能造成可用性
   拒绝，不构成授权放行。
9. **native tool 注册表滞留（正确性复审 Finding 4）**：`TOOL_REGISTRY` 无删除
   路径，子代理内创建的工具条目会保留其 `NestedToolScope`（工具池/权限快照）。
   Run 结束后该作用域已 fail-closed，不构成授权放行；长会话存在内存增长，
   下轮应按引擎/会话分离或限制条目生命周期。

## 5. 复现命令

```bash
cargo test -p kiana-session --test subagent_nested_authz
cargo test -p kiana-session --test base_tools_override_authz
cargo test -p kiana-permissions --test extension_authz
cargo test -p kiana-permissions --test dynamic_shell_access
cargo test -p kiana-coding-agent --test product_e2e \
  e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope -- --nocapture
cargo test -p kiana-coding-agent --test product_e2e \
  e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect -- --nocapture
cargo nextest run -p kiana-extensions \
  -E 'binary(virtual_modules) or binary(virtual_module_identity)'
```
