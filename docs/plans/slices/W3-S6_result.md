# W3-S6 桌面遥测与远控状态面板结果

**验收通过。** 任务书指定的五条检查命令均返回 0。按用例展开运行后，桌面 UI 共 50 项测试通过，其中本切片新增 7 项。

请求中的 `docs/plans/slices/W3-S6_task.md` 在工作区缺失。完整的任务书实际位于本结果路径。此次按该正文实施，并在报告末尾保留原文。

## 实现

- 设置页现有路由中增加只读面板，使用现有视图节点和中英翻译器。在缺少有效设置时显示默认档位 `essential`。四条管道按产品配置和 Worker 的同一档位策略展示。
- 免 SSH 设备列表呈现在线、离线或连接未知，以及只读、可提出写入申请或本地策略未知的徽章。设备列表区分状态不可用与没有绑定设备。临时会话快照使面板显示 `--ephemeral` 的内存保留、零落盘及退出清理提示。
- 面板根据输入快照生成展示内容，无网络请求、写入操作、表单或命令。当前桌面运行时尚未提供该快照。普通启动的设置页显示默认遥测档位与设备状态暂不可用，调用方提供快照后可显示相应的设备和临时会话状态。
- 生产改动为 `desktop/ui/src/cloud/meshTelemetryStatus.ts`、现有设置视图模型 `desktop/ui/src/viewmodels/routes.ts` 及两个语言目录。新增测试位于 `desktop/ui/tests/cloud_mesh_status.test.ts`。使用预装的 Node v26.12.1、tsc 和 Vite 验证，保留已有桌面工作区改动。

| 档位 | 产品指标 | 崩溃诊断 | 用量与计费 | 代理审计 |
| --- | --- | --- | --- | --- |
| `off` | 禁用 | 禁用 | 禁用 | 禁用 |
| `essential`（默认） | 禁用 | 允许 | 允许 | 禁用 |
| `diagnostics` | 允许 | 允许 | 允许 | 禁用 |
| `full` | 允许 | 允许 | 允许 | 允许 |

## 任务书验收命令与原始输出

前两条在 `/home/ctyun/code/kiana/desktop/ui` 执行，后三条在 `/home/ctyun/code/kiana` 执行。默认 Node 测试报告按测试文件计数。

### `npm run test:node`

退出码 0。

```text

> test:node
> node --test tests/*.test.ts

✔ tests/cloud_mesh_status.test.ts (245.676698ms)
✔ tests/protocol_state.test.ts (344.677368ms)
✔ tests/ui_views.test.ts (341.107738ms)
ℹ tests 3
ℹ suites 0
ℹ pass 3
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 377.111204
```

### `npm run build`

退出码 0。

```text

> build
> tsc --noEmit && vite build

vite v8.3.5 building client environment for production...
transforming...
✓ 34 modules transformed.
rendering chunks...
computing gzip size...
dist/index.html                   0.39 kB │ gzip:  0.26 kB
dist/assets/index-6sUi5Xzi.css    4.33 kB │ gzip:  1.62 kB
dist/assets/index-BACLju0a.js   269.91 kB │ gzip: 85.40 kB

✓ built in 609ms
```

### `python3 scripts/check_desktop_isolation.py`

退出码 0。

```text
OK: desktop remains isolated
```

### `python3 scripts/check_i18n_catalog.py`

退出码 0。

```text
OK: i18n catalogs agree
```

### `git status --short -- desktop/ui/`

退出码 0。

```text
 M desktop/ui/src/App.tsx
 M desktop/ui/src/api/client.ts
 M desktop/ui/src/i18n/en.json
 M desktop/ui/src/i18n/zh-CN.json
 M desktop/ui/src/main.tsx
 M desktop/ui/src/state/store.ts
 M desktop/ui/src/viewmodels/objects.ts
 M desktop/ui/src/viewmodels/routes.ts
 M desktop/ui/tests/protocol_state.test.ts
 M desktop/ui/tests/ui_views.test.ts
?? desktop/ui/.gitignore
?? desktop/ui/src/ErrorBoundary.ts
?? desktop/ui/src/cloud/
?? desktop/ui/tests/cloud_mesh_status.test.ts
```

## 补充核验

在 `desktop/ui` 运行 `node --test --test-isolation=none tests/*.test.ts`，逐项报告显示 50 项通过、0 项失败和 0 项跳过。对本切片修改的现有文件执行 `git diff --check`，返回 0。

## 附录：任务书原文

<details>
<summary>展开 W3-S6 任务书</summary>

# W3-S6 任务书（非 Rust）：`desktop/ui/` 增量对接遥测隐私档位与免 SSH 设备远控只读状态面板 + 全量构建/单测验证

## 目标
本切片是纯 `desktop/ui/` TypeScript / React 工作区（**零根仓 Rust 改动、零 Cargo 锁竞争、零联网 `npm install`**），在不破坏现有 WP22/WP23 五路由、i18n 成对目录与隔离门禁的前提下：
1. 新增轻量、只读消费端状态辅助与渲染模块 `desktop/ui/src/cloud/meshTelemetryStatus.ts`（支持 `TelemetryPrivacyTier` 默认 `essential` 显示、4 管道状态摘要、免 SSH 设备在线状态与本地策略天花板徽章、`--ephemeral` 零落盘提示文案，提供安全纯函数与中英双语键支持）；
2. 新增对应单元测试 `desktop/ui/tests/cloud_mesh_status.test.ts` 验证全部状态转换、默认 `essential` 档位、只读不发写调用、双语标签完备性；
3. 验证 `desktop/ui/` 现有全量 `tsc --noEmit`、`vite build`、`node --test tests/*.test.ts` 以及仓库既有隔离/i18n 门禁脚本（`scripts/check_desktop_isolation.py`、`scripts/check_i18n_catalog.py`）全部 100% 绿灯！

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- NEW `desktop/ui/src/cloud/meshTelemetryStatus.ts`
- NEW `desktop/ui/tests/cloud_mesh_status.test.ts`
- （仅若需要将只读徽章导出到 `desktop/ui/src/` 既有非脏文件或补充双语词条时，先检查 `git status --short -- desktop/ui/`，严禁覆盖 `desktop/ui/src/state/store.ts` 等已有本地改动！）
- NEW `docs/plans/slices/W3-S6_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **零外部网络依赖**：严禁运行 `npm install`！直接使用 `desktop/ui/node_modules` 已预装的 `tsc`、`vite` 和本机 Node v26.12.1。
3. **保留所有已有本地改动**：绝不回退 `desktop/ui/src/state/store.ts`、`desktop/ui/src/ErrorBoundary.ts` 等已有改动；遵守 `scripts/check_desktop_isolation.py` 与 `scripts/check_i18n_catalog.py` 全部隔离/双语契约。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W3-S6_result.md`）
```bash
cd /home/ctyun/code/kiana/desktop/ui
npm run test:node
npm run build
cd /home/ctyun/code/kiana
python3 scripts/check_desktop_isolation.py
python3 scripts/check_i18n_catalog.py
git status --short -- desktop/ui/
```

完成后将中文结果报告写入 `docs/plans/slices/W3-S6_result.md`。

</details>
