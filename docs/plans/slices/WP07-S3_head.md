# WP07-S3：未受信项目不加载项目与祖先目录的指令文件

## 目标

实现 `docs/plans/plan/WP07-project-trust.md` 的 WP07-AC07、WP07-AC08，并落实 D8：

1. `crates/kiana-resources/src/loader/context_files.rs` 新增
   `load_project_context_files_with_trust(cwd: &str, agent_dir: &str, project_trusted: bool) -> Vec<ContextFile>`：
   `project_trusted == false` 时**只返回全局 `<agent_dir>` 命中的候选文件**，不遍历 cwd 祖先链、
   不做 worktree 遮蔽判断。
2. 2 参 `load_project_context_files(cwd, agent_dir)` 保留且**委托 3 参入口并传 `true`**（D8）；
   它是 SDK/测试的既有入口，签名与行为不得改变。
3. `crates/kiana-resources/src/loader/mod.rs` 第 24 步调用点改为传
   `self.settings_manager.is_project_trusted()`。
4. 翻转 `crates/kiana-resources/tests/resource_loader.rs` 的
   `should_skip_project_resources_that_require_trust_when_project_is_not_trusted`：项目
   `AGENTS.md` 断言从 `any` 改为 `!any`；全局 `<agent_dir>/AGENTS.md` 的 `any` 断言保留（AC07）。
5. 新增 `trusted_context_file_loading_matches_the_legacy_two_arg_entry`：受信时 3 参入口与
   2 参入口结果逐项相等；第三参为 `false` 时只返回 `<agent_dir>/AGENTS.md`（AC08）。

不在本切片：`CONTEXT_FILE_CANDIDATES` 常量绑定与 `context_files.rs` 的跨 crate 常量断言
（S1 已落地，见下）；headless warning（S4）；`docs/guide/subagents.md` 等文档（S8）。

## 现状事实（工作区 = HEAD `66716e5`，已逐条核实）

### 指令文件加载器（`crates/kiana-resources/src/loader/context_files.rs`，共 214 行）

- 模块头文档（:1-30）写明：只做“找文件 + 读内容 + 去重”，crate 内唯一调用方是
  `DefaultResourceLoader::reload` 的第 24 步；`load_project_context_files` 同时经 `index`
  再导出为公开 API。**本切片需要更新这段流程描述，加入信任门禁。**
- 常量绑定（:41-44，S1 已落地，保持原样）：
  ```rust
  /// 每个目录的候选文件，按加载优先级排列。候选名、大小写变体和顺序以 `kiana-config` 为准。
  const CONTEXT_FILE_CANDIDATES: [&str; 5] =
      kiana_config::trust::manager::PROJECT_INSTRUCTION_FILE_CANDIDATES;
  ```
- 当前 2 参入口（:132-203），文档注释后函数体如下（节选，完整语义见文件）：
  ```rust
  pub fn load_project_context_files(cwd: &str, agent_dir: &str) -> Vec<ContextFile> {
      let resolved_cwd = resolve_path(
          cwd,
          &crate::loader::source_info_map::process_cwd(),
          &PathInputOptions::default(),
      );
      let resolved_agent_dir = resolve_path(
          agent_dir,
          &crate::loader::source_info_map::process_cwd(),
          &PathInputOptions::default(),
      );

      let mut context_files: Vec<ContextFile> = Vec::new();
      let mut seen_paths: HashSet<String> = HashSet::new();

      if let Some(global_context) = load_context_file_from_dir(&resolved_agent_dir) {
          seen_paths.insert(global_context.path.clone());
          context_files.push(global_context);
      }

      let shadowed_context_file = find_shadowed_context_file(&resolved_cwd);
      let mut ancestor_context_files: Vec<ContextFile> = Vec::new();
      let mut current_dir = resolved_cwd;

      loop {
          let context_file = load_context_file_from_dir(&current_dir);
          // 比较目录的真实路径而不是文件：worktree 的 AGENTS.md 若符号链接到主仓库文件，
          // 会解析成 shadowed 路径本身。
          let is_shadowed = match (&shadowed_context_file, &context_file) {
              (Some(shadowed), Some(file)) => {
                  let directory = canonicalize_path(&current_dir);
                  join_path(&directory, &basename(&file.path)) == *shadowed
              }
              _ => false,
          };
          if let Some(file) = context_file
              && !is_shadowed
              && !seen_paths.contains(&file.path)
          {
              seen_paths.insert(file.path.clone());
              ancestor_context_files.insert(0, file);
          }

          let parent_dir = dirname(&current_dir);
          if parent_dir == current_dir {
              break;
          }
          current_dir = parent_dir;
      }

      context_files.extend(ancestor_context_files);
      context_files
  }
  ```
- 文件末尾（:203-214）已有 `#[cfg(test)] mod tests` 与
  `context_file_candidates_are_shared_with_trust_trigger`（S1 已落地，**不要重复添加或改动**）。
