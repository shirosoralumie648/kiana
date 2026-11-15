# 发布流程

本页讲什么：`.github/workflows/release.yml` 如何把 tag 变成 GitHub Release 资产，操作者如何发布
一个版本，以及哪些环节尚未接入（特别是 `kiana update --self` 自更新闭环）。

## 1. 范围与现状

- 工作流：`.github/workflows/release.yml`。
- 产物：`kiana` 与 `kiana-rpc` 两个独立二进制，按平台打包为 `tar.gz` / `zip`。
- 工作流只做构建、打包、校验和与发布，**不跑测试**；测试门禁仍由 `.github/workflows/gate-check.yml`
  的 `verify` job 负责。
- 本工作流**尚未在真实 GitHub Actions 上运行过**。本次改动只做了 YAML 静态校验（见 §8）；
  第一次 `v*` tag push 是它的首次真实执行。非 Linux 平台能否编译也由这次执行确认。
- 自更新闭环未实现，见 §7。

仓库根的 `dist/` 是本地手工产物目录，已被 `.gitignore` 忽略，与本工作流无关。

## 2. 触发方式

| 触发 | 行为 |
| --- | --- |
| push tag `v*` | 用该 tag 构建并发布 |
| `workflow_dispatch` | 必须填写已存在的 `tag` 输入；`prepare` 校验 tag 并解析出 commit SHA |

两条路径都在 `prepare` job 校验 tag 以 `v` 开头。手动触发**不会创建 tag**：tag 必须先推送。
`build` job 按 `prepare` 解析出的 commit SHA checkout，避免“校验的是 tag、构建的是分支 HEAD”。

`concurrency.group` 为 `release-<tag>`（`github.event.inputs.tag` 优先，否则 `github.ref_name`），
且 `cancel-in-progress: false`：同一 tag 的 push 与手动触发共用一个组，不会并发发布；也不会
取消进行中的发布（半上传的 release 需要手工清理）。

## 3. 平台矩阵

| platform | runner | Rust target | 归档 | 沙箱 |
| --- | --- | --- | --- | --- |
| `linux-x86_64` | `ubuntu-latest` | `x86_64-unknown-linux-gnu` | `tar.gz` | bubblewrap / Landlock（依赖宿主） |
| `macos-aarch64` | `macos-latest` | `aarch64-apple-darwin` | `tar.gz` | 不可用（fail-closed） |
| `macos-x86_64` | `macos-15-intel` | `x86_64-apple-darwin` | `tar.gz` | 不可用（fail-closed） |
| `windows-x86_64` | `windows-latest` | `x86_64-pc-windows-msvc` | `zip` | 不可用（fail-closed） |

`macos-latest` 是 arm64 镜像；Intel 主机使用 `macos-15-intel` 标签。GitHub 会回收旧的 runner
镜像，若该标签失效，需要同时更新 workflow 与本页。

**非 Linux 平台沙箱不可用。** `kiana-sandbox` 的 bubblewrap/Landlock 后端都在
`#[cfg(target_os = "linux")]` 下编译；在 macOS/Windows 上请求沙箱返回
`SandboxError::Unsupported` 并按 fail-closed 失败，不会退化成无隔离执行。这些平台的发布包
可以构建和运行，但沙箱能力没有实现，也没有本机实测。

## 4. 构建与打包

- 工具链：`dtolnay/rust-toolchain@stable`，与 `gate-check.yml` 一致。workspace 的
  `rust-version = "1.97"` 是 MSRV 下限，`rust-toolchain.toml` 固定 stable 通道。
- 构建命令：

  ```bash
  cargo build --release --locked -p kiana-coding-agent \
    --bin kiana --bin kiana-rpc --target <target>
  ```

  `--locked` 保证使用仓库提交的 `Cargo.lock`。
- `Cargo.toml` 的 `[profile.release]` 已设置 `lto = true`、`codegen-units = 1`、`strip = true`。
  Unix job 仍显式调用一次 `strip`（防止 profile 以后改动）；Windows MSVC runner 没有 GNU
  `strip`，依赖 profile 的 `strip = true`。
- 打包布局：目录 `kiana-<tag>-<platform>/` 内含 `kiana`、`kiana-rpc`，归档名为
  `kiana-<tag>-<platform>.tar.gz` 或 `.zip`。

## 5. 发布资产与校验

`release` job 下载四个平台的归档，在 `dist/` 中生成覆盖归档的 `SHA256SUMS`，再用
`softprops/action-gh-release@v2` 上传：

