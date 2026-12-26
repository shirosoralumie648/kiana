# Kiana for VS Code

在 VS Code 中通过集成终端启动 Kiana Agent，或让 Work 的个人项目经理协调任务。扩展提供命令入口，不包含 Kiana CLI 或模型。

## 使用要求

- 在工作区所在主机安装并配置 Kiana CLI 和模型渠道。
- 个人工作台使用 Kiana 原生终端。按 `F7` 组队，`F4` 运行流程，`F2` 跟进任务，输入 `/web` 同时打开本机网页。
- 在 Agent 按 `Ctrl+P` 搜索命令，用 `@` 和 `Tab` 插入项目路径，按 `Ctrl+O` 展开工具输出。在 Work 按 `Ctrl+G` 跟进待办，按 `F8` 查看帮助。
- 在受信任的本地工作区或远程工作区中使用。扩展需要 VS Code 1.85 或更新版本。

## 安装与命令

从 [GitHub 最新发布页](https://github.com/shirosoralumie648/kiana/releases/latest)下载 `kiana-vscode-<版本>.vsix`（文件名里不带 `v`），再通过扩展视图的「从 VSIX 安装」安装。VSIX 不含 CLI：必须先在运行扩展的主机上单独安装并配置 `kiana`。不会下载压缩包或分不清 CLI、Kiana IDE 与扩展时，先看[下载与安装引导页](../docs/download.html)（链接处提醒：这是需先保存到本地双击打开的离线 HTML，在 GitHub 网页点链接只看得到源码。仓库未开 GitHub Pages，Raw 地址 `https://raw.githubusercontent.com/shirosoralumie648/kiana/dev/docs/download.html` 也返回 `text/plain` 且带 `nosniff` 头、只显示源码；请在 Raw 页按 `Ctrl+S`（macOS `Cmd+S`）另存为 `kiana-download.html` 后本地双击，或用仓库主页 `Code → Download ZIP` 下载解压后打开）。

在命令面板中运行 **Kiana: 打开 Agent**，或运行 **Kiana: 打开 Work（个人 PM）**。Explorer 的「更多操作」菜单也提供这两个命令。个人工作台在受信任的空窗口中也能启动。Agent 和项目 Work 需要打开项目目录。命令面板里的 **Kiana: 打开项目 Work** 可恢复单个项目会话。

安装、设置、远程主机和兼容客户端的详细说明见[VS Code 与 IDE 使用文档](https://github.com/shirosoralumie648/kiana/blob/v0.1.0/docs/wiki/user/ide.md)。
