# Kiana

**Kiana 是一个用 Rust 编写的编程助手和个人工作台。** 在项目目录里用 Agent 读代码、改文件、跑测试。要跟进几件事，打开 Work，把目标交给个人 PM，随时查看负责人、证据和待确认事项。

[下载 v0.1.0](https://github.com/shirosoralumie648/kiana/releases/tag/v0.1.0) · [安装与校验](docs/wiki/user/getting-started.md) · [配置模型](docs/wiki/user/models-and-providers.md) · [VS Code](docs/wiki/user/ide.md) · [项目 Wiki](docs/wiki/00-README.md)

## 第一次运行

在 Linux 或 macOS 上可以直接运行发布页的安装脚本。希望先核对来源时，请按[构建证明与摘要校验](docs/wiki/user/getting-started.md#核对发布来源)下载并检查脚本。

```sh
curl -fsSL https://github.com/shirosoralumie648/kiana/releases/latest/download/install.sh | bash
```

开发分支的安装器会询问是否将命令加入 Bash、Zsh 或 Fish 的 `PATH`。同意后新开终端即可使用。已发布的 v0.1.0 仍使用旧版整包安装器，可先执行 `export PATH="$HOME/.kiana/bin:$PATH"`。新版的可选客户端可在安装命令末尾使用 `bash -s -- --with-codex`。Windows 和无人值守安装见[安装步骤](docs/wiki/user/getting-started.md#使用安装脚本)。

```sh
kiana --version
kiana --list-models
```

| 从哪里开始 | 试一次 |
| --- | --- |
| [在当前项目使用 Agent](docs/wiki/user/interactive-mode.md) · `kiana --app agent` | 输入 `@` 选择文件。先问“这个模块的入口在哪，哪些测试覆盖它？”运行中按 Enter 补充要求，按 Tab 把下一条放入队列。 |
| [打开个人工作台](docs/wiki/user/work-teams.md) · `kiana work` | 交代目标和验收条件。按 F7 规划团队，F4 查看流程，F2 跟进任务。输入 `/web` 打开本机网页。 |
| [安装 Kiana IDE](docs/wiki/user/kiana-ide.md) · `kiana-ide .` | 在 Linux x86-64 编辑器里使用 Agent、Work 和终端审批，逐块检查模型改动。 |
| [在项目里接单和验收](docs/wiki/user/agent-and-work.md) · `kiana --app work` | 在项目目录打开项目 PM 会话，检查派工和本地执行证据。 |

两个终端都支持鼠标。点击命令、标签或列表项，滚轮滚动指针所在区域。按 `Ctrl+\` 可切换回终端原生选字。没有模型凭据也可以[用临时档案体验 Work](docs/wiki/user/personal-desk-web.md#先用临时档案体验)。

| Agent | Work |
| --- | --- |
| [![Agent 会话](docs/wiki/user/assets/agent-tui-chat.png)](docs/wiki/user/interactive-mode.md) | [![Work 个人工作台](docs/wiki/user/assets/work-tui-home.png)](docs/wiki/user/work-teams.md) |

截图来自演示环境。实际模型、项目与权限取决于本机配置。

## 开发与维护

工作区包含 29 个 crate。先读[维护者入门](docs/wiki/maintainer/onboarding.md)和[架构导览](docs/wiki/03-architecture.md)，再按[验证矩阵](docs/wiki/12-validation.md)选择测试。构建发行版请查看[发布流程](docs/wiki/13-release-and-compatibility.md)，升级前查看[变更记录](CHANGELOG.md)。

Kiana 使用 [MIT 许可证](LICENSE)。第三方组件见 [NOTICE](NOTICE)，安全问题请按[披露流程](SECURITY.md)报告。
