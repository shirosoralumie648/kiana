# `@kiana/sdk`（TypeScript）

Kiana 的零运行时依赖 TypeScript SDK，通过本地 `kiana` CLI 的 `stream-json` 协议驱动 Agent 会话。

- npm 包名：`@kiana/sdk`
- 运行要求：Node.js 22+，以及可运行并已配置模型凭据的 `kiana` CLI
- 运行时依赖：无

v0.1.0 从源码安装。在 Kiana 的 `sdks/typescript` 目录运行 `npm ci` 和 `npm pack`，再到调用方项目中运行 `npm install /path/to/kiana-sdk-0.1.0.tgz`。打包时会生成 JavaScript 和类型声明。

快速开始、权限处理、会话和流式事件、结构化与多模态输入、宿主工具及 CI 错误码，请阅读[三语言 SDK 使用指南](https://github.com/shirosoralumie648/kiana/blob/v0.1.0/docs/wiki/user/headless.md#typescript-sdk)。
