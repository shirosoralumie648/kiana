# Kiana v1.0 发布检查清单

每次候选发布使用一份清单。记录候选 tag、提交与树摘要、流水线链接及验收证据。只有完成并留有证据的项目才可勾选。 [发布流程](release-process.md) · [发布治理规范](RELEASE_ROADMAP_AND_GOVERNANCE.md#7-go--no-go-发版放行总检查表)

## 候选版本与门禁

- [ ] tag 与工作区、Desktop 和各 SDK 的版本一致。`CHANGELOG.md` 有该版本的用户变更与兼容性说明，发布候选纳入对应锁文件。
- [ ] 同一提交的 `gate-check` push 运行通过，`verify-evidence` 的 G0 记录可下载且对应候选提交及树。完成本版本治理规范要求的其他产品门禁。
- [ ] 三语言 SDK 均使用候选 `kiana` 二进制完成端到端测试。Desktop 编译、CLI 冒烟、设置及会话迁移均有当版证据。

## 构建与签名

- [ ] Linux x64、macOS arm64/x64 和 Windows x64 的归档均包含 `kiana`、`kiana-rpc` 和 `kiana-host`。Desktop 候选包含 Linux AppImage 和 deb、macOS DMG 及 Windows MSI。
- [ ] 验证 `manifest.json.sig` 的 Ed25519 签名和已签名清单的工件摘要，逐一对照 `SHA256SUMS` 并重算归档摘要。保留 CLI 与 Desktop 更新清单、许可证、归属声明、更新日志和四份 SBOM。运行 `python3 scripts/check_release_artifacts.py --dir dist`。
- [ ] macOS Developer ID 签名、Apple 公证与安装包的装订校验通过。Windows EXE 与 MSI 的 Authenticode 签名和时间戳校验通过。记录签名身份、公证请求 ID 与密钥 ID。

## 安装、更新、回滚与卸载演练

- [ ] 在三平台使用隔离的用户数据安装上一签名版本，再升级至候选版本并回滚。留存真实签名发布演练以及原生安装器和 CLI 更新的结果。
- [ ] 冒烟覆盖 CLI、TUI 和 Desktop 启动、宿主握手、重开会话和工作区、模型请求及适用的 OS 沙箱。记录 Linux 后端与可能的降级提示，并分别记录 Windows 原生启动和 WSL2 的 Linux 沙箱验证。
- [ ] 验证篡改摘要、无效签名及不兼容版本能被拒绝。核对回滚后旧版本仍可启动并打开测试会话。
- [ ] 用 `bash scripts/install.sh --uninstall` 或 `scripts/install.ps1 -Uninstall` 验证受管启动入口和发布目录均已清除，用户设置与会话仍可读取。

## 放行

- [ ] 维护者完成 Go/No-Go 评审，查验签名发布与真实二进制 E2E、真机安装、升级和回滚证据。
- [ ] 受保护的 `release` 环境批准后，复核发布页上的版本、工件清单与签名。保留候选记录与回滚所需工件。

[2026-11-07 移植阶段清单](../archive/release-checklist-2026-11-07.md)
