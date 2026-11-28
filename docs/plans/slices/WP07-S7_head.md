## 目标

收尾清理切片：把「reload 后自动持久化信任」的判定提成可单测的
`auto_trust_candidate`（AC24），把交互模式未受信 banner 文案提成
`format_untrusted_project_banner()` 并加逐字回归测试（AC25），同时删除
`create_runtime_factory` 里一个不可达的 `trust_store` 读取分支（行为等价）。
除该死代码分支外行为零变化；只改 3 个源文件并写结果报告。

## 现状事实（已核对，勿再推断）

- HEAD = `e047a89063486c5d25f5866e1ee03ed08a57bc7e`（WP07-S6）。WP07 S1–S6 已提交；
  本切片是 S7，S8 才改文档与跑全量门禁。
- **`auto_trust_on_reload_cwd`**（`crates/kiana-coding-agent/src/app.rs:721-723`）：

  ```rust
  let auto_trust_on_reload_cwd = (parsed.project_trust_override.is_none()
      && !has_trust_requiring_project_resources(&session_cwd))
  .then(|| session_cwd.clone());
  ```

  `:714-720` 的注释解释该值交给 `InteractiveMode`，仅当「无显式覆盖且无需要信任的资源」
  时给 cwd。`session_cwd` 来自 `session_manager.get_cwd().to_string()`，**不做**规范化。
- **app.rs import**（`:154-157`）已有：

  ```rust
  use crate::cli::project_trust::{
      ProjectTrustAdapter, ProjectTrustEmitterAdapter, ProjectTrustOptions,
      create_project_trust_context_views, should_warn_untrusted_project, warn_untrusted_project,
  };
  ```

  `has_trust_requiring_project_resources` 已由 `kiana_config::trust::manager` 引入（`:91`），
  app.rs 内另有 `:2298` 的使用，**不得删除该 import**。
- **`project_trusted` 计算**（`app.rs:2303-2316`）：

  ```rust
  let project_trusted = if should_resolve_project_trust {
      false
  } else if let Some(cached) = cached_project_trust {
      cached
  } else if let Some(override_value) = captures.parsed.project_trust_override {
      override_value
  } else {
      !has_trust_requiring_resources
          || captures
              .trust_store
              .get(&cwd)
              .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?
              .unwrap_or(false)
  };
  ```

  `should_resolve_project_trust`（`:2299-2301`）=
  `project_trust_override.is_none() && cached_project_trust.is_none() && has_trust_requiring_resources`。
  到达最后一个 `else` 时 override 与 cache 都已被前两个 `else if` 排除，故
  `should_resolve_project_trust == false` 只能因为 `has_trust_requiring_resources == false`；
  此时 `!has_trust_requiring_resources` 已把 `||` 短路成 `true`，`trust_store.get` 永远不执行
  （WP07 计划「现状（证据）」第 7 条已记录该死代码）。因此 else 分支可等价简化为 `true`。
  `captures.trust_store` 仍被 `:2347` 在资源回调分支内 clone 使用，不会变 unused。
- **`cli/project_trust.rs`** 的 `format_untrusted_project_warning`、
  `should_warn_untrusted_project`、`warn_untrusted_project` 位于 `:106-133`；文件末尾
  `#[cfg(test)] mod tests` 已有 8 个单测，含 `formats_untrusted_project_warning_verbatim`
  （文案写死 `.kiana` 后逐字比较）与 `should_warn_untrusted_project_follows_the_decision_table`
  （9 分支，第 6 条是 `AppMode::Interactive => false`）。
- **render.rs**（`crates/kiana-interactive/src/interactive_mode/render.rs`，共 2106 行）
  **当前没有任何 `#[cfg(test)] mod tests`**。banner 在
  `render_project_trust_warning_if_needed`（`:493-523`）：先判
  `settings_manager.is_project_trusted()` 与
  `has_trust_requiring_project_resources(&cwd)`，聊天区非空时插 `Spacer`，然后追加
  `ThemedText::with_padding(Box::new(|| fg(ThemeColor::Warning, &format!("This project is not trusted. Project {} resources and packages are ignored. Use /trust to save a trust decision, then restart kiana.", kiana_core::config::CONFIG_DIR_NAME))), 1, 0)`。
  文件末尾是 `impl` 的收尾 `}`（`test_add_compaction_cost_kind` 之后）。
