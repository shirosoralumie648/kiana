# 发布流程

本页讲什么：`.github/workflows/release.yml` 如何把 tag 变成 GitHub Release 资产，操作者如何发布
一个版本，以及原生安装、自更新和签名的交付要求。

## 1. 范围与现状

- 工作流：`.github/workflows/release.yml`。
- 产物：`kiana` 与 `kiana-rpc` 两个独立二进制，按平台打包为 `tar.gz` / `zip`。
- 工作流只做构建、打包、校验和与发布，**不跑测试**；测试门禁仍由 `.github/workflows/gate-check.yml`
  的 `verify` job 负责。
- 本工作流**尚未在真实 GitHub Actions 上运行过**。本次改动只做了 YAML 静态校验（见 §8）；
  第一次 `v*` tag push 是它的首次真实执行。非 Linux 平台能否编译也由这次执行确认。
- 原生安装、自更新入口和发布签名的状态见 §7。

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
  `kiana-<tag>-<platform>.tar.gz` 或 `.zip`。发布工件还需要按 §7 打包 `CHANGELOG.md`。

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

## 7. 自更新闭环

原生安装使用平台归档、`SHA256SUMS` 和版本化安装目录。Linux/macOS 用
[`scripts/install.sh`](../../scripts/install.sh)，Windows 用 [`scripts/install.ps1`](../../scripts/install.ps1)。
安装脚本、工件校验器 `scripts/check_release_artifacts.py`、原生 CLI 自更新入口（`kiana update --self`）与发布工作流的
`CHANGELOG.md` / `manifest.json` 打包校验已接入；受管包管理器安装时 `kiana update --self` 继续沿用对应包管理器路径。

### 原生更新命令

```text
kiana update --self [--check] [--yes] [--dry-run] [--json]
                    [--install-root <path>] [--manifest <path-or-url>]
```

| 参数 | 行为 |
| --- | --- |
| `--check` | 仅检查版本，发现可用更新时退出 `10` |
| `--dry-run` | 预览更新计划，保持安装目录原样 |
| `--yes` | 跳过交互确认并安装。与 `--check` 或 `--dry-run` 合用时报用法错误 |
| `--json` | 输出机器可读结果 |
| `--install-root` | 覆盖从当前安装推断的根目录 |
| `--manifest` | 显式选择发布清单，供镜像或本地发布工件使用 |

检查无更新或安装成功时退出 `0`，下载、校验或替换失败时退出 `1`。安装时必须从
`SHA256SUMS` 找到目标平台归档的条目，并在解包前比对 SHA256。清单缺失、条目缺失或
摘要不匹配时中止，继续使用已有版本。解包拒绝逃逸目标目录的路径。

安装锁保护切换过程。先将校验通过的归档暂存并放入 `<installRoot>/releases/<version>`，
再原子替换 `current` 指针。脚本在 Unix 上使用符号链接，在 Windows 上使用版本指针文件，
由 `bin/kiana.cmd` 读取。切换失败时保留旧入口，二进制替换路径失败时恢复旧文件。已保留的旧版本
可通过重新激活回滚。

### 发布工件与签名前置

四个平台归档都应包含 `CHANGELOG.md`。平台打包步骤应先将它复制到各平台目录，再生成归档和
`SHA256SUMS`。[发布工作流](../../.github/workflows/release.yml)

发布前使用
[`scripts/check_release_artifacts.py`](../../scripts/check_release_artifacts.py) 检查四个归档名称、
归档内的 CHANGELOG 和哈希，并在工件目录运行 `sha256sum -c SHA256SUMS`。

R8/R9 要求正式启用原生自更新前完成 macOS 代码签名与公证、Windows 代码签名，并确定
可信发布源、签名验证及回滚策略。当前工作流产物为未签名构建，macOS 也未公证。
SHA256 比对验证归档与所取清单的一致性，发行者身份需要另行通过代码签名确认。
正式签名校验失败时应拒绝安装。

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
