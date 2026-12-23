# 凭据与执行安全

## 凭据存储

在 settings 的 `credentials.store` 选择凭据后端。该设置适用于已保存的 provider 凭据。

| 模式 | 存储行为 |
| --- | --- |
| `file`（默认） | 使用 `<agentDir>/auth.json`，默认路径为 `~/.kiana/agent/auth.json` |
| `keyring` | 使用系统凭据存储。macOS 使用 Keychain，Linux 使用 `secret-tool` 和 Secret Service，Windows 使用 Credential Manager |
| `auto` | 钥匙串可用时优先使用。后端不可用时降级至 `file` 并报告原因。成功写入并校验钥匙串后，会移除已迁移的明文文件 |
| `ephemeral` | 凭据保存在当前进程的内存中，退出进程后丢弃 |

用 `kiana auth status --json` 查看 `credentialStore`，该字段反映当前生效的存储。例如 `auto` 降级后返回 `file`。
指定 `keyring` 时，后端故障会直接报告。切回 `file` 可从钥匙串恢复跟踪过的凭据，已有明文文件时保留该文件的内容。
[CLI 认证命令](cli.md#kiana-auth)

`auth.json` 存放明文凭据。Unix 上由 CLI 创建或写入的凭据文件使用 `0600`。
请保留该权限，并把凭据和备份放在只有账户所有者能访问的位置。可以用 `kiana auth status` 检查状态，
其输出只包含认证方式、存储和可用的账户元数据。显式调用 `auth print-api-key` 或
`auth print-bearer-token` 会把凭据写到 stdout。

对于空文件、无效 JSON 或顶层非对象，`auth status` 与 `auth logout` 会报告 `auth_json_invalid`。
读权限不足、路径是目录或其他 I/O 错误会报告 `auth_json_unreadable`。这两种情况均退出 `1`，
原文件的字节和权限会保留，登出也会保留钥匙串条目。请从可信备份恢复凭据文件或手动修正内容。
使用 `file` 或 `auto` 启动普通会话时，读取失败也会中止启动。普通会话的 `keyring` 模式直接使用系统钥匙串。

## HTTPS CA 与 mTLS

HTTP dispatcher 的 TLS 配置支持以下材料。完整设置键和环境变量见 [设置](settings.md#凭据与-http-tls)。

- `http.caFile` 提供附加 CA，系统信任根继续生效。受信设置中的 CA 和 `NODE_EXTRA_CA_CERTS` 可同时加载。
- mTLS 需要成对提供 PEM 证书 `http.clientCert` 和匹配的 `http.clientKey`。
  Unix 上请将客户端私钥文件设为 `0600`。当文件设置了其他用户可读位（`o+r`）时，TLS 解析器会产生
  `client key is world-readable` 警告。
- 客户端私钥必须是无密码短语的 PEM。加密私钥以及配置过的 `http.clientKeyPassphrase`
  会得到 `tls_client_key_encrypted`。请用文件权限和专用目录保护该私钥。

这些规则适用于使用 TLS 配置初始化的 HTTP dispatcher。WebSocket 使用独立的 TLS 栈。

## 执行边界

- **项目信任**控制项目设置和可执行资源是否加载。首次打开项目时，请核对信任提示中的扩展、hooks、
  MCP 服务器及指令。临时传入 `--approve` 或 `--no-approve` 只作用于本次运行。
  [项目信任与权限](permissions.md)
- **工具权限**检查工具调用、路径和网络目标，决定放行、询问或拒绝。显式拒绝优先。工作区之外的访问仍需
  按权限策略批准。 [权限规则](permissions.md)
- **操作系统沙箱**限制已获准执行的受管子进程。默认沙箱配置保护工作区内的敏感子路径，并限制可写根。
  网络访问在标准工作区沙箱中默认关闭。
  [沙箱与执行隔离](sandbox.md)

默认受保护的路径包括 `~/.ssh`、`~/.aws`、Kiana 凭据文件 `auth.json`、签名密钥目录、
Docker 配置和已知容器套接字。在需要 OS 隔离的策略下，接入沙箱读取门禁的文件预览和子代理
还会拦截 `.env`、`*.pem`、`*.key`，返回 `UNREADABLE_PATH`。普通 Agent 工具另有凭据路径检查。
遇到拦截时，可以核对目标路径与会话沙箱报告。
[受保护的读取路径](sandbox.md#受保护的读取路径)