- `CONFIG_DIR_NAME = ".kiana"`（`crates/kiana-core/src/config.rs:163`）。
  `kiana-interactive` 已依赖 `kiana-core`；`kiana-coding-agent` 的 dev-dependencies 已有
  `tempfile`。
- **既有回归用例**：`crates/kiana-coding-agent/tests/product_e2e.rs` 的
  `untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode`、
  `approve_flag_loads_project_instructions_without_warning`、
  `no_approve_overrides_stored_trust_true`、
  `help_and_list_models_never_print_the_untrusted_warning`；
  `crates/kiana-coding-agent/tests/regressions_gate_fixes.rs` 的
  `trust_store_read_error_aborts_startup_instead_of_warning`、
  `trust_store_write_error_aborts_startup`、
  `agents_only_project_reads_trust_store_and_aborts_on_corrupt_file`、
  `approve_flag_skips_corrupt_trust_store`。
- **AC18 决策表**已存在且已覆盖 `AppMode::Interactive => false`，本切片只复跑，不改。

## AC24：提取 `auto_trust_candidate` 并单测

文件：`crates/kiana-coding-agent/src/cli/project_trust.rs`

1. 在 `warn_untrusted_project` 之后、`type SelectCallback` 之前新增：

   ```rust
   /// reload 后可自动持久化信任的候选 cwd。
   ///
   /// 只有用户没有显式覆盖、且当前项目没有需要信任的资源时才给值；为 `None` 时
   /// reload 后不会自动写入信任。`cwd` 原样返回，不做规范化。
   pub fn auto_trust_candidate(project_trust_override: Option<bool>, cwd: &str) -> Option<String> {
       (project_trust_override.is_none() && !has_trust_requiring_project_resources(cwd))
           .then(|| cwd.to_string())
   }
   ```

2. 新增 import：`use kiana_config::trust::manager::has_trust_requiring_project_resources;`
   （文件内没有同名项）。
3. `app.rs:721-723` 改为：

   ```rust
   let auto_trust_on_reload_cwd = auto_trust_candidate(parsed.project_trust_override, &session_cwd);
   ```

   import 块加入 `auto_trust_candidate,`（rustfmt 按字母序排在最前）。`:714-720` 的注释
   **保留原文**——注释中不得出现 `auto_trust_candidate` 标识符（否则 grep 判据失败）。
4. 在 `cli/project_trust.rs` 的 tests mod 新增
   `auto_trust_candidate_requires_no_trust_requiring_resources`，用
   `tempfile::TempDir` + `std::fs`，四段断言（每段断言失败信息带 case 说明与 cwd）：
   - 空目录 + `None` → `Some(cwd)`，且返回值与传入字符串逐字相等；
   - 只有 `.kiana/agents/x.md` + `None` → `None`；
   - 只有 `AGENTS.md` + `None` → `None`；
   - 空目录 + `Some(false)` → `None`。

   语义必须与内联表达式等价：`override.is_none()`（`Some(true)` 同样不给候选），
   `cwd` 原样返回（不 `normalize_cwd`）。不要在这四段之外改变函数行为。

通过判据（报告必须贴出实际输出）：

```bash
grep -c 'auto_trust_candidate' crates/kiana-coding-agent/src/app.rs   # 必须为 1（仅调用点）
grep -c '!has_trust_requiring_project_resources(&session_cwd)' crates/kiana-coding-agent/src/app.rs  # 必须为 0
```

## AC25：提取交互 banner 文案并逐字锁定

文件：`crates/kiana-interactive/src/interactive_mode/render.rs`

