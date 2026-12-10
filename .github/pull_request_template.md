## 变更说明

<!-- 说明这次 PR 解决的问题、变更范围和用户能看到的影响。附相关 Issue 或切片链接。 -->

## 验证记录

<!-- 记录运行过的命令、结果和 CI 链接。未运行、失败或不适用的检查请在此说明原因。 -->

## 提交前自查

- [ ] 工作区及测试目标通过编译。`cargo check --workspace --all-targets`
- [ ] 使用 nextest 验证受影响的 crate。`cargo nextest run -p <crate> --profile ci`
- [ ] 全工作区库与二进制目标通过 Clippy。`cargo clippy --workspace --lib --bins --no-deps -- -D warnings`
- [ ] 架构检查 5/5 通过（代码规模、依赖 DAG、JSON 序列化、文档、仓库卫生）。`python3 scripts/check_architecture.py`
- [ ] CPO 红线检查通过。`python3 scripts/check_cpo_redlines.py --strict`
- [ ] Desktop 与根 workspace 的隔离检查通过。`python3 scripts/check_desktop_isolation.py`
- [ ] 中英文 i18n 目录检查通过。`python3 scripts/check_i18n_catalog.py`
- [ ] 已在 `CHANGELOG.md` 的 `[Unreleased]` 记录用户可见变更，或在变更说明中注明此次无需更新的原因。