- `ContextFile`（`crates/kiana-ext-api/src/system_prompt.rs:71-77`）派生
  `Debug, Clone, PartialEq, Eq, Serialize, Deserialize`，字段 `path: String`、`content: String`；
  `Vec<ContextFile>` 可直接 `assert_eq!`。

### 调用点与信任先例（`crates/kiana-resources/src/loader/mod.rs`）

- `pub mod context_files;`（:91）——测试可直接 `use kiana_resources::loader::context_files::...`。
- 第 24 步（:1275-1289）：
  ```rust
  // 24. 上下文文件。顺序由 load_project_context_files 固定：全局 → 根祖先 → cwd
  //     （最近的最后）；`no_context_files` 时跳过发现，但 override 仍会被调用。
  let agents_files = AgentsFilesResult {
      agents_files: if self.no_context_files {
          Vec::new()
      } else {
          context_files::load_project_context_files(&self.cwd, &self.agent_dir)
      },
  };
  let agents_files = match &self.agents_files_override {
      Some(agents_files_override) => agents_files_override(agents_files),
      None => agents_files,
  };
  write_lock(&self.state).agents_files = agents_files.agents_files;
  ```
- `self.settings_manager` 是 `SettingsManager` 字段（:553）；同文件
  `discover_system_prompt_file`（:1953）与 `discover_append_system_prompt_file`（:1972）
  已经用 `self.settings_manager.is_project_trusted()` 作项目 `.kiana/SYSTEM.md` 的门禁，
  本切片照此先例传入第 24 步即可。
- 再导出：`crates/kiana-resources/src/index.rs:46`
  `pub use crate::loader::context_files::load_project_context_files;`；
  `crates/kiana-coding-agent/src/sdk_exports.rs:249-252` 以 `loadProjectContextFiles` 导出。
  **本切片不改这两个文件**；新 3 参入口经 `kiana_resources::loader::context_files` 公开路径
  即可被测试使用（`pub mod` 已保证）。

### 测试（`crates/kiana-resources/tests/resource_loader.rs`）

- 导入（:19）：`use kiana_resources::loader::context_files::load_project_context_files;`
  需要新增 `load_project_context_files_with_trust`。
- 待翻转测试 `should_skip_project_resources_that_require_trust_when_project_is_not_trusted`
  （:816-890）。夹具：`TestDirs::new()`；写入 `.kiana/SYSTEM.md`、`agent/AGENTS.md`、
  `project/AGENTS.md`、项目扩展/技能/提示词/主题；以
  `SettingsManagerCreateOptions { project_trusted: Some(false) }` 注入 loader。当前断言：
  ```rust
  assert_eq!(
      loader.get_system_prompt().as_deref(),
      Some("Global system prompt.")
  );
  let agents_files = loader.get_agents_files().agents_files;
  assert!(
      agents_files
          .iter()
          .any(|file| file.path == s(&dirs.agent_dir.join("AGENTS.md")))
  );
  assert!(
      agents_files
          .iter()
          .any(|file| file.path == s(&dirs.cwd.join("AGENTS.md")))
  );
  ```
  后一条 `any` 必须翻转为 `!any`；前一条（全局）与 `SYSTEM.md`、扩展/技能/提示词/主题
  断言全部保持不动。
- 夹具 API（`tests/resource_loader_support/mod.rs`）：`TestDirs { temp: TempDir, agent_dir, cwd }`，
  `cwd = temp/project`、`agent_dir = temp/agent`；`temp_path(relative)`；`write_file(dir, relative,
  contents)` 自动建父目录；`new_loader(dirs, mutate)` 设置 `cwd`/`agent_dir` 并允许注入
  `settings_manager`。`s(&Path)` 返回 `String`。
- 直接调用的既有测试（:1875 起，如 `should_skip_the_main_repos_duplicate_when_the_worktree_root_has_its_own_context`）
  都是普通 `#[test]`（同步），AC08 新测试同样用普通 `#[test]`，不要写成 `#[tokio::test]`。
- AC08 夹具的“父目录”取 `dirs.temp.path()`（`cwd = temp/project` 的父目录即 temp 根）。

## 语义口径（必须严格按此实现）

1. **签名固定**：
   `pub fn load_project_context_files_with_trust(cwd: &str, agent_dir: &str, project_trusted: bool) -> Vec<ContextFile>`。
   参数顺序 cwd、agent_dir、信任值；不要引入 builder、枚举或选项结构体。
2. **2 参入口只做委托**（D8）：函数体仅调用
   `load_project_context_files_with_trust(cwd, agent_dir, true)`。不得复制逻辑，不得改名、
   不得删除，签名保持 `pub fn load_project_context_files(cwd: &str, agent_dir: &str) -> Vec<ContextFile>`。
3. **未受信语义**：`project_trusted == false` 时，仍先解析两个路径并读取全局
   `<agent_dir>` 候选文件（第一个命中）；**在全局文件处理完后立即 `return context_files`**。
   不得调用 `find_shadowed_context_file`、不得进入祖先链循环、不得读取 cwd 及其任何祖先目录的
   指令文件。全局候选不存在时返回空 `Vec`。
