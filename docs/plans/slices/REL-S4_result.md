# REL-S4 验收记录

**REL-S4 的发布流水线、产物校验器和发布手册已实现并完成本地自测。v1.0 最终 Go/No-Go 仍由 REL-S3 真实二进制 E2E 门控，当前为 No-Go（待证据）。** REL-S3 将后续执行。此次没有触发发布或签署正式工件。[REL-S3 任务](REL-S3_task.md) · [发布治理规范](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md#7-go--no-go-发版放行总检查表)

## 交付核对

| 项目 | 已实现 |
| --- | --- |
| 四目标构建与打包 | Linux x64、macOS arm64/x64、Windows x64。四个 CLI 归档均含 `kiana`、`kiana-rpc`、`kiana-host`、`LICENSE`、`NOTICE` 和根 `CHANGELOG.md` 中与 tag 对应的当版摘录。Desktop 打包同目标 Host sidecar，产出两份 DMG、MSI、AppImage 和 deb。 |
| SBOM 与完整性 | 三份 CycloneDX JSON 文件分别覆盖根 Rust、Desktop Rust 和 Desktop UI 锁文件。保留 CLI v1 清单的归档摘要结构，增加覆盖全部可校验工件的签名摘要表。每个 Desktop 安装器有单独的 Ed25519 更新清单。 |
| 发布签名 | 签名步骤依赖 Actions Secrets，密钥缺失、签名验证失败或公证未通过时失败。macOS 验证 Developer ID 签名、公证及应用和 DMG 装订。Windows 验证 Authenticode 和时间戳。发布清单和 Desktop 更新清单使用独立配置的 Ed25519 公钥验签。 |
| 合规与发布门禁 | 先扫 Tauri 嵌入前的 UI 资源，再用 `python3 scripts/check_release_artifacts.py --dir dist` 审查候选文件、归档和安装器。校验器核对 SHA-256 并拦截 `reference_project/` 及指定的上游品牌或遥测字符串，仅豁免指定 `NOTICE` 中的归属正文。候选通过后才能进入受保护的发布环境。手动触发可保留候选以供预演。 |
| 发布手册 | 已对齐平台沙箱、版本准备、签名、SBOM、升级验签和回滚步骤。CLI 和安装脚本继续使用现有的 SHA-256 校验，Ed25519 发布清单由流水线和操作者验证。Desktop 现有主进程支持验签，安装和回滚预演由操作者执行。 |

## 本地验证

| 检查 | 结果 |
| --- | --- |
| YAML 静态解析 | PASS。检查了重复键、事件、四目标矩阵、依赖关系和发布权限。16 段 Bash 通过 `bash -n`，3 段内嵌 Python 通过语法编译。 |
| `actionlint .github/workflows/release.yml` | 跳过。本机未安装，当前沙箱无法下载。PowerShell 和托管 runner 上的执行留待预演。 |
| `python3 scripts/check_release_artifacts.py --self-test` | PASS，12/12。覆盖合规包、合法 NOTICE、嵌套归档、混入目录、明文与 UTF-16 外链、主机二进制缺失、归档篡改、清单与更新摘要不一致。 |
| `python3 scripts/check_architecture.py --check-docs` | PASS，1/1。 |
| `python3 scripts/check_release_artifacts.py --scan-dir desktop/ui/dist` | PASS，扫描了现有构建的 427 份前端文件。 |
| 工作流片段联测 | PASS。在临时目录运行工作流的版本与日志检查、四目标归档打包、发布清单和五份 Desktop 清单签名及工件校验。使用临时 Ed25519 密钥，验证了合法签名、错误信任公钥和清单单字节篡改。此项使用合成安装器和 SBOM，并替换了安装器解析入口。 |
| Linux 安装器读取 | PASS。使用 `dpkg-deb` 和 `unsquashfs` 读取合成 deb 和 AppImage，放行干净包，拦截带禁止外链的包。DMG 和 MSI 的真实工具验证有待预演。 |
| 现有 Rust 发布测试 | 旧缓存测试程序运行 4 项，2 项通过，2 项失败。旧版工件夹具缺少新门禁所需资产，诊断断言检查的是旧版格式。缓存程序嵌入旧工作流，源码中的旧工作流文本断言仍需与新打包规则同步。Rust 测试及夹具超出本切片可写范围。 |
| 路径边界 | 仅修改任务指定的四个文件，路径范围内的 `git diff --check` 通过。未执行 Git 写操作。 |

当前工作树的 Rust 构建脚本仍将 OpenCode 供应商目录编入程序，代码中也含有 `opencode.ai`，并已在旧的本机发布二进制中查到该字节串。清除这些发布输入超出本切片可写范围。新候选若仍含该标记，合规门禁会阻断。[模型目录构建脚本](../../../crates/kiana-ai/build.rs) · [内嵌目录加载代码](../../../crates/kiana-ai/src/providers/catalog.rs)

## v1.0 Go/No-Go 清单

| 治理放行项 | 当前状态及剩余证据 |
| --- | --- |
| 干净基线、保护规则、tag SHA 与当版日志 | 待证。当前版本基准为 `0.1.0`，还需提交 v1.0 对应的版本、日志和完整锁文件。 |
| `gate-check` 全绿 | 待证。发布文档检查已通过，仍需候选 SHA 对应的完整 Actions 记录，并更新旧版 Rust 发布测试及夹具。 |
| 漏洞和许可证门禁 | 待证。流水线已接入 SBOM 生成，仍需真实候选的 SBOM 与 audit/deny 报告。 |
| NOTICE、品牌/遥测残留与参考目录混入 | 校验器自测已通过。真实候选仍需干净的打包扫描记录，现有内嵌 OpenCode 标记会被阻断。 |
| G0、G1、G2 真实二进制门禁 | 待取得同一候选的 Gate Evidence。 |
| WORK-01、VER-01、DESK-01、UI-01..12 和 MAW-01..12 | 待 REL-S3 E2E 及三平台真机证据。 |
| 一周内部 Dogfooding 与 5 项可用性任务 | 待取得报告和 P0 阻塞记录。 |
| 大仓性能指标 | 待 REL-S3 的可复现压测数据和候选门禁结果。 |
| 平台签名、自更新验签、安装和回滚 | Ed25519 片段自测已通过。待有实际凭证的 GitHub Actions 预演及 macOS、Windows、Linux 真机安装、升级、验签、回滚证据。 |
| CLI 与 Desktop 脱敏诊断包 | 待取得候选的隐私泄漏检查与操作记录。 |

最终签核须在 REL-S3 完成后，按治理规范将上述证据与同一候选 tag 和 SHA 核对，再审批公开发布。[发布操作手册](../../release/release-process.md)
