# 模型目录的来源、签名与校验

要给本机添加模型、改上下文上限或使用自己的渠道，先看[模型和提供商](../user/models-and-providers.md)。本页给维护内置快照、构建发行包以及排查目录差异的开发者使用。

## 从哪里查

| 要确认的问题 | 负责的实现 | 核对方法 |
| --- | --- | --- |
| 发行包带了什么数据 | [构建脚本](../../../crates/kiana-ai/build.rs) 和 [清单](../../../crates/kiana-ai/data/.manifest.json) | 先确认构建环境的 `KIANA_MODEL_DATA_DIR`，再查对应目录中的 `files`、`schemaVersion` 和 `generatedAt` |
| 内置查询为什么返回空 | [静态目录](../../../crates/kiana-ai/src/providers/catalog.rs) | 分清对话、图片和分类三种表，分别检查渠道键和模型 ID。已知渠道也可能有空表 |
| 为什么缺省选中这个型号 | [选取顺序](../../../crates/kiana-config/src/models/resolver/selection.rs)和[离线偏好](../../../crates/kiana-config/data/offline-model-preferences.json) | 先查用户指定的模型、范围和已保存偏好，再查账号列表。离线偏好只给已有模型排序，不能授予调用权限 |
| 运行中为何与快照不同 | [用户配置](../../../crates/kiana-config/src/models/config_file/) 和 [目录合成](../../../crates/kiana-config/src/models/composer/) | 逐项对比内置数据、发现结果、`models.json` 以及 `models.d/`，再核对最终选中的渠道和模型 |
| 为何仍然看到旧数据 | [模型调用流程](../05-agent-model-and-tools.md) | 区分二进制内嵌快照、动态目录缓存和当前会话选择。快照时间只说明打包来源，遥测开关不负责刷新目录 |

## 数据进入程序的过程

1. 参考实现曾用 `packages/ai` 的 `hydrate-model-data` 生成快照。本仓库随代码保存[渠道 JSON](../../../crates/kiana-ai/data/) 和隐藏清单，常规 Rust 构建直接使用本地副本。非空的 `KIANA_MODEL_DATA_DIR` 会替换整个输入目录。建议用绝对路径，路径无效时构建报错。
2. 每个文件按 API 分组，组内用 `类型:模型 ID` 作键。构建脚本比对 `MODEL_DATA_SCHEMA_VERSION`、`PROVIDER_ORDER` 要求的文件集合、清单与磁盘文件，再逐个校验 SHA-256。原始字节不匹配时还会尝试把 CRLF 还原成 LF。
3. 构建脚本校验模型字段和键的唯一性。`structureHash` 对“渠道 → 模型键 → API”这两层映射按码元顺序排序，序列化为紧凑 JSON 后计算 SHA-256。价格变化会影响文件散列，把模型移到另一组还会影响结构散列。
4. 三张表按 `PROVIDER_ORDER` 输出到 `OUT_DIR/model_catalog.json`。清单采用文件名排序，直接遍历会改变可见顺序。`providers::catalog` 通过 `include_str!` 嵌入产物，首次访问时解析。`generatedAt` 无法解析时，目录时间可以为空。

## 每周如何更新

[更新任务](../../../.github/workflows/catalog-update.yml) 在默认分支每周二 06:19 UTC 运行。管理员需开启 GitHub Actions 创建 PR 的权限。可手动触发，已有待审的 `catalog/weekly-` 分支 PR 时会跳过。PR 从 `dev` 拉出并合回 `dev`，等 `master` 更新后才会发布。任务只向审阅分支提交分片、清单、来源记录和跨语言样例。审阅应关注新增模型能否用于交互、价格单位、计费分层和输出上限。任务使用仓库令牌创建 PR，提交前在同一个任务内执行校验，避免依赖自动触发的第二轮 CI。

