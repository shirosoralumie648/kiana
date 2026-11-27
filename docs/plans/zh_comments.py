import sys, pathlib
base = pathlib.Path("/home/ctyun/code/kiana/crates/kiana-config/src/settings")
R = {
"shell.rs": [
("//! Effective shell settings and diagnostics for raw configuration values.",
 "//! `shell.*` 设置：从原始 JSON 解析出生效值，并对非法值给出诊断。"),
("// Claude Code defaults from utils/timeouts.ts and bounds from utils/shell/outputLimits.ts.",
 "// 默认值与上限取自 ClaudeCode 的 utils/timeouts.ts 与 utils/shell/outputLimits.ts。"),
("#[derive(Debug, Clone, PartialEq, Eq)]\npub struct ShellSettings {\n    pub path: Option<String>,\n    pub command_prefix: Option<String>,\n    pub login: bool,\n    pub persist_cwd: bool,\n    pub default_timeout_ms: u64,\n    pub max_timeout_ms: u64,\n    pub max_output_chars: u64,\n    pub snapshot: ShellSnapshotSettings,\n}",
 "/// 生效的 `shell.*` 设置；非法字段已逐个回落为默认值。\n#[derive(Debug, Clone, PartialEq, Eq)]\npub struct ShellSettings {\n    /// `shell.path`，已做 `~` 展开；空串保留为 `Some(\"\")`，由调用方视为未设置。\n    pub path: Option<String>,\n    /// `shell.commandPrefix`，拼在每条命令之前。\n    pub command_prefix: Option<String>,\n    /// `shell.login`：是否以 login shell 启动。\n    pub login: bool,\n    /// `shell.persistCwd`：是否在命令之间保留工作目录。\n    pub persist_cwd: bool,\n    /// `shell.defaultTimeoutMs`：调用方未指定超时时使用，不超过 `max_timeout_ms`。\n    pub default_timeout_ms: u64,\n    /// `shell.maxTimeoutMs`：单条命令允许的最大超时。\n    pub max_timeout_ms: u64,\n    /// `shell.maxOutputChars`：返回给模型的输出字符上限。\n    pub max_output_chars: u64,\n    /// `shell.snapshot.*`。\n    pub snapshot: ShellSnapshotSettings,\n}"),
("#[derive(Debug, Clone, PartialEq, Eq)]\npub struct ShellSnapshotSettings {\n    pub enabled: bool,\n    pub dir: PathBuf,\n    pub timeout_ms: u64,\n}",
 "/// 生效的 `shell.snapshot.*` 设置。\n#[derive(Debug, Clone, PartialEq, Eq)]\npub struct ShellSnapshotSettings {\n    /// `shell.snapshot.enabled`：是否启用 shell 环境快照。\n    pub enabled: bool,\n    /// `shell.snapshot.dir`：快照目录，默认 `<agent_dir>/shell-snapshots`。\n    pub dir: PathBuf,\n    /// `shell.snapshot.timeoutMs`：生成快照的超时。\n    pub timeout_ms: u64,\n}"),
("impl ShellSettings {\n    pub fn defaults(",
 "impl ShellSettings {\n    /// 全部取默认值；`agent_dir` 只用于推出快照目录。\n    pub fn defaults("),
("\npub fn validate_shell_settings(",
 "\n/// 校验数值范围与跨字段约束（default 不得超过 max 等），每个非法项产生一条 Warning。\n///\n/// 纯函数，不修改输入；回落默认值由解析流程负责。\npub fn validate_shell_settings("),
("    // A value that already failed parsing gets one diagnostic. Its fallback still honors the max.",
 "    // 已因类型错误报过诊断的值不再重复报；回落后的默认值仍须遵守 max 上限。"),
("        // The float representation of u64::MAX rounds up to 2^64.",
 "        // u64::MAX 转成浮点会向上取整为 2^64，所以用开区间。"),
],
"background.rs": [
("//! Effective background task settings and diagnostics for raw configuration values.",
 "//! `background.*` 设置：从原始 JSON 解析出后台任务的生效值，并对非法值给出诊断。"),
("#[derive(Debug, Clone, PartialEq, Eq)]\npub struct BackgroundSettings {\n    pub max_concurrency: u32,\n    pub retention_ms: u64,\n}",
 "/// 生效的 `background.*` 设置；非法字段已逐个回落为默认值。\n#[derive(Debug, Clone, PartialEq, Eq)]\npub struct BackgroundSettings {\n    /// `background.maxConcurrency`：同时运行的后台任务上限，至少为 1，默认 8。\n    pub max_concurrency: u32,\n    /// `background.retentionMs`：已结束任务的保留时长，默认 7 天；0 表示不保留。\n    pub retention_ms: u64,\n}"),
],
"deprecated.rs": [
("//! `shellPath` and `shellCommandPrefix` are deprecated aliases for `shell.path` and\n//! `shell.commandPrefix`. They remain readable and migrate on write (WP05).",
 "//! `shellPath`/`shellCommandPrefix` 是 `shell.path`/`shell.commandPrefix` 的弃用别名：\n//! 读取时仍兼容，写盘时迁移到规范键（WP05）。"),
],
"migrations.rs": [
("/// Apply the earlier migrations while preserving aliases for shell read diagnostics.",
 "/// 执行 shell 之前的各项迁移，保留 shell 别名，供 getter 报弃用诊断。"),
("/// 5. `shellPath` and `shellCommandPrefix` move into `shell` on write (WP05).",
 "/// 5. 写盘时把 `shellPath`、`shellCommandPrefix` 移入 `shell` 对象（WP05）。"),
("        // WP05-AC16 requires removal even when a canonical field already shadows the alias.",
 "        // 规范键已存在时也删除旧键：规范键本就遮蔽别名，删除不丢信息，且 WP05-AC16\n        // 要求写盘后不再含旧键。这与 queueMode 保留旧键的做法不同。"),
],
"mod.rs": [
("    /// Keep explicit nulls so object readers can diagnose them and honor key presence.",
 "    /// 保留显式的 null，让对象读取方能据此诊断，并按“键是否存在”判断遮蔽。"),
("                        // A cleared shell member can leave no object in the snapshot. Still\n                        // preserve other members from disk, including concurrent external edits.",
 "                        // 清除 shell 成员后快照里可能已没有 shell 对象，此时仍要保留磁盘上的\n                        // 其它成员，包括外部并发写入的修改。"),
("                    // A shell setter can replace the non-object value that blocked migration.",
 "                    // shell setter 可能已把阻止迁移的非对象值替换掉，这里补做迁移。"),
("    /// Effective shell settings with per-field defaults for invalid values.",
 "    /// 生效的 shell 设置，非法字段逐个回落默认值。"),
("    /// Warnings from parsing shell settings and reading legacy aliases.",
 "    /// 解析 shell 设置与读取旧别名时产生的 Warning。"),
("    /// Read effective shell settings and their warnings from the same snapshot.",
 "    /// 从同一份快照读出生效的 shell 设置及其 Warning。"),
("    /// Save the global shell login setting.",
 "    /// 写入 global 作用域的 `shell.login`。"),
("    /// Save the global shell working-directory persistence setting.",
 "    /// 写入 global 作用域的 `shell.persistCwd`。"),
("    /// Effective background task limits and retention.",
 "    /// 生效的后台任务并发上限与保留时长。"),
("    /// Warnings from parsing background settings.",
 "    /// 解析 background 设置时产生的 Warning。"),
("    /// Read effective background settings and their warnings from the same snapshot.",
 "    /// 从同一份快照读出生效的 background 设置及其 Warning。"),
],
"storage.rs": [
("    /// Keep a one-time copy of the current settings file while the caller holds the scope lock.",
 "    /// 首次迁移 shell 别名前为当前设置文件留一份备份；调用方须持有该作用域的锁。"),
("    // A failed copy must not leave a partial backup that blocks later attempts.",
 "    // 复制失败时不能留下残缺的备份文件，否则后续重试会因备份已存在而跳过。"),
],
}
ok = True
for name, reps in R.items():
    p = base / name
    s = p.read_text()
    for old, new in reps:
        n = s.count(old)
        if n != 1:
            print(f"{name}: count={n} for {old[:60]!r}"); ok = False; continue
        s = s.replace(old, new)
    p.write_text(s)
print("OK" if ok else "PARTIAL")
