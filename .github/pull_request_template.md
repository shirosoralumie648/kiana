## 变更说明

<!-- 说明这次 PR 解决的问题、变更范围和用户能看到的影响。附相关 Issue 或切片链接。 -->

## 验证记录

<!-- 和提交说明一样写。只写跑完的结果，不写“应该没问题”。 -->

- 跑过：
- 反证（修问题时填）：撤掉修复后，哪个测试失败，报了什么
- 没试：

## 提交前自查

- [ ] `python3 scripts/precheck.py` 通过，它会按改动挑选格式、架构、清单、Clippy 和测试
- [ ] 改动的 crate 跑过测试。`cargo nextest run -p <crate> --profile ci`
- [ ] 从用户入口走到看得见的结果，确认真的能用
- [ ] Wiki 写的是实际行为，做完的已经去掉“在做”标记
- [ ] 用户能看到的变化写进了 `CHANGELOG.md` 的 `[Unreleased]`，或者说明了为什么不用写
- [ ] 如果一个大功能到这里就做完了，跑过 `python3 scripts/release.py bump minor`。合并变绿后会自动发布