- [models.dev](https://models.dev/api.json) 和 [OpenRouter](https://openrouter.ai/docs/api-reference/models/get-models) 提供公开数据。OpenRouter 的每 token 美元价格换算为每百万 token 美元，路由的价格和上限只更新该路由。批处理、策略分类、非纯文本输出或按次另收费的路由不会自动加入普通聊天。已有非零费率不会仅凭公开列表的零值归零。
- 可选的 `CATALOG_SOURCE_GOOGLE_KEY`、`CATALOG_SOURCE_ANTHROPIC_KEY`、`CATALOG_SOURCE_OPENAI_KEY` 分别启用[Google](https://ai.google.dev/api/models)、[Anthropic](https://platform.claude.com/docs/en/api/models/list) 和 [OpenAI](https://developers.openai.com/api/reference/resources/models/methods/list) 官方列表。只采纳实际声明的字段，官方优先。仅返回 ID 的接口可以核实新增候选，无法证明上限或价格。单个账号缺少某型号不会导致全局删行。
- 首次变更生成 `crates/kiana-ai/catalog-sources.json`。每个字段保存来源与最后一次值或来源变化的毫秒时间，未迁移字段沿用原快照时间。较低优先级的数据不能覆盖已确认的官方字段。无变化时不会推进版本。新增行仅能复用仓库允许的固定接口与唯一已有服务地址。
- [JS 校验程序](../../../scripts/catalog_refresh/reference.mjs) 独立执行 `Date.parse`、键枚举和 `JSON.stringify`。它保留渠道顺序和样例集合，移除旧模型时会报错，需人工处理。`snapshotHash` 绑定可公开的元数据投影。

在临时工作区试更新。`update` 会改文件，省略 `--inputs` 时读取真实来源。以下夹具只用于测试，不应提交生成的目录。

```sh
python3 -B scripts/catalog_refresh/tool.py update --inputs scripts/catalog_refresh/fixtures
node scripts/catalog_refresh/reference.mjs --write
python3 -B scripts/catalog_refresh/tool.py verify
node scripts/catalog_refresh/reference.mjs
python3 -B scripts/catalog_refresh/test_catalog.py
cargo test --locked -p kiana-ai --test catalog --test build_script
cargo test --locked -p kiana-config --lib public_catalog
```

## 从审阅到客户端

1. 按[云端部署说明](../../../cloud/README.md#发布模型目录)配置独立的 `CATALOG` 桶、签名私钥和客户端公钥。公开元数据、备份和托管模型授权分开管理。只有默认分支的已合并数据或人工触发能进入[发布任务](../../../.github/workflows/catalog-publish.yml)。密钥和存储都没配时，它只检查、不上传，并写明没有发布。配齐后先校验公钥是 64 位小写十六进制且与私钥匹配，不通过时在签名前失败，报错只给出变量名和当前长度，不打印变量内容。发布成功后步骤摘要记录 manifest 地址和目录版本号。
2. [打包器](../../../scripts/catalog_refresh/publish.py) 校验签名密钥与发行公钥匹配，用 Ed25519 签署 `payload` 的原始 UTF-8 字节。清单包含用途、格式版本、数据版本、字节数、SHA-256 和兼容分片的摘要。先上传按内容寻址的对象，最后按旧清单 ETag 有条件地更新 `catalog/v1/manifest.json`。中途失败仍可使用上一版。回退需要以更高版本重新审阅和发布。
3. Worker 的 `GET /api/models/catalog/manifest.json` 支持 ETag。`GET /api/models/catalog/<sha256>.json` 只返回摘要匹配的对象。元数据中没有凭据、请求头、上游地址或可执行配置。旧版的 `/api/models/providers/{provider}` 读取兼容分片，保持内置的地址和协议约束。更新数据无需重部署 Worker。云端托管模型目录（`MODEL_CATALOG`，经 `GET /api/models/providers/kiana` 公开）的 `cost` 除 `input`、`output`、`cacheRead`、`cacheWrite` 外还支持 `cacheWrite5m`、`cacheWrite1h` 两档缓存写单价；签名公开目录与客户端 `ModelCost` 仍只有 `input`、`output`、`cacheRead`、`cacheWrite` 四项，刷新脚本重建 `cost` 时不保留这两档字段。
4. [客户端](../../../crates/kiana-config/src/models/public_catalog/mod.rs) 用发行包公钥验签，再核对版本、大小、散列和字段类型。只有更新的版本可改变数据。同版本只能复用相同清单，或确认与发行包 `snapshotHash` 完全相同的副本以显示来源。初次断网时保留内置资料，已有缓存时重新验签后复用。缓存文件名包含公钥指纹，写入时持锁复核磁盘版本，避免并发覆盖。
5. 发行构建从已审阅的代码版本嵌入快照。配置公钥后，`tool.py release` 对比线上签名清单、时间和本地投影摘要，发布分支落后时停止打包。先合入对应的已审阅更新再重试，避免下载未经审阅的内容写入发行包。

## 更新与验收

- 更新快照时一起提交配套清单和所有发生变化的分片。只改一个 JSON 的模型价格会导致文件校验失败。增加渠道还要核对构建顺序、渠道工厂注册和目录测试。
- 从仓库根目录运行 `cargo check --locked -p kiana-ai`，再运行 `cargo test --locked -p kiana-ai --lib providers::catalog`。同时核对未知渠道、空表、三类模型的查询结果与枚举顺序。
- `kiana-config/data/offline-model-preferences.json` 随程序打包，与渠道分片独立。运行 `cargo test --locked -p kiana-config --tests -- model_resolver::` 可检查回退顺序和内置型号的一致性。日常添加、调整模型只需改本机配置或刷新账号目录。
- 若只是验证另一份快照，构建前设置 `KIANA_MODEL_DATA_DIR`。切回内置快照后清除该变量并重新构建。已启动的二进制不会重新读取这批文件。
