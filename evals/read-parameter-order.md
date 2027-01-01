# read 参数属性顺序离线对照（#375）

同样要读第 21 到 40 行，只把 `read` 声明的 `properties` 键顺序倒过来，会不会读错？本目录的
`read_parameter_order.py` 做离线确定性回放；真实模型配对试验需要本机 loopback 模型服务，
本次没有运行。

## 离线结果（2027-01-01 本地运行）

固定 `crates/kiana-tools/tests/fixtures/tool-definitions.golden.json` 里的 `read` 声明文案，
只把 `properties` 键序从 `path, offset, limit, previewVersion, byteStart, byteEnd, pages, pdfImage` 倒成
`pdfImage, pages, byteEnd, byteStart, previewVersion, limit, offset, path`。两份声明的字段类型、说明、默认值和 `required`
完全一致；说明串错或增加必填的变体会被“只差键序”检查拒绝。

用 56 行合成文件（`line 01` 到 `line 56`）回放六个范围：`1-1`、`1-20`、`11-30`、`21-40`、
`37-56`、`41-56`。每个范围各试 `path, offset, limit` 和 `path, limit, offset` 两种具名参数
顺序，共 12 对：

- 两份声明送进参数校验和读取回放，校验结果、错误信息和逐行输出全部相同。
- 漏传 `path` 时，两份声明都拒绝，错误信息一致。
- 两份声明都允许省略 `pdfImage` 或传入布尔值。类型测试确认两边都拒绝字符串、数字、空值、数组和对象。
- 反证：`offset=21, limit=20` 读第 21 到 40 行；互换为 `offset=20, limit=21` 后，两份声明
  都能读，但多读第 20 行（21 行对 20 行），说明比较能发现 offset/limit 语义差异。

Rust 侧在同一份固定声明上补了离线回归测试
（`crates/kiana-tools/tests/read_text.rs::property_order_does_not_change_read_validation_or_lines`），
走真实的 `validate_tool_arguments` 和 `read` 工具执行，覆盖同一组六个范围 × 两种参数顺序、
漏传 `path` 拒绝和 offset/limit 互换多读一行。本机不跑 Rust 编译和测试，这组 Rust 测试由
PR CI 执行。

## 请求转换检查

Rust 测试检查本地请求转换后还能不能看出两种属性顺序：

| 转换路径 | 位置 | 本地转换结果 |
|---|---|---|
| Responses | `crates/kiana-ai/tests/openai_responses_compat.rs` | strict 关/开都保留属性键序，两种声明可区分 |
| Google JSON（`parametersJsonSchema`） | `crates/kiana-ai/tests/google_shared_convert_tools.rs` | 保留属性键序，两种声明可区分 |
| Google OpenAPI（`parameters`） | 同上 | 保留属性键序，两种声明可区分 |
| Mistral | `crates/kiana-ai/tests/mistral_tool_schema.rs` | 保留属性键序，两种声明可区分 |

这些测试只证明本地构造出的请求体没有把两种顺序归一化。真实服务端会不会重排属性、重排后
是否影响模型选择，离线测试看不出来；因此顺序对模型行为的影响仍以真实模型对照为准。若以后
某条本地转换开始归一化键序，该组就无法再判断顺序影响，测试会直接失败。

## 真实模型配对试验

`read_parameter_order.py --model` 已准备好配对流程，但本次没有运行，也不提供模型结果：

- 三组：原声明、倒序声明、原声明重复组（测自然波动）。
- 六个范围 × 三组 × 两遍；两遍按相反顺序轮换三组，每个请求只带一份声明，互不共享会话。
- 固定温度 0、seed 375、最多 64 个输出 token；记录正确、合法但读错范围（如 offset/limit
  互换多读一行）、被拒绝、输出非法、失败请求和 token 数。
- 汇总拒绝缺项或重复的配对；真实模型版本、采样和预算需要按实际环境固定后记录。

复现离线部分：

```bash
python3 -B evals/tools/read_parameter_order.py /tmp/kiana-read-order-offline.json
python3 -B -m unittest discover -s evals/tools -p 'test_read_parameter_order.py'
```

有本机 loopback 模型服务时再跑配对试验（输出文件须为新路径）：

```bash
KIANA_EVAL_PORT=14962 KIANA_EVAL_MODEL=<模型别名> \
  python3 -B evals/tools/read_parameter_order.py /tmp/kiana-read-order-model.json --model
```

没试：真实模型对照（本机没有可用的 loopback 模型服务）；本地没有编译或运行 Rust 测试。
