# ADR-W09 沙箱受管 Loopback Proxy

> 当前模块归属。权限路径使用 `kiana-policy`，受管代理与 OS 约束位于 `kiana-sandbox`，HTTP 分发由 `kiana-core` 提供。

## 状态

现行实现（2026-12-23 源码核对）支持 Linux bubblewrap 托管代理。需要宿主提供代理配置和可用的隔离网络传输。
Landlock、macOS Seatbelt 和 Windows relay 不支持托管代理，收到这项隔离要求会拒绝启动。下文保留历史架构约束及
Master PRD 的 `SEC-03` 发布验收目标。

## 背景与约束

需要让受控构建工具按需访问包仓，同时约束进程直连外网、DNS、宿主服务及云实例元数据。当前 `NetworkPolicy::ProxyOnly` 通过 `ensure_launch_policy` 检查隔离端点和宿主配置。Linux bubblewrap 使用独立网络命名空间及受管传输，宿主代理先校验目标再拨号。其他后端或传输无法建立时拒绝启动。`kiana-core` 的 HTTP dispatcher 是应用进程的代理与企业 TLS 配置，子进程的网络隔离仍由沙箱后端执行。[地址政策](../../../crates/kiana-sandbox/src/network_policy.rs) · [沙箱启动守卫](../../../crates/kiana-sandbox/src/lib.rs) · [HTTP dispatcher](../../../crates/kiana-core/src/http_dispatcher.rs)

## 架构决策

1. 沙箱网络明确区分 `Disabled`、`ProxyOnly` 和显式批准的 `FullAccess`。`ProxyOnly` 由宿主受管代理负责解析、验证、拨号与审计。子进程可访问的代理端点只绑定该隔离环境可见的数字 loopback 地址和专用端口。宿主代理通过按进程或沙箱隔离的受管传输收流，监听端生命周期绑定沙箱实例。隔离环境不共享宿主 loopback、解析服务 IPC、外部网络命名空间或任意宿主 socket。启动器注入指向专用端点的 `HTTP_PROXY` / `HTTPS_PROXY` 与需要的客户端兼容配置，剥除继承的上游凭据及可诱导直连的 `NO_PROXY` 等变量。网络强制由 OS 层执行，环境变量只用于正常客户端发现代理。代理失效或隔离不可用时关闭网络或拒绝该要求联网的启动，返回结构化原因。

2. HTTP absolute-form 请求校验规范化域名、协议、端口及 `Host` 的一致性。HTTPS 走 HTTP CONNECT，SOCKS5 只允许域名目标的 TCP CONNECT，使用同一允许列表和目的地址检查。禁止 SOCKS5 `UDP ASSOCIATE`、`BIND` 与原始 IP 目标。HTTPS 连接保留原始容器或进程发起的端到端 TLS，不签发中间人证书。受管代理对 TLS 入口只按有界的明文 ClientHello 元数据验证 SNI 与已批准的 authority 一致，无有效可见 SNI、ECH 或协议不符时拒绝。CONNECT 目标的域名准入约束连接层，受信目标后续在加密应用层提供何种转发服务由允许列表治理。预设仅纳入经审查的包仓及必需 CDN，拒绝可任意转发的服务。

3. 域名先进行 IDNA ASCII、大小写与末尾根点规范化，严格按 DNS 标签边界匹配显式主机和经声明的子域规则，拒绝歧义 authority。合并配置时拒绝规则只增不减，`deniedDomains` 优于 `allowedDomains`，空允许列表代表零网络。目标端口默认限定为 TLS 443，确有明文兼容需求时经显式规则开放 HTTP 80。内置预设须按需启用并可查版本及实际解析到的规则：crates.io 预设含 `index.crates.io`、`static.crates.io`、`crates.io`，npm 预设含 `registry.npmjs.org`，PyPI 预设含 `pypi.org`、`files.pythonhosted.org`。Git 依赖、私有 registry 和额外 CDN 各自过准入。重定向产生的新请求仍走同一条政策，不从上一次授权继承跨域连接。

4. 拒绝应用直连外网和系统 DNS，覆盖 IPv4、IPv6、TCP、UDP、替代 DNS、IPv4 映射和 NAT64 表示。受管代理只在域名准入后用配置的宿主受信解析器解析，禁止将未知域交给解析器，禁止 DNS 搜索后缀和未授权解析渠道。核对 CNAME 链与企业策略，为所有返回的 A/AAAA 做保守地址分类，混合安全与禁区答案时拒绝整组。实际连接复用已经验证的数字地址，避免后续 DNS 重新解析改变落点。拒绝本机接口和已配置宿主地址、环回、私网、链路本地、云元数据、组播和保留地址。拒绝信息记录规则与安全分类，不暴露本地 DNS 配置和原始凭据。

5. 企业 `HTTPS_PROXY` / `https_proxy` 由创建沙箱的宿主在已合并企业策略后解析。上游代理端点本身来自管理员批准的受信配置，并保持与 sandbox egress 目标检查独立。受管代理仍先批准并解析 origin，CONNECT 转发至已校验的数字地址，原始 TLS SNI 与主机名校验留在终端客户端。企业上游若只接受域名并独立重新解析，须具备受管连接目标绑定及相同地址约束的可验证契约，否则该级联保持关闭。无可用上游、407、超时或校验失败时返回明确错误，不隐式直连，也不使用继承的 `NO_PROXY` 绕开企业策略。连接到 HTTPS 上游本身时由宿主使用受信私有 CA，源站私有 CA 由 sandbox 内的客户端以受控只读信任材料验证，mTLS 私钥遵守自身凭据隔离。级联凭据保留在宿主管理进程，不传给脚本或模型。

