# W22-S1 结果报告

六条切片验收命令最终均退出 0。默认 nextest 通过 180 项，跳过 3 项需要宿主机 TCP 的测试。三项测试另行强制执行后均在创建回环监听器时收到 `EPERM`，实际网络断言尚待宿主机复跑。产品级 `SEC-01` 和 `SEC-03` 仍待验收。

## 实现与验证

| 项目 | 结果 |
| --- | --- |
| PM-01 受管出网 | Linux Bubblewrap 的普通启动和带回执启动共用受管代理。每次启动在独立网络命名空间中建立 IPv4 回环监听器，通过专用 Unix FD 将监听器交给宿主代理。子进程仅能创建 IPv4 流式套接字，且所在网络无宿主接口或外部路由。进程退出或管理器释放时停止监听并清理连接。Landlock、Seatbelt 和原生 Windows 收到 `ProxyOnly` 时拒绝启动。 |
| PM-01 域名与目标检查 | 支持 HTTP absolute-form、HTTPS CONNECT、域名型 SOCKS5 TCP CONNECT。默认仅开 TLS 443，明文 HTTP 80 按准确域名启用。CONNECT 与 SOCKS5 在转发前核对可见 SNI，拒绝不匹配的 SNI 和 ECH，随后保留原始 TLS 字节流。未知域在解析前拒绝，拒绝规则优先。宿主解析器使用绝对域名并检查 CNAME 与 A/AAAA 结果，全组通过后才拨号。宿主地址、私网、链路本地和云元数据地址均受拦截。 |
| PM-01 预设、上游与例外 | `dev-packages` 包含 crates.io、npm、PyPI、GitHub 及任务列出的必要子域。子进程获得本地 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY` 和空 `NO_PROXY`，兼容大小写并剥除继承代理配置及常见敏感环境变量。企业上游只接收已检查的数字 CONNECT 目标。`sandbox.excluded` 对批准的绝对可执行路径与完整参数序列生效，由独立的宿主审批入口启动。 |
| PM-02 归因与重试 | `classify_denial` 和 `classify_relay_denial` 结合确认退出状态、策略、错误文本、系统错误和本次启动的宿主代理日志，识别读、写、域名、禁网、系统调用和符号链接逃逸六类拦截。诊断卡可提出单一真实目录或准确域名的重试建议。宿主批准后由 `spawn_approved_retry` 创建单次策略，原会话策略保持原权限。显式拒绝和受保护路径继续生效。Landlock 的实进程测试验证了越界写入与 `denyRead` 的归因。 |
| PM-09 / PM-10 平台、Git 与继承 | `SandboxToml` 从宿主明确指定的文件加载配置，支持 `strict`、`dev-packages`、`offline` 与自定义 `extends`，累积继承的拒绝规则。未设置旧环境变量时，管理器与文件工具统一采用工作区写入策略。WSL2 对长 shell 脚本跳过文件名解析，对真实路径参数继续检查。原生 Windows 无 OS 隔离时，文件工具保留路径和 `denyRead` 护栏。摘要持续显示 Landlock 降级提醒。 |
| PM-10 Git 实测 | 已验证的已有 Git 仓库和关联 Worktree 可按策略放行必要元数据写入。Bubblewrap 合成夹具实际完成 `index.lock` 改名和 Worktree 元数据目录创建，写入 `.git/config` 与 `.git/hooks` 均返回只读文件系统错误。严格模式及缺失 `.git` 的目录继续使用完整只读保护。夹具未运行 Git 写命令。 |
| PM-11 凭据 | 宿主可用 `bind_authorization` 绑定准确域名。显式 HTTPS absolute-form 转发在宿主 TLS 适配器验证证书和域名之后注入授权头。绑定值保留在宿主侧，透传的 CONNECT 和 SOCKS5 不做头部注入。单测验证准确域匹配、相邻域和子域无头部泄漏、缺少 TLS 适配器时拒绝配置。HTTPS 企业上游同样需要宿主注入证书验证适配器。 |

主要入口见 [proxy.rs](../../../crates/kiana-sandbox/src/proxy.rs)、[proxy_transport.rs](../../../crates/kiana-sandbox/src/bwrap/proxy_transport.rs)、[violation.rs](../../../crates/kiana-sandbox/src/violation.rs)、[retry.rs](../../../crates/kiana-sandbox/src/retry.rs)、[preset.rs](../../../crates/kiana-sandbox/src/preset.rs) 和 [summary.rs](../../../crates/kiana-sandbox/src/summary.rs)。

本切片修改限定在 `crates/kiana-sandbox/**` 与本报告。工作区清单、锁文件和沙箱 crate 清单的前后哈希一致。未执行 Git 写操作，生产源码扫描未发现裸 `println!`、`eprintln!` 或 `serde_json::to_string`。

## 验收命令

四条 Cargo 命令均使用任务指定的环境变量 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`。

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-sandbox -- --check` | 0 | 通过 |
| `cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc` | 0 | Windows MSVC 交叉编译通过 |
| `cargo clippy -p kiana-sandbox --all-targets -- -D warnings` | 0 | 严格 Clippy 通过 |
| `cargo nextest run -p kiana-sandbox --test-threads 4` | 0 | 180 通过，3 跳过，运行 ID `11470e37-38a4-4f09-893b-868e35b52902` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 最终扫描 2,204 个文件，棘轮与 serde 均通过 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 新增违规 0 项 |

首次架构检查曾报告其他 crate 的超限。共享工作区更新后，最终全仓检查通过。

## 宿主机复跑与产品门禁

下列三个用例在本环境强制执行时均在 `TcpListener::bind` 返回 `EPERM`，未进入测试主体。强制运行退出码为 100，运行 ID 为 `a0ba8b2f-f1b1-450d-8292-189b321b84f3`。

- `bubblewrap_managed_proxy_isolated_from_host_and_closed_when_manager_drops` 核验实际子进程的网络隔离、代理环境、拒绝日志与监听器清理。
- `proxy::tests::live::pinned_enterprise_transport_for_http_connect_and_socks` 核验本地 DNS、数字目标及三个协议的企业上游转发。
- `proxy::tests::live::enterprise_407_never_falls_back_to_direct_origin` 核验上游认证失败后保持关闭。

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 \
  cargo nextest run -p kiana-sandbox --test-threads 4 --run-ignored only \
  -E 'binary(managed_proxy_launch) | test(proxy::tests::live::)'
```

已有凭据路径隔离、Landlock 实进程诊断与 Git 保护的测试证据。完整 `SEC-01` 和 `SEC-03` 还需用真实 CLI、stdio MCP、包管理器、公私 CA 和企业代理获取端到端记录，加验原生 Windows 与 macOS 实机。当前切片交付 crate 级配置与审批接口，CLI、TUI、Desktop 的接入及宿主 TLS 适配器属于上层集成。
