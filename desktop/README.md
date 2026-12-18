# Kiana for VS Code

在 VS Code 中通过集成终端启动 Kiana Agent，或让 Work 的个人项目经理协调任务。扩展提供命令入口，不包含 Kiana CLI 或模型。

## 使用要求

- 在工作区所在主机安装并配置 Kiana CLI 和模型渠道。
- 个人工作台使用 Kiana 原生终端。按 `F7` 组队，`F4` 运行流程，`F2` 跟进任务，输入 `/web` 同时打开本机网页。
- 在 Agent 按 `Ctrl+P` 搜索命令，用 `@` 和 `Tab` 插入项目路径，按 `Ctrl+O` 展开工具输出。在 Work 按 `Ctrl+G` 跟进待办，按 `F8` 查看帮助。
- 在受信任的本地工作区或远程工作区中使用。扩展需要 VS Code 1.85 或更新版本。

## 安装与命令

从 [GitHub 发布页](https://github.com/shirosoralumie648/kiana/releases/tag/v0.1.0)下载 `kiana-vscode-<版本>.vsix`，再通过扩展视图的「从 VSIX 安装」安装。

在命令面板中运行 **Kiana: 打开 Agent**，或运行 **Kiana: 打开 Work（个人 PM）**。Explorer 的「更多操作」菜单也提供这两个命令。个人工作台在受信任的空窗口中也能启动。Agent 和项目 Work 需要打开项目目录。命令面板里的 **Kiana: 打开项目 Work** 可恢复单个项目会话。

安装、设置、远程主机和兼容客户端的详细说明见[VS Code 与 IDE 使用文档](https://github.com/shirosoralumie648/kiana/blob/v0.1.0/docs/wiki/user/ide.md)。