1. 在文件末尾（`impl` 收尾 `}` 之后）新增：

   ```rust
   /// 交互模式启动时的未受信项目 banner 文案（`renderProjectTrustWarningIfNeeded`）。
   pub(crate) fn format_untrusted_project_banner() -> String {
       format!(
           "This project is not trusted. Project {} resources and packages are ignored. Use /trust to save a trust decision, then restart kiana.",
           kiana_core::config::CONFIG_DIR_NAME
       )
   }
   ```

2. `render_project_trust_warning_if_needed` 里的 `format!(...)` 改为
   `&format_untrusted_project_banner()`；颜色（`ThemeColor::Warning`）、padding `(1, 0)`、
   `Spacer` 逻辑、两处前置判定一律不变。
3. 新增：

   ```rust
   #[cfg(test)]
   mod tests {
       use super::format_untrusted_project_banner;

       #[test]
       fn formats_untrusted_project_banner_verbatim() {
           let banner = format_untrusted_project_banner();
           assert_eq!(
               banner,
               "This project is not trusted. Project .kiana resources and packages are ignored. Use /trust to save a trust decision, then restart kiana."
           );
           assert!(!banner.contains('\n'));
           assert!(!banner.contains('\u{1b}'));
       }
   }
   ```

   期望串里的 `.kiana` 写死（与 `formats_untrusted_project_warning_verbatim` 同风格），
   用于锁死文案；变化时必须让测试失败。
4. 复跑 AC18 决策表确认 `AppMode::Interactive => false`，不改该测试。

## 死代码分支清理

`app.rs` 的 `project_trusted` 最后一个 `else` 改为 `true`，并加中文注释说明：到达此处时
override 与缓存均为 `None`，`should_resolve_project_trust == false` 只能因为
`has_trust_requiring_resources == false`；没有需要信任的资源即受信，原表达式同样被 `||`
短路成 `true`，因此 store 读取是死代码。

- 只删 `captures.trust_store.get(&cwd) ... map_err(...)? ...` 这一个表达式；
  前三个分支、`should_resolve_project_trust` 定义、`CreateRuntimeCaptures.trust_store`
  字段（`:2253`，仍被 `:2347` 使用）都不得改动。
- 等价性推导写进报告第 1 节。
- 改后用既有信任 e2e 回归组证明零行为变化（见验证自检）。

## 语义口径

1. `auto_trust_candidate` 与内联表达式逐字等价：`override.is_none() && !has_resources`，
   `cwd` 原样返回，不规范化、不读 store。
2. banner 文案逐字不变；`CONFIG_DIR_NAME` 仍是唯一插值来源。
3. 除死代码 `else` 外，三个文件行为零变化；不做顺手重构、不改注释措辞、不重排代码。
4. `app.rs` 中 `auto_trust_candidate` 只出现一次（调用点）；注释与字符串不得含该标识符。
5. 新增测试只用 `TempDir`，不读写真实 `~/.kiana`、`/etc/kiana`；不得用
   `std::env::set_var`。
6. 不新增依赖；`Cargo.toml`/`Cargo.lock` 零变化。
7. 注释与报告用简体中文；标识符、测试名、断言文案用英文；不得新增「TS 源：...」式
   历史溯源注释。

## 不得触碰

- `crates/kiana-config/src/**`、`crates/kiana-config/tests/**`、
  `crates/kiana-interactive/src` 的其它文件、`crates/kiana-coding-agent/src` 的其它文件、
  两者的 `tests/**` 与夹具；
- `docs/guide/**`（S8 才改文档）、`ARCHITECTURE.md`、`CLAUDE.md`、
  `docs/implementation/`、`docs/plans/plan/`、`reference_project/`、`spec/`、`schemas/`；
- 既有测试、辅助结构、断言、超时；`should_warn_untrusted_project_follows_the_decision_table`
  与 `formats_untrusted_project_warning_verbatim` 一行不改；
- banner 与 warning 文案；任何 `*.snap`。