6. Linux `bwrap` 保留隔离网络命名空间，命名空间内 loopback 前端仅经专用 FD 与宿主代理交换受管数据。Linux Landlock 的 TCP 限制仅能作为纵深保护，须通过独立隔离强制代理端点唯一及 UDP/解析器封闭，无法满足时保持 `Disabled`。macOS Seatbelt 仅开放专用代理地址端口并限制解析 IPC 和非业务宿主 socket，若平台规则无法唯一绑定端点则不宣告支持。Windows 分支在有效平台隔离可证明地址级和 DNS 边界、受管管道能绑定当前子进程前，保留启动守卫。禁止监听 `0.0.0.0` 或把宿主的共享 loopback 当无隔离的例外。[bwrap](../../../crates/kiana-sandbox/src/bwrap.rs) · [Landlock](../../../crates/kiana-sandbox/src/landlock.rs) · [Seatbelt](../../../crates/kiana-sandbox/src/seatbelt/profile.rs) · [Windows relay](../../../crates/kiana-sandbox/src/windows_relay.rs)

## 备选方案与权衡

- 继续全断网能最大化隔离并可作为错误恢复默认，但无法从受控包仓拉取依赖。为可用后端增加代理专用模式。
- 仅设置代理环境变量可以覆盖标准包管理器，无法约束不理会配置的脚本与子进程。保留 OS 出站隔离，并对每条域名和实际拨号做校验。
- 运行透明 TLS 中间人可见应用层路径，却改变端到端信任关系、增加私钥和原文泄漏面。采用 TLS 透传、连接准入与对预设目的域的审查。

## 代码落位与不变量

| 现有落位 | 实施职责 |
| --- | --- |
| `kiana-sandbox::network_policy` 的 `NetworkPolicy`、`classify_destination`、`connect_proxy_destination` | 宿主代理的目的地址权威。拓展受管协议解析、域规则、解析器及限额时保留对已检查 `SocketAddr` 拨号的不变量。 |
| `kiana-sandbox` 的 `SandboxPolicy::with_network_policy`、`ensure_launch_policy`、`bwrap`、`seccomp`、`landlock`、`seatbelt`、`windows_relay` 和 `env_policy` | 选择通过能力探测的隔离平台，控制监听器、代理地址和环境注入。连接建立、空闲、总时限、同时连接数和缓冲大小有上限。退出或取消时关闭受管连接并回收监听器。 |
| `kiana-config::settings`、`kiana-core::http_dispatcher` 的 `TlsSettingsInput` / `TlsEnvInput` | 上层完成被授权的配置合并和 CA/企业代理参数加载，再把经校验的必要参数传给叶子层。`kiana-sandbox` 不新增反向依赖。Provider、工具 HTTP 客户端和 MCP 可复用上层 TLS 配置约定，子进程 `ProxyOnly` 仍服从 OS 隔离。 |
| `kiana-session::agent_session::builtin_tools`、`kiana-mcp::transports::stdio` | `bash` 与 stdio MCP 共享同一网络边界，并保留各自凭据隔离。`sandbox.excluded` 只对宿主权限管线批准的准确命令及参数生效，结果与原因进入审计。 |

[架构分层](../reference/ARCHITECTURE.md) · [配置模型](../../../crates/kiana-config/src/settings/schema.rs) · [本地工具政策](../../../crates/kiana-session/src/agent_session/builtin_tools.rs) · [MCP stdio](../../../crates/kiana-mcp/src/transports/stdio.rs) · [ADR-W04](ADR-W04.md) · [ADR-W14](ADR-W14.md)

## 兼容性与回滚

- 既有显式 `FullAccess` 保留配置含义，受 Workspace Trust 和企业约束。旧布尔联网配置的显示与转换需保留来源，禁止静默转换成默认开放。无网络模式、读保护与凭据隔离维持原语义，空预设不会扩大访问范围。
- 从 `Disabled` 按工作区显式切换到代理预设。坏配置、上游不兼容或后端探针失败时可撤回预设并恢复 `Disabled`，关闭在途连接并保留拒绝诊断。部署回滚须先撤去未受旧版本支持的代理配置，再启动旧二进制；被企业锁定的沙箱策略随回滚资料保留。

## 可执行验证门禁

现有回归覆盖受管拨号拒绝、Linux bubblewrap 的代理隔离与生命周期，以及应用 HTTP dispatcher。真实 CLI 和 MCP 的发布验收仍需按下列条件运行。

```bash
cargo test -p kiana-sandbox --tests -- security_redteam::managed_proxy_blocks_internal_and_metadata_addresses_before_dial --exact
cargo test -p kiana-sandbox --tests -- sandbox::
cargo test -p kiana-sandbox --tests -- managed_proxy_launch::
cargo test -p kiana-core --test http_dispatcher
```

发布 `SEC-03` 采用受控包仓、TLS 服务、企业上游、DNS 和主机网络日志的隔离夹具，在真实 CLI `bash` 与 stdio MCP 路径逐平台跑。须对每个宣布支持的后端收集进程和宿主的连接/解析记录，验证正常 crates.io/npm/PyPI 安装、TLS 源站校验和受信企业上游级联，同时覆盖禁用预设、未授权的重定向、私网解析、IPv4/IPv6、DNS 查询约束、代理失效的关闭网络行为和无凭据日志。实际设备须验证 `407`、失信私有 CA 与代理超时分类，以及无管理员批准时禁止走沙箱例外。保存命令、退出码、后端探针和经脱敏的网络轨迹。这一组完整的产品发布门禁目前为 `UNVERIFIED`。
