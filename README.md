# Kiana

Kiana v1.0 编程代理的原生 Rust 实现，提供终端 CLI/TUI 透明驾驶舱、本地 Agent-native Desktop IDE、动态模型与推理路由、多代理集群工作流、脱敏诊断导出以及三语言无头 SDK。工作区包含 28 个 crate（6 个核心可执行目标），主程序是 `kiana`。

## 核心能力（v1.0）

- **CLI / TUI 透明驾驶舱（Glass-Box Cockpit）**：`kiana` 默认在终端主屏（`regular`）启动以保留滚动历史。`Alt+B` 打开 Inspector Drawer（Plan / Changes / Acceptance / Context X-Ray），`Alt+W` 切换抽屉焦点，`Alt+K` 打开 Command Palette，`Alt+O` 展开 ExecCell 工具细节，`Alt+S` 实时纠偏。
- **Desktop Agent-native IDE**：独立 Tauri 2 桌面壳运行 SolidJS `LiveWorkbench`，并监管本地 HTTP sidecar `kiana-host`。工作台集成 Monaco Editor、共享 `kiana-lsp` 诊断与跳转、`@pierre/diffs` 逐块操作、`ghostty-web` 终端与目录信任。宿主依赖闭包不包含 TUI 或 `kiana-coding-agent`。构建方式见 [Desktop 构建](docs/implementation/kiana-desktop/BUILD.md)。
- **动态模型与推理强度（M0）**：三层模型目录依次使用内置目录、`/v1/models` 动态发现和本地 `models.json` 与 `models.d/*.json`。可用推理强度取决于模型能力，范围是 `off` 到 `max`。
- **Agent 集群、实时工作流与分层提示词（AF）**：可编辑 `RoleCharter`、Git Worktree 隔离的子代理集群和运行期可热编辑的 DAG 工作流。TUI 和宿主控制面共用 `kiana-session::WorkEngine` 的 Work 操作与验收规则。七层系统提示词保留动态区的 `output_language`（默认 `auto`）与 Context X-Ray 的缓存未命中归因。
- **诊断与安全边界**：`kiana doctor` 与 `kiana doctor --bundle <path.zip>` 脱敏诊断归档；默认 `workspace` 权限基线 + OS 沙箱；Desktop Host 仅绑定回环地址并校验 Origin 与会话令牌。

### 扩展、集成与远端执行

| 能力 | 入口与边界 |
|---|---|
| TypeScript 扩展 | `kiana-extensions` 在 QuickJS 中加载 TS/JS 扩展，可注册工具、命令和事件。 |
| WASM 编程式工具调用（PTC） | `kiana-codemode` 在 WASM 中运行 QuickJS 脚本，经受控宿主桥批量调用工具。 |
| 三语言无头 SDK | Rust、TypeScript 和 Python SDK 均随源码维护并在 CI 运行真实 `kiana` 二进制端到端测试。同一 `stream-json` 协议支持 `initialize.host_tools` 与 `call_host_tool`。v1.1 计划分别发布到 crates.io、npm 和 PyPI。见 [Rust](crates/kiana-sdk/README.md)、[TypeScript](sdks/typescript/README.md) 和 [Python](sdks/python/README.md)。 |
| ACP | 编辑器可用 Agent Client Protocol 接入 `kiana --acp` 或 `kiana-host --protocol acp`。 |
| SSH 远端工具（源码预览） | `kiana --remote ssh://user@host/path` 通过 SSH 启动 `kiana-env`，在目标工作区执行文件和 shell 操作。v1.1 计划提供 `kiana-env` 独立发行包。见 [远端守护进程](crates/kiana-env/README.md)。 |
| Cloud Mesh（预览） | CLI 提供 `kiana connect` 与 `kiana sync` 预览入口。`kiana-protocol::mesh_sync` 提供配置同步策略、连接帧和状态契约。 |
| 记忆 | 四层记忆架构在 v1.0.0 启用 `User` 和 `Project` 两个持久层。`DeviceLocal`、`EphemeralMemory` 与 `MemorySyncEngine` 是面向 v1.1 的库预览 API。 |
| 原生 WASM 插件（v1.1 预览） | `kiana-extensions::wasm_host` 提供原生 `.wasm` 插件发现和运行时。 |
| 工具授权 | `kiana-policy` 提供由 `permissions.authorization` 配置的 Cedar / OAP 工具调用判定。 |
| 上游网关（Rust 库） | `kiana-ai::api::upstream_gateway::UpstreamGatewayPool` 提供端点选择和策略回退。支持 `openai-completions`、`openai-responses`、`anthropic-messages` 和 `google-generative-ai`。其余六个适配器在使用网关时立即报错。 |

## 文档

- 用户文档（入门、Desktop IDE、TUI 驾驶舱、模型、CLI、权限、MCP、沙箱等）：[docs/guide/README.md](docs/guide/README.md)
- 更新日志：[CHANGELOG.md](CHANGELOG.md)
- 架构与开发文档入口：[docs/START_HERE.md](docs/START_HERE.md)
- 项目总计划与进度总账：[docs/plans/PROJECT-MASTER-PLAN.md](docs/plans/PROJECT-MASTER-PLAN.md)

