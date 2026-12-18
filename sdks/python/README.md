# `kiana-sdk`（Python）

Kiana 的纯标准库 Python SDK，通过本地 `kiana` CLI 的 `stream-json` 协议驱动 Agent 会话。

- 发行包名：`kiana-sdk`
- 运行要求：Python 3.10+，以及可运行并已配置模型凭据的 `kiana` CLI
- 运行时依赖：无第三方依赖

v0.1.0 从源码安装。激活项目的虚拟环境，在 Kiana 仓库根目录运行 `python -m pip install ./sdks/python`。在 Python 中使用 `from kiana_sdk import KianaClient`。

快速开始、权限处理、会话和流式事件、结构化与多模态输入、宿主工具及 CI 错误码，请阅读[三语言 SDK 使用指南](https://github.com/shirosoralumie648/kiana/blob/v0.1.0/docs/wiki/user/headless.md#python-sdk)。
