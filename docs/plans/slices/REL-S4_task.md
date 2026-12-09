# Slice `REL-S4` (`U4`): 升级 `release.yml`（全二进制 + Desktop + SBOM + 签名/回滚）、产物合规检查脚本与发布文档对齐

## 上位依据
- [docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md) §4–§7
- 前置已完成：`REL-S1`、`REL-S2-repo`、`REL-S2-doctor`、`REL-S3`。

## 精确可写路径（严格边界）
- `.github/workflows/release.yml`
- `scripts/check_release_artifacts.py`（新增产物合规校验脚本）
- `docs/release/release-process.md`
- `docs/plans/slices/REL-S4_result.md`

**严禁修改**：业务 Rust/TS 源码、根 `Cargo.toml`/`Cargo.lock`；严禁执行 git 写命令。

## 核心交付要求
1. **升级 `.github/workflows/release.yml`**：
   - 同步构建并打包 `kiana`、`kiana-rpc`、`kiana-host` 与三平台 Desktop 安装产物（macOS `.dmg`、Windows `.msi`、Linux `.AppImage`/`.deb`）；
   - 附带根 `CHANGELOG.md` 当版摘录、SHA-256 校验清单与 **CycloneDX JSON SBOM**（Rust + `desktop/ui`）；
   - 接入 macOS 签名与公证、Windows Authenticode 签名与 Ed25519 自更新验签步骤（均通过 Secrets 门控并带安全失败检查，不硬编码凭证）；
   - 在发布发布前加入 `python3 scripts/check_release_artifacts.py --dir <dist>` 硬阻断门禁。
2. **新增 `scripts/check_release_artifacts.py`**：
   - 自动扫描待发布产物目录与压缩包，断言：
     1. 必须存在核心二进制（`kiana`, `kiana-host`）、`NOTICE`、`LICENSE`、SBOM 与 `SHA256SUMS`；
     2. **0 处 `reference_project/` 文件混入**；
     3. **0 处未清理的 OpenCode 品牌/遥测外链（`opencode.ai`, `@opencode/`, `sentry.io`）残留**（跳过 `NOTICE` 合法归属声明）；
     4. 校验 `SHA256SUMS` 与所有归档文件逐字节一致。
   - 自带单元测试/自测模式，用临时构造的合规包与投毒包（混入 `reference_project` 或 `opencode.ai`）验证能精确放行与拦截。
3. **同步更新 `docs/release/release-process.md`**：
   - 修正过时的非 Linux 沙箱/构建描述，补齐 `v1.0` 三平台签名、SBOM、自更新验签与安全回滚演练 Runbook，确保 `check_architecture.py --check-docs` 通过。

## 验收命令与证据输出
1. YAML 静态解析 + `actionlint`（如环境已装）零告警；
2. `python3 scripts/check_release_artifacts.py --self-test` 退出 0；
3. `python3 scripts/check_architecture.py --check-docs` 退出 0；
4. 完整核对记录与 `v1.0 Go/No-Go` 清单状态写入 `docs/plans/slices/REL-S4_result.md`。
