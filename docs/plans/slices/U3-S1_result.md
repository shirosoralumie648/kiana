# U3-S1 交付与验收

## 交付

原有 56 个 `ThemeToken::ALL` 条目的顺序、名称、色槽、描述和 fallback 均保持原样。以下 8 项按表中顺序追加。严格校验接受这些键并允许省略。运行时以同槽的颜色补齐省略项，显式值优先。

| 新增 token | 色槽 | Fallback |
| --- | --- | --- |
| `islandBg` | 背景 | `selectedBg` |
| `pulseBg` | 背景 | `selectedBg` |
| `decisionAccent` | 前景 | `accent` |
| `decisionBg` | 背景 | `selectedBg` |
| `execCellMuted` | 前景 | `muted` |
| `verifyPassed` | 前景 | `success` |
| `verifyPending` | 前景 | `warning` |
| `staleBadge` | 前景 | `warning` |

- 8 套精选主题编译进二进制，可通过两种主题列表入口发现并加载。Islands 保留规格 §10.1 的画布、浮岛、升高面、边框与焦点色，文本颜色按可读性调整。决策卡底色使用规格色值叠加到浮岛底色后的实色，以适配终端渲染。4 套社区色板附有 [MIT 许可证和源版本](../../../crates/kiana-theme/assets/LICENSE-opencode)。
- `appearance: "light"` 的部分自定义主题以 `light` 补齐缺失的必填颜色。未声明外观的旧主题仍按原有调色板推断明暗。运行时回归覆盖旧浅色和深色 JSON、省略新增键、显式覆盖、`system` fallback 及 ANSI 变暗属性。
- 校验错误指出具体字段。未知色名提供相近的合法 token，外观错误列出合法值，颜色错误给出支持的格式或变量定义提示，循环引用显示链路。终端回归覆盖非空 `NO_COLOR`、`TERM=dumb`、空 `NO_COLOR` 与 16 色模式下的样式和代码高亮。

## 对比度

下表记录每套新主题在核心文本色对中的最低 WCAG 对比度。色对包括正文与面板、搜索命中、工具输出、决策标题和验收状态。自动化门槛为 4.5:1，`high-contrast` 使用 7:1。[对比度与加载测试](../../../crates/kiana-theme/tests/curated_themes.rs)

| 内置主题 | 最低对比度 |
| --- | ---: |
| `islands-dark` | 4.80:1 |
| `islands-light` | 4.80:1 |
| `catppuccin` | 4.96:1 |
| `tokyonight` | 4.72:1 |
| `github-dark` | 5.15:1 |
| `nord` | 4.71:1 |
| `daltonized-dark` | 5.04:1 |
| `high-contrast` | 7.91:1 |

## 验收

Cargo 使用本次指定的环境和共享目标目录。Clippy 与 nextest 使用 `--locked`。

```sh
export COLORTERM=truecolor CARGO_INCREMENTAL=0 RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2
```

以 Git HEAD 为基准逐项比较，56 个旧 token 的变体、键名、色槽、描述和 fallback 全部一致。使用仓库检查器对 `crates/kiana-theme/src/` 的 11 个 Rust 文件单独扫描，ratchet、Serde、CPO 各为 0 项发现。

| 命令 | 退出码 | 实测结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-theme -- --check` | 0 | 格式检查通过 |
| `cargo clippy --locked -p kiana-theme --all-targets -- -D warnings` | 0 | 全目标检查通过 |
| `cargo nextest run --locked -p kiana-theme --test-threads 4` | 0 | 13 个测试程序，128 通过，0 跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 工作区 ratchet 和 Serde 检查均通过 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 工作区新增问题 0 项，97 项基线问题均在其他 crate |

最终 nextest 运行 ID 为 `fadeef24-d5f3-4368-879b-564bd3e08a7e`。文件修改限于本切片授权路径。Git 操作均为只读查询。
