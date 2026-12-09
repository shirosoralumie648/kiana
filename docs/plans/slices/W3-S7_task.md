# W3-S7 任务书（非 Rust）：文档四象限导航总索引 `docs/INDEX.md` + 云端移动端/遥测/多端同步/免 SSH 远控产品文档 + 断链巡检

## 目标
本切片是纯 Markdown 文档切片（**零 Rust 改动、零 Cargo 锁竞争**），整理全仓文档四象限入口并为本轮落地的云端移动端、遥测、临时登录、四层记忆与免 SSH 远控补齐权威用户与架构指南：
1. 新建 `docs/INDEX.md`：按 **Diátaxis 四象限（快速上手 / 使用指南 / 架构与协议规范 / 演进计划与评测）** 建立全仓文档总导航，串联 `docs/START_HERE.md`、`docs/guide/`、`docs/implementation/kiana-v1/`、`docs/plans/README.md`、`cloud/kiana-worker/README.md`、`web/README.md`、`desktop/README.md`；
2. 新建 `docs/guide/cloud-mobile-and-mesh.md`：系统记录用户已确认的完整产品化方案与落点代码路径：
   - 移动端开箱即用对话大脑（Cloudflare Workers + DO `cloud/kiana-worker/` + `web/` PWA，按需二选一升级云容器或本机 `kiana connect`）；
   - `new-api` / `sub2api` 配额与 API 中转集成（`UpstreamQuotaGateway`）；
   - 四管道遥测隐私分级（`off` / `essential` 默认 / `diagnostics` / `full`）与服务端二次脱敏；
   - 账号设备身份与零残留临时登录（`--ephemeral` RAM-only 零落盘 + 手机 Step-up Approval）；
   - 四层记忆（`UserGlobal`/`ProjectShared`/`DeviceLocal`/`EphemeralSession`）+ 双层配置（`PortableProfile`/`MachineLocal`）共享策略矩阵；
   - 免 SSH 出站 WSS 设备远控（`kiana connect` + 本地策略天花板 + 可选 X25519/ChaCha20-Poly1305 E2EE）；
3. 用只读 Python 脚本扫描 `docs/INDEX.md`、`docs/guide/*.md`、`cloud/kiana-worker/README.md`、`web/README.md` 中的全部相对路径 Markdown 链接，确保新建文档 0 断链并输出全量 `docs/guide/` 链接巡检报告（若发现 `docs/guide/` 内确有明显失效链接，顺手修复并列入报告）。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- NEW `docs/INDEX.md`
- NEW `docs/guide/cloud-mobile-and-mesh.md`
- （仅若巡检发现 `docs/guide/*.md` 有明确断链才小修对应行，绝不碰 `CLAUDE.md`、`ARCHITECTURE.md`、`README.md`、`docs/START_HERE.md`、`docs/plans/plan/`、`crates/`、`scripts/`！）
- NEW `docs/plans/slices/W3-S7_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **不得违反 `check_architecture.py --check-docs`**：不引入陈旧 crate 数或二进制目标数。
3. 文案用简体中文，标识符/路径/命令保持英文原样，确保所有相对路径链接指向真实存在的仓库文件。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W3-S7_result.md`）
```bash
python3 -c '
import pathlib, re
targets = [pathlib.Path("docs/INDEX.md"), pathlib.Path("docs/guide/cloud-mobile-and-mesh.md")] + sorted(pathlib.Path("docs/guide").glob("*.md"))
seen = set()
broken = []
total = 0
for p in targets:
    if p in seen or not p.is_file(): continue
    seen.add(p)
    txt = p.read_text(encoding="utf-8")
    for m in re.finditer(r"\[[^\]]+\]\(([^)]+)\)", txt):
        raw = m.group(1).strip().split("#")[0]
        if not raw or raw.startswith(("http://", "https://", "mailto:", "file://")): continue
        total += 1
        if not (p.parent / raw).exists():
            broken.append((str(p), raw))
print(f"Scanned {len(seen)} docs, {total} relative links, {len(broken)} broken")
for item in broken: print("  BROKEN:", item)
assert not broken, f"Broken links found: {broken}"
'
python3 scripts/check_architecture.py --check-docs
git status --short -- docs/INDEX.md docs/guide/
```

完成后将中文结果报告写入 `docs/plans/slices/W3-S7_result.md`。
