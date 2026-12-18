# 内置模型目录的来源与校验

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

## 更新与验收

- 更新快照时一起提交配套清单和所有发生变化的分片。只改一个 JSON 的模型价格会导致文件校验失败。增加渠道还要核对构建顺序、渠道工厂注册和目录测试。
- 从仓库根目录运行 `cargo check --locked -p kiana-ai`，再运行 `cargo test --locked -p kiana-ai --lib providers::catalog`。同时核对未知渠道、空表、三类模型的查询结果与枚举顺序。
- `kiana-config/data/offline-model-preferences.json` 随程序打包，与渠道分片独立。运行 `cargo test --locked -p kiana-config --test model_resolver` 可检查回退顺序和内置型号的一致性。日常添加、调整模型只需改本机配置或刷新账号目录。
- 若只是验证另一份快照，构建前设置 `KIANA_MODEL_DATA_DIR`。切回内置快照后清除该变量并重新构建。已启动的二进制不会重新读取这批文件。