## 构建

v1.0.0 平台归档包含 `kiana`、`kiana-rpc` 和 `kiana-host`。安装脚本把三个命令放到同一安装目录的 `bin` 下。见 [安装与首跑](docs/guide/getting-started.md)。

需要 Rust 工具链（edition 2024，MSRV 1.97）。在仓库根目录：

```bash
cargo build --release -p kiana-coding-agent -p kiana-host
```

主要构建产物：

- `target/release/kiana`：CLI / TUI 交互式与无头主程序
- `target/release/kiana-rpc`：RPC 模式入口
- `target/release/kiana-host`：本地 HTTP / stdio / ACP 宿主（驱动 Desktop IDE 与双端控制面）

其余工作区可执行目标包括 `kiana-env`、`kiana-ai`、`kiana-evals`（详见 [docs/START_HERE.md](docs/START_HERE.md)）。

## 运行

```bash
# 启动 CLI / TUI 交互式驾驶舱
./target/release/kiana

# 运行只读环境诊断，或导出脱敏 ZIP 诊断包
./target/release/kiana doctor
./target/release/kiana doctor --bundle /tmp/kiana-diag.zip

# 启动本地 Desktop IDE 宿主（仅回环监听，将 <secret> 换成实际令牌）
KIANA_HOST_TOKEN='<secret>' ./target/release/kiana-host --protocol http --listen 127.0.0.1:0 --print-ready-json
```

配置文件默认位于 `~/.kiana/agent`，会话位于 `~/.kiana/agent/sessions`。可以用环境变量覆盖：

```bash
KIANA_CODING_AGENT_DIR=/path/to/agent \
KIANA_CODING_AGENT_SESSION_DIR=/path/to/sessions \
./target/release/kiana
```

## 网络端点与品牌隔离

Kiana 不内置任何上游服务域名，也不会回退到外部 Kiana 站点。Kiana 自建服务统一由
`KIANA_API_BASE_URL` 配置：

| 功能 | 未配置时的行为 |
|---|---|
| 远端模型目录刷新 | 只使用内置、本地发现与已缓存模型 |
| 最新版本检查 | 跳过检查 |
| 安装遥测 | 跳过上报 |
| MCP `cimd` OAuth 元数据 | 明确报错并提示改用 `dcr` 或配置端点 |
| `/share` 查看器链接 | 仍可创建 gist，但提示查看器 URL 未配置 |
| 托管更新 | 要求 `KIANA_INSTALLER_API_BASE` 或 `KIANA_API_BASE_URL` |

示例：

```bash
export KIANA_API_BASE_URL=https://your-kiana-service.example
```

派生端点：

- 模型目录：`$KIANA_API_BASE_URL/api/models/...`
- 版本检查：`$KIANA_API_BASE_URL/api/latest-version`
- 安装遥测：`$KIANA_API_BASE_URL/api/report-install`
- MCP CIMD：`$KIANA_API_BASE_URL/oauth/...`
- 分享查看器：`$KIANA_API_BASE_URL/session/`
- 托管安装器：`$KIANA_API_BASE_URL/api/installer/releases`（或 `KIANA_INSTALLER_API_BASE`）

完全离线运行：

```bash
KIANA_OFFLINE=1 ./target/release/kiana
```

Radius 网关可通过 `KIANA_RADIUS_GATEWAY` 覆盖；未登录 Radius 时不会发起请求。

## 测试

TUI 的颜色快照使用 24 位真彩色。在 CI 或无终端环境中运行时，显式设置 `COLORTERM=truecolor`。全量测试还需要先构建供集成测试启动的环境守护进程。

```bash
cargo build -p kiana-env
COLORTERM=truecolor cargo test --workspace
```

三语言 SDK 的源码测试和真实二进制验收命令见 [SDK CI 的 `sdk-real-binary` 任务](.github/workflows/gate-check.yml)。本地运行真实二进制测试：

```bash
cargo build --locked -p kiana-coding-agent --bin kiana
export KIANA_BIN="$PWD/target/debug/kiana"
cargo test --locked -p kiana-coding-agent --test sdk_real_binary_e2e
npm --prefix sdks/typescript ci
npm --prefix sdks/typescript run build
npm --prefix sdks/typescript test
python3 -m unittest discover -s sdks/python/tests -v
```

若通过 Cargo 配置将构建产物放在自定义目录，请将 `KIANA_ENV_DAEMON` 和 `KIANA_BIN` 分别设为该目录下 `debug/kiana-env` 与 `debug/kiana` 的绝对路径。

## License & Acknowledgements

MIT. See [LICENSE](LICENSE) and [NOTICE](NOTICE) for third-party attributions (including Pi/oh-my-pi, OpenCode UI foundation, Monaco Editor, `@pierre/diffs`, `ghostty-web`, OpenAI Codex CLI, Orca, and [billion-context](https://github.com/ranxianglei/billion-context) design references). `reference_project/` contains third-party reference checkouts that are not part of the shipped product and remain under their own licenses.
