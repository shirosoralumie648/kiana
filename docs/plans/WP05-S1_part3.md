
【验收】
- `cargo nextest run -p kiana-config --test shell_settings`：AC01 的 5 个、AC02 的 5 个、validate_shell_matrix、background_settings_parse_and_validate、shell_write_byte_golden、shell_write_is_idempotent 全绿。
- `cargo nextest run -p kiana-config --test settings_migrations` 全绿，含新增 2 个。
- `cargo nextest run -p kiana-config` 全量零失败。
- kiana-core、kiana-tools 全量通过。kiana-session、kiana-coding-agent 除沙箱预期失败外通过（只编译不受影响的 crate 也要 check 通过）。
- `grep -rn "Do not import Claude Code" crates/kiana-config/src/settings/deprecated.rs` 零命中。
- `git diff --stat -- crates/kiana-session crates/kiana-coding-agent crates/kiana-tools` 为空（调用方不改）。