- `kiana-<tag>-linux-x86_64.tar.gz`
- `kiana-<tag>-macos-aarch64.tar.gz`
- `kiana-<tag>-macos-x86_64.tar.gz`
- `kiana-<tag>-windows-x86_64.zip`
- `SHA256SUMS`

tag 含 `-`（如 `v0.1.0-alpha`）时自动标记为 prerelease；`generate_release_notes` 生成说明。
`release` job 需要 `contents: write`，其余 job 只有 `contents: read`。

用户侧安装与校验步骤见 [快速开始](../guide/getting-started.md#1-安装)。

## 6. 操作步骤

1. 确认待发布 commit 已通过 `gate-check` 的 `verify`（`cargo check --workspace --all-targets`、
   定向 nextest、product E2E）。release workflow 本身不跑测试。
2. 在待发布 commit 上打 tag 并推送：

   ```bash
   git tag -a v0.1.0-alpha -m "v0.1.0-alpha"
   git push origin v0.1.0-alpha
   ```

3. 在 Actions 页面观察 `release` workflow。四个 build job 全绿后 `publish release` 才运行。
4. 失败处理：在同一 commit 上重跑用 Actions 的 “Re-run failed jobs”，或用 `workflow_dispatch`
   填入该 tag。直接再次推送同一个 tag 不会触发（除非 force 改写 tag，那会移动 tag）。不要重复
   创建同名 release 资产。
5. 回滚：在 GitHub Release 页面删除对应资产，或把 release 标记为 prerelease 停止分发。
   工作流不修改仓库内容，回滚不涉及代码。

`kiana --version` 输出 workspace 包版本（当前 `0.1.0`），该值由 `kiana-core` 的 `VERSION`
在编译期取自 `CARGO_PKG_VERSION`，见 [快速开始](../guide/getting-started.md#版本说明)。tag 命名
以 workspace 包版本为准。

## 7. 未实现：自更新闭环

`kiana update --self` 在 `crates/kiana-coding-agent/src/package_manager_cli.rs` 里有两条路径：

- 版本发现：`get_self_update_plan` 调用 `KIANA_API_BASE_URL/api/latest-version`
  （`LatestKianaRelease`）；未配置时报 `Could not determine latest kiana version:
  KIANA_API_BASE_URL is not configured.`。
- 安装：managed 安装布局（`get_active_managed_install_root` 非空）走
  `run_managed_self_update`，需要 `KIANA_INSTALLER_API_BASE` 或由 `KIANA_API_BASE_URL`
  派生的 `api/installer/releases`，下载 `<base>/<version>/package.json` 与
  `package-lock.json` 后执行 `npm ci`；未配置时报 `Managed updates are unavailable`。
  其它安装方式按 `packageName@version` 走 npm/pnpm 更新，Windows 只允许 npm/pnpm。

两条路径都面向 TS/npm 安装布局，与本工作流产出的两个独立二进制不兼容。要让自更新闭环，需要：

1. **release 清单端点**：返回版本、平台、资产 URL 与 SHA256。建议在 `KIANA_API_BASE_URL`
   下新增，不复用 npm 的 `package.json` 契约。
2. **Kiana-native 下载器**：在 `update --self` 的安装路径中新增按平台下载的分支，替代
   `run_managed_self_update` 的 npm 分支与 `packageName@version` 的 npm/pnpm 安装；按
   `target_os` / `target_arch` 选择资产，校验 SHA256 后原子替换二进制。
3. **版本检查扩展**：`KIANA_API_BASE_URL/api/latest-version` 现在只返回
   `LatestKianaRelease { version, packageName?, note? }`
   （`crates/kiana-core/src/changelog.rs`）；若要走“发现新版本 → 提示升级”，需要扩展字段
   或另建端点。
4. **产物签名**：启用自更新前补上 macOS notarization 与 Windows 代码签名，否则默认下载执行
   未签名二进制不可接受。

以上均不在本次改动内。release workflow 只负责产出可手工下载、校验和安装的资产。

## 8. 本地验证工作流

本次没有真实触发 CI。可以做的静态检查：

```bash
python3 - <<'PY'
import yaml

with open(".github/workflows/release.yml", encoding="utf-8") as fh:
    doc = yaml.safe_load(fh)
print(doc)
PY
```

若本机安装了 `actionlint`，再运行：

```bash
actionlint .github/workflows/release.yml
```

首次真实执行以 GitHub Actions 的结果为准；在 tag push 之前，macOS/Windows 的编译可行性
没有保证。
