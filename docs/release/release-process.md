# 发布流程

[release.yml](../../.github/workflows/release.yml) 先验证版本 tag 和构建门禁，再构建 CLI、RPC、Host 与 Desktop，汇总签名、SBOM 和校验清单并检查发布工件。v1.0 的放行依据见 [发布治理规范 §7](RELEASE_ROADMAP_AND_GOVERNANCE.md#7-go--no-go-发版放行总检查表) 和 [REL-S4 验收记录](../plans/slices/REL-S4_result.md)。

## 1. 触发与预演

| 触发 | 输入与行为 |
| --- | --- |
| push `v*` tag | 解析已推送 tag 的提交，流水线通过后申请发布 |
| `workflow_dispatch` | 提供已存在的 tag。`publish` 默认为 `false`，以构建和校验工件完成预演。设为 `true` 时申请发布 |

同一个 tag 共用 `release-<tag>` 并发组，进行中的运行会继续执行。构建和检查统一检出 tag 解析得到的提交。`gates` 通过后才开始构建平台矩阵。推送 `v*` tag 或手动选择 `publish: true` 时，`gates` 还会下载同一提交最近一次成功的 `gate-check` push 运行中的 `verify-evidence`，校验 G0 记录的提交、树和证据摘要。`publish: false` 预演仍运行源码门禁。实际发布经过受保护的 Actions `release` 环境审批。手动预演前，如推送 tag 已发起发布，先在发布审批中拒绝该预演 tag 的发布，并等该运行结束，再以 `publish: false` 触发。安装和回滚预演使用隔离的用户数据。

## 2. 发布前准备

1. 在候选提交中维护根更新日志里与 tag 对应的确切版本节，记录面向用户的变更与组件兼容性，并纳入四个锁文件。tag 的数值版本须与根工作区、Tauri 配置、Desktop UI 和 TypeScript SDK 的包及锁文件、Python SDK 的 `pyproject.toml` 一致。Desktop Rust 包须与 tag 的完整版本一致（去掉 `v`），已安装的 RC 才能验证同基准的后续 RC 和 Stable。[根 CHANGELOG.md](../../CHANGELOG.md)
2. 在推送正式 tag 前，确认同一提交的 [gate-check.yml](../../.github/workflows/gate-check.yml) push 运行成功且 `verify-evidence` 工件仍可下载。先完成预演中的原生构建、签名、安装、更新和回滚，再进入 Stable 放行评审。
3. 在仓库端保护版本 tag，启用发行版的不可变设置，配置受保护的 `release` 环境及其审批人。核对签名凭证与可信更新源。发布负责人在证据中记录 tag 与 commit SHA、签名身份和密钥 ID、各目标平台的校验结论及流水线链接。

## 3. 平台矩阵

| 平台 | GitHub Actions runner | Rust target | CLI 归档 / Desktop 安装器 | OS 沙箱 |
| --- | --- | --- | --- | --- |
| Linux x64 | `ubuntu-22.04` | `x86_64-unknown-linux-gnu` | `.tar.gz` / `.AppImage`、`.deb` | 自动探测 bubblewrap，缺失时尝试 Landlock 并告警。二者都不可用时拒绝需要隔离的命令 |
| macOS arm64 | `macos-latest` | `aarch64-apple-darwin` | `.tar.gz` / `.dmg` | 自动探测 Seatbelt（`/usr/bin/sandbox-exec`），不可用时拒绝需要隔离的命令 |
| macOS x64 | `macos-15-intel` | `x86_64-apple-darwin` | `.tar.gz` / `.dmg` | 同上 |
| Windows x64 | `windows-latest` | `x86_64-pc-windows-msvc` | `.zip` / `.msi` | 原生 Windows 对需要 OS 沙箱的命令拒绝执行。需隔离时在 WSL2 内使用 Linux 版和 Linux 沙箱 |

Linux 从 bubblewrap 降级至 Landlock 后，可写工作区内的受保护子路径可能失去只读限制。沙箱验收应记录实际选定后端和降级告警。Windows 原生发布包的启动和安装冒烟与 WSL2 沙箱测试分别记录。macOS 的 `seatbelt_live` 是 CI 门的一部分，发布候选仍需在 arm64 与 x64 上安装、启动和验证沙箱。更多后端行为见 [沙箱使用手册](../guide/sandbox.md)。

## 4. 构建与签名

- 四个构建目标使用 Rust stable 和 `Cargo.lock`（`--locked`）构建 `kiana`、`kiana-rpc` 和 `kiana-host`。Unix 构建的文件标记为可执行。各 CLI 归档同时包含许可证、归属声明和根更新日志的当版摘录。`kiana-env` 可从源码构建用于 SSH 远端预览，随包发布计划在 v1.1。Rust、TypeScript 和 Python SDK 随源码提供，在 CI 运行真实 CLI 二进制 E2E，公开注册表发包计划在 v1.1。
- Desktop 使用 Node.js 22，通过 `npm ci` 按 `desktop/ui/package-lock.json` 安装依赖，再用 `npm run build` 生成 WebView 资源。Tauri 以 `tauri-runtime` 功能构建，打包同一目标的 `kiana-host` 作为 sidecar。Linux runner 需要 GTK、WebKitGTK 和 Tauri 打包工具，AppImage 打包需要运行环境支持。
- **macOS** 使用 Developer ID Application 身份签署独立二进制、sidecar、应用和 DMG。公证通过后装订应用和 DMG，保留公证请求 ID。在原生 Runner 或测试机使用 `codesign --verify --strict` 验证代码签名，用 `xcrun stapler validate` 检查装订，并通过 Gatekeeper 打开下载的 DMG 和应用。
- **Windows** 在归档和打包前对独立二进制及 Host sidecar 做 Authenticode 签名，并签署最终 MSI。验证 SHA-256 代码签名、可信签名者与 RFC 3161 时间戳。在 Windows Runner 或测试机执行 `signtool verify /pa /all /tw <文件>`，检查解包后的 EXE 和下载的 MSI。
- **Linux** 发布的 AppImage 和 deb 通过签名的发布元数据及 `SHA256SUMS` 验证。验证通过后以 `chmod +x` 赋予下载的 AppImage 执行权限，或安装 deb。

| 用途 | GitHub Actions 配置 |
| --- | --- |
| macOS 签名与公证 | Secrets `APPLE_CERTIFICATE`（base64 编码的 Developer ID PKCS#12）、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY`（完整 Developer ID Application 身份）、`APPLE_ID`、`APPLE_PASSWORD`（Apple 专用密码）、`APPLE_TEAM_ID` |
| Windows Authenticode | Secrets `WINDOWS_CERTIFICATE`（base64 编码、具有公开可信链的代码签名 PFX）与 `WINDOWS_CERTIFICATE_PASSWORD`。使用 DigiCert 的 RFC 3161 时间戳服务 |
| Ed25519 发布元数据 | Secret `KIANA_RELEASE_ED25519_PRIVATE_KEY`（PEM 私钥）。仓库 Variables `KIANA_RELEASE_ED25519_KEY_ID` 和 `KIANA_RELEASE_ED25519_PUBLIC_KEY`（64 个十六进制字符的原始公钥） |

预演和 Stable 都要求有效的签名配置。缺少凭证、证书或签名不匹配、公证不通过时流水线失败。把信任公钥的出处和轮换记录保存在发布资产之外，供发布者和使用者独立核对。

## 5. 工件与发布门禁

GitHub Release 提供每个平台的 `kiana-<tag>-<platform>.tar.gz` 或 `.zip`，以及 `kiana-desktop-<tag>-<platform>` 加上 §3 所列扩展名的安装器。每个安装器配套一个 `<安装器文件名>.update.json`。发布还包含当版 `CHANGELOG.md`、`NOTICE`、`LICENSE`、`SHA256SUMS`、`manifest.json` 及其签名 `manifest.json.sig`。Syft 使用四个锁文件生成 CycloneDX JSON SBOM。

| SBOM | 锁文件 |
| --- | --- |
| `sbom-rust.cdx.json` | `Cargo.lock` |
| `sbom-desktop-rust.cdx.json` | `desktop/Cargo.lock` |
| `sbom-desktop-ui.cdx.json` | `desktop/ui/package-lock.json` |
| `sbom-sdk-typescript.cdx.json` | `sdks/typescript/package-lock.json`（含开发依赖） |

在组装候选工件后、发布前，流水线运行下列硬门禁。用下载到本地的同一组候选工件复核时，在 Linux 上准备 `7zip`、`msitools`、`squashfs-tools` 和 `dpkg-deb` 以检查安装器内容。

```bash
python3 scripts/check_release_artifacts.py --dir dist
```

校验器核对发布所需文件、归档内容及工件字节的 SHA-256，阻断混入的 `reference_project/` 和未清理的上游品牌或遥测外链。Tauri 嵌入前还会用 `python3 scripts/check_release_artifacts.py --scan-dir desktop/ui/dist` 检查前端构建结果。`NOTICE` 中的合法归属声明保留。仍内嵌 `opencode.ai` 的候选二进制会被拦截，需修复相应构建输入并换用新的候选。完整下载时可在工件目录运行 `sha256sum -c SHA256SUMS`，macOS 可用 `shasum -a 256 -c SHA256SUMS`，Windows 可用 `Get-FileHash -Algorithm SHA256` 核对相应条目。全套检验还需要 §7 所列签名检查。

## 6. 操作步骤

1. 使用已经推送的预演 tag 在 Actions 中手动执行 `publish: false`。推送拟发布的版本 tag 会自动发起发布申请，审批前核对 `prepare` 解析的 SHA。
2. 确认所有目标的构建、打包、安全检查和发布门禁通过，汇总平台签名、SBOM、安装、升级及回滚证据。受保护的发布环境批准后，工作流将完整工件上传到 draft，再公开发布。
3. 重跑失败 job 前确认失败原因、tag SHA 和已存在的 Release 状态。若上传中断并留下 draft，先核对其资产与状态，再决定清理该 draft 或使用新候选。已公开的 Release 保持原资产。若需修改内容，使用新的候选版本和 tag。
4. Stable 放行前核对所有治理项目，并汇总 REL-S3 的真实二进制 E2E 以及真机安装、升级、回滚及签名证据。最终 v1.0 Go/No-Go 仍受 REL-S3 E2E 门禁约束。[REL-S3 任务](../plans/slices/REL-S3_task.md) · [REL-S4 验收记录](../plans/slices/REL-S4_result.md)

## 7. 自更新闭环

### CLI 原生安装与更新

Linux/macOS 使用 `install.sh`，Windows 使用 `install.ps1`。安装脚本用 `SHA256SUMS` 校验归档，并在安装根目录 `bin` 下为 `kiana`、`kiana-rpc` 和 `kiana-host` 创建 Unix 符号链接或 Windows `.cmd` 启动器。首次安装可从可信渠道取得 Ed25519 公钥，并设为 `KIANA_RELEASE_PUBLIC_KEY`（64 个十六进制字符），以同时验证 `manifest.json.sig` 并对照签名清单中的归档摘要。发布门禁和 CLI 自更新要求 Ed25519 验签。发布清单沿用 CLI v1 schema（`schemaVersion`、`version`、`artifacts`）。[install.sh](../../scripts/install.sh) · [install.ps1](../../scripts/install.ps1)

用 OpenSSL 3 和从可信渠道取得的公钥 PEM 验证下载的清单原始字节。`manifest.json.sig` 是 64 字节的 Ed25519 分离签名。

```bash
openssl pkeyutl -verify -pubin -inkey trusted-release-ed25519.pem \
  -rawin -in manifest.json -sigfile manifest.json.sig
```

签名通过后，将所需文件的 SHA-256 与已签名的 `manifest.json` 中 `distribution` 的同名条目逐一比对，并确认与 `SHA256SUMS` 一致。`distribution` 以文件名为键、以 64 个小写十六进制字符为摘要，覆盖归档、安装器、SBOM、Desktop 更新清单及随附文本。任一验证失败时中止。CLI 的 `artifacts` 保留四个原生归档的摘要。

```text
kiana update --self [--check] [--yes] [--dry-run] [--json]
                    [--install-root <path>] [--manifest <path-or-url>]
```

| 参数 | 行为 |
| --- | --- |
| `--check` | 只检查，发现可用更新时退出 `10` |
| `--dry-run` | 预览更新计划 |
| `--yes` | 确认安装。与 `--check` 或 `--dry-run` 合用属于用法错误 |
| `--json` | 输出机器可读结果 |
| `--install-root` | 覆盖从当前安装推断的根目录 |
| `--manifest` | 选择显式清单路径或 URL，适用于已验证的本地工件或可信镜像 |

检查无更新或安装成功退出 `0`，下载、校验或替换失败退出 `1`。自更新要求签名清单和 `SHA256SUMS` 的目标归档摘要一致，并在解包前重算摘要。更新锁保护版本暂存与切换。Unix 使用 `current` 符号链接，Windows 使用 `current` 文件，三个稳定入口共用同一个版本指针。受管包管理器安装仍走各自的更新路径。

### Desktop Ed25519 验证

Desktop 主进程使用构建时注入的 `KIANA_DESKTOP_UPDATE_KEYS`（逗号分隔的 `id=32 字节公钥的十六进制`）与 `KIANA_DESKTOP_UPDATE_HTTPS_HOSTS`（发布构建指定 `github.com`）。每个 `.update.json` 包含该安装器的 Ed25519 签名，绑定语义版本、下载源、摘要、停更状态、目标三元组、组件和密钥 ID。

从已安装的旧版 Desktop 验证实际下载的候选。将安装器与其对应的 `<安装器文件名>.update.json` 放在同一目录，在「桌面维护」中点击「校验更新包」并选择清单。主进程按文件流计算安装器摘要，也支持旧版合并 JSON 更新包。安装器原始字节上限为 128 MiB，且候选版本须高于已安装版本。界面显示已校验的版本后才能继续本次预演的安装。遇到验签、摘要、版本、来源或绑定错误时终止。预演由操作者显式发起安装和回滚。

### 预演与紧急回滚

1. 在隔离的三平台测试机安装上一签名版本，将其安装包、清单、校验和、可信签名公钥、应用数据备份及版本指针留档。Unix 和 Windows CLI 可用 `KIANA_INSTALL_ROOT` 操作独立安装目录。记录旧版本的 `kiana --version`、Desktop 与 Host 握手状态及可重新打开的测试工作区。
2. 用 Beta 候选验证从安装到回滚的完整链路。验证签名、校验和及平台签名后，对 CLI 执行 `--check`、`--dry-run`、安装和首次运行。对 Desktop 验证目标平台清单、安装并确认能启动 sidecar。分别用篡改后的工件、伪造签名、未知密钥、错误平台或组件与停更清单演练拒绝路径，核实原版本及数据保持可用。
3. 若发现回归，先暂停候选和自动分发，保留日志与工件摘要。用 `gh release edit <上一版-tag> --latest` 将已审查的上一 Stable 恢复为 GitHub 最新发布，确认 `releases/latest` 指回其签名清单。更新镜像、下载页和支持停更的更新端。对仍可通过固定 URL 下载的故障版本发布停用通知，并核对实际服务的入口。[GitHub 不可变发布](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases)
4. 真机回退前退出 Desktop、Host 和其他写进程，保存当前工作副本和数据快照。CLI 从已经验签且已下载的上一版目录显式选择旧版本。用 `KIANA_INSTALL_BASE_URL=file://<绝对目录>` 运行 Unix 安装脚本的 `--version <上一版 tag>` 或 Windows 安装脚本的 `-Version <上一版 tag>` 完成受锁保护的重新激活。Desktop 按平台恢复上一版的匹配全套安装器或保留的 AppImage，避免混用不同版本的 UI 和 Host。遇到不兼容的数据迁移时，先保全新数据，再按发布记录恢复兼容备份。
5. 核对版本指针、签名、Desktop/Host 握手、工作区重开及保留数据，记录从启动回退到恢复可用的耗时和任何遗留问题。以治理规范的上一 Stable 快速回退目标为准，未达标纳入 Go/No-Go。修复应通过新 tag、重新签名、重新校验和完整验收后再恢复分发。

## 8. 本地自测

```bash
python3 - <<'PY'
from pathlib import Path
import yaml

workflow = yaml.load(Path(".github/workflows/release.yml").read_text(), Loader=yaml.BaseLoader)
assert "on" in workflow and "jobs" in workflow
PY

python3 scripts/check_release_artifacts.py --self-test
python3 scripts/check_architecture.py --check-docs
```

安装了 `actionlint` 时运行 `actionlint .github/workflows/release.yml`。本地自测覆盖工作流静态有效性、工件门禁与文档检查，真实签名凭证、安装器运行、真机回滚和公开发版由对应候选的 CI 和实测证据确认。