4. **受信语义逐字节等价**：`true` 分支就是现有实现整体迁移过去——解析顺序、`seen_paths`
   去重、遮蔽判断、头插顺序、最终“全局 → 根祖先 → … → cwd”都不变。不得顺手重构
   `load_context_file_from_dir`、`find_shadowed_context_file` 或 worktree 去重。
5. **信任结论来源唯一**：`loader/mod.rs` 第 24 步只传
   `self.settings_manager.is_project_trusted()`；不得读环境变量、不得读 `Settings` 字段、
   不得为 `ResolveProjectTrust` 或其它回调另开口子。
6. **不改旁路**：`no_context_files` 仍短路成空 `Vec`（此时不调用任何加载入口）；
   `agents_files_override` 仍在本模块返回后执行。两者都不因信任值改变。
7. **不缓存**：每次 reload 重新发现；不引入 `OnceCell`/会话级缓存（属 WP12）。
8. **文档注释**：更新 `context_files.rs` 模块头文档的“一次加载的执行流程”，写明
   “项目未受信时只读全局 agent_dir 的候选文件，不进入祖先链”；3 参入口写完整文档（含
   信任口径与顺序）；2 参入口文档改为“兼容入口，等价于 `project_trusted = true`”。
   全文简体中文；不得新增“TS 源：”式溯源注释（既有行原样保留）。
9. **测试隔离**：只用 `TestDirs` 临时目录；不得读写真实 `~/.kiana` 或 `/etc/kiana`；
   不得用 `std::env::set_var` 改进程环境变量。
10. **不新增依赖**：`Cargo.toml` / `Cargo.lock` 零改动；测试只用 `tempfile`、`std` 与
    现有 `support` 夹具。
11. **断言只增不减**：AC07 只允许把项目 `AGENTS.md` 断言由 `any` 改为 `!any`（增强），
    不得删除或放宽同测试的其它断言；AC08 新测试的受信对比与未受信长度/路径/内容断言
    都要在。

## AC 与测试

### AC07（翻转既有测试）

把 `crates/kiana-resources/tests/resource_loader.rs:816-890` 中的项目断言改成：

```rust
    assert!(
        agents_files
            .iter()
            .any(|file| file.path == s(&dirs.agent_dir.join("AGENTS.md")))
    );
    // 项目未受信：项目 AGENTS.md 不加载。
    assert!(
        !agents_files
            .iter()
            .any(|file| file.path == s(&dirs.cwd.join("AGENTS.md")))
    );
```

其余断言（`SYSTEM.md`、扩展、技能、提示词、主题）原样保留。

### AC08（新增测试 `trusted_context_file_loading_matches_the_legacy_two_arg_entry`）

放在 AC07 测试之后（约 :891），普通 `#[test]`：

1. 夹具：
   - `write_file(&dirs.agent_dir, "AGENTS.md", "global instructions");`
   - `write_file(dirs.temp.path(), "AGENTS.md", "ancestor instructions");`（cwd 的父目录）
   - `write_file(&dirs.cwd, "AGENTS.override.md", "project override");`
2. 受信等价：
   ```rust
   let trusted =
       load_project_context_files_with_trust(&s(&dirs.cwd), &s(&dirs.agent_dir), true);
   let legacy = load_project_context_files(&s(&dirs.cwd), &s(&dirs.agent_dir));
   assert_eq!(trusted, legacy);
   ```
   再用 `paths: Vec<&str> = trusted.iter().map(|file| file.path.as_str()).collect();`
   与 `position` 断言三份夹具文件都在结果中且相对顺序为
   全局 `<agent_dir>/AGENTS.md` < 父目录 `temp/AGENTS.md` < 项目 `AGENTS.override.md`
   （不要断言总数，运行环境祖先目录中的同名文件不影响本断言）。
3. 未受信：
   ```rust
   let untrusted =
       load_project_context_files_with_trust(&s(&dirs.cwd), &s(&dirs.agent_dir), false);
   assert_eq!(untrusted.len(), 1);
   assert_eq!(untrusted[0].path, s(&dirs.agent_dir.join("AGENTS.md")));
   assert_eq!(untrusted[0].content, "global instructions");
   ```

## 不得触碰

- `crates/kiana-resources/src/loader/context_files.rs` 中的 `CONTEXT_FILE_CANDIDATES` 绑定与
  `mod tests`（S1 已落地，AC03 resources 侧由 S1 覆盖；报告第 5 节注明即可）。
- `load_context_file_from_dir`、`find_shadowed_context_file`、worktree 去重与既有直接调用测试
  （:1875 起全部保持原样）。
- `crates/kiana-resources/src/index.rs`、`crates/kiana-coding-agent/src/sdk_exports.rs`
  （2 参入口签名不变，无需改动）。
- `schemas/`、`ARCHITECTURE.md`、`CLAUDE.md`、`docs/implementation/`、`reference_project/`、
  `spec/`。
- `Cargo.toml`、`Cargo.lock`、`.config/nextest.toml`。
- `docs/` 下任何既有文档；本切片唯一文档产物是 `docs/plans/slices/WP07-S3_result.md`。
