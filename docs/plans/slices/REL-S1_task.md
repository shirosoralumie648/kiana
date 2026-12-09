# Slice `REL-S1`: 升级 `.github/workflows/gate-check.yml` 补齐 6 项公司级 CI 缺口并新增 `deny.toml`

## 1. 严格边界与禁令
- **唯一可修改路径**：
  - `.github/workflows/gate-check.yml`
  - `deny.toml`（新建）
  - `docs/plans/slices/REL-S1_result.md`（新建）
- **绝对禁止修改**：任何 Rust 代码、`Cargo.toml`、`Cargo.lock`、`desktop/**` 或 `.github/workflows/release.yml`；禁止任何 `git` 写操作。
- **权威依据**：
  - `docs/release/RELEASE_ROADMAP_AND_GOVERNANCE.md` §4.1、§5
  - `.github/workflows/gate-check.yml` 现有内容

## 2. 核心交付清单
1. **升级 `.github/workflows/gate-check.yml`**（保留全部既有 `gate-contract` / `verify` / `check-windows` / `verify-seatbelt-macos` 认证机制不破坏）：
   - 在 `gate-contract` 作业补齐：
     - `python3 scripts/check_desktop_isolation.py`
     - `python3 scripts/check_i18n_catalog.py`
   - 在 `verify` 作业补齐：
     - 为 TUI 颜色快照显式注入 `COLORTERM: truecolor`；
     - 将 Clippy 覆盖面从 13 crate 升级为全工作区 37 crate：`cargo clippy --workspace --lib --bins --no-deps -- -D warnings`；
   - 新增独立并行作业 **`desktop-and-sdks`**（`ubuntu-latest` + Node 22 + Python 3.10+ + Rust stable）：
     - `(cd desktop/ui && npm ci && npm run build && npm test)`
     - `cargo check --manifest-path desktop/src-tauri/Cargo.toml --all-targets`
     - `(cd sdks/typescript && node --test tests/*.test.ts)`
     - `python3 -m unittest discover -s sdks/python/tests -v`
   - 新增独立并行作业 **`supply-chain-audit`**：
     - 安装并运行 `cargo-deny check advisories licenses bans`（使用新建 `deny.toml`）与 `cargo-audit`；
     - 在 `desktop/ui` 运行 `npm audit --audit-level=high`（锁文件存在时执行）。
2. **创建仓库根 `deny.toml`**：
   - 适配 `cargo-deny` v0.16+ 格式，配置明确的开源许可证白名单（MIT、Apache-2.0、BSD-2-Clause、BSD-3-Clause、ISC、Zlib、Unicode-3.0、MPL-2.0 等与当前 `Cargo.lock` 实际依赖兼容的许可），严禁 GPL/AGPL/SSPL 静默混入；配置 advisories 策略（含清晰注释）。

## 3. 验收命令（全部必须退出 0）
```bash
python3 - <<'PY'
import yaml
from pathlib import Path
wf = yaml.safe_load(Path(".github/workflows/gate-check.yml").read_text(encoding="utf-8"))
jobs = wf["jobs"]
for j in ("gate-contract", "verify", "check-windows", "verify-seatbelt-macos", "desktop-and-sdks", "supply-chain-audit"):
    assert j in jobs, f"missing job {j}"
raw = Path(".github/workflows/gate-check.yml").read_text(encoding="utf-8")
for token in ("check_desktop_isolation.py", "check_i18n_catalog.py", "COLORTERM", "--workspace --lib --bins", "sdks/typescript", "sdks/python", "cargo deny"):
    assert token in raw, f"missing {token}"
print("OK: gate-check.yml validated with", len(jobs), "jobs.")
PY
python3 - <<'PY'
import tomllib
from pathlib import Path
data = tomllib.loads(Path("deny.toml").read_text(encoding="utf-8"))
assert "licenses" in data and "advisories" in data
print("OK: deny.toml valid TOML.")
PY
```
若本机已安装 `actionlint` 或 `cargo-deny`，同步运行并记录实际输出到 `docs/plans/slices/REL-S1_result.md`（未安装则如实注明）。
