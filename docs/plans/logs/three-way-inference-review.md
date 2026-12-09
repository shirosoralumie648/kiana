# 原生推理档位独立复核

冻结快照 2026-12-09T08:24:55.542749+00:00，范围 `formal`，计划 900 格。可查原始请求的终态为 705 个，档位复核通过 690 个。生成请求 26011 个，token 计数 HTTP 请求 36 个，其他端点 0 个。

下表列出调用计数端点的试次。生成档位、网关结束状态和返回模型逐请求核对。独立交付列另要求原始验收可验证且原判的唯一障碍可追溯到计数端点。冻结主结果继续作为主口径。

| 题 / 产品 / 模型 | 主结果 | 生成 / 计数 | 推理档位 | 独立交付 |
|---|---|---:|---|---|
| instance_NodeBB__NodeBB-8168c6c40707478f71b8af60300830fe554c778c-vf2cf3cbd463b7ad942381f1c6d077626485a1e9e / claude-code / workbuddy/deepseek-v4.1-flash（r1，single） | unverified | 34 / 1 | verified | passed |
| instance_element-hq__element-web-1077729a19c0ce902e713cf6fab42c91fb7907f1-vnan / claude-code / workbuddy/deepseek-v4.1-flash（r1，single） | unverified | 48 / 1 | verified | passed |
| instance_element-hq__element-web-7c63d52500e145d6fff6de41dd717f61ab88d02f-vnan / claude-code / workbuddy/deepseek-v4.1-flash（r1，single） | unverified | 74 / 1 | verified | passed |
| instance_element-hq__element-web-494d9de6f0a94ffb491e74744d2735bce02dc0ab-vnan / claude-code / workbuddy/deepseek-v4.1-flash（r1，single） | unverified | 25 / 1 | verified | passed |
| instance_element-hq__element-web-494d9de6f0a94ffb491e74744d2735bce02dc0ab-vnan / claude-code / workbuddy/glm-5.3-flash（r1，single） | unverified | 37 / 1 | verified | passed |
| instance_flipt-io__flipt-2ce8a0331e8a8f63f2c1b555db8277ffe5aa2e63 / claude-code / workbuddy/deepseek-v4.1-flash（r1，single） | unverified | 37 / 1 | verified | passed |
| instance_flipt-io__flipt-f1bc91a1b999656dbdb2495ccb57bf2105b84920 / claude-code / workbuddy/deepseek-v4.1-flash（r1，single） | unverified | 33 / 1 | verified | passed |
| instance_flipt-io__flipt-967855b429f749c28c112b8cb1b15bc79157f973 / claude-code / workbuddy/deepseek-v4.1-flash（r1，single） | unverified | 47 / 2 | verified | passed |
| instance_flipt-io__flipt-967855b429f749c28c112b8cb1b15bc79157f973 / claude-code / workbuddy/glm-5.3-flash（r1，single） | unverified | 211 / 2 | verified | — |
| tinydb / claude-code / workbuddy/glm-5.3-flash（r1，project） | unverified | 46 / 1 | verified | passed |
| tinydb / claude-code / workbuddy/glm-5.3-flash（r2，project） | unverified | 86 / 1 | unverified | — |
| tinydb / claude-code / workbuddy/deepseek-v4.1-flash（r1，project） | unverified | 24 / 1 | verified | passed |
| tinydb / claude-code / workbuddy/deepseek-v4.1-flash（r2，project） | unverified | 51 / 1 | verified | passed |
| tinydb / claude-code / workbuddy/deepseek-v4.1-flash（r3，project） | unverified | 31 / 1 | verified | passed |
| diskcache / claude-code / workbuddy/glm-5.3-flash（r1，project） | unverified | 127 / 1 | verified | failed |
| diskcache / claude-code / workbuddy/glm-5.3-flash（r3，project） | unverified | 178 / 1 | verified | failed |
| diskcache / claude-code / workbuddy/deepseek-v4.1-flash（r3，project） | unverified | 37 / 1 | verified | passed |
| click / claude-code / workbuddy/glm-5.3-flash（r3，project） | unverified | 69 / 2 | verified | passed |
| iterative__dvc_3.12.0_3.13.0 / claude-code / workbuddy/deepseek-v4.1-flash（r2，project） | failed | 125 / 1 | verified | — |
| dask__dask_2023.6.0_2023.6.1 / claude-code / workbuddy/deepseek-v4.1-flash（r1，project） | failed | 254 / 1 | verified | — |
| dask__dask_2023.6.0_2023.6.1 / claude-code / workbuddy/deepseek-v4.1-flash（r3，project） | failed | 255 / 2 | verified | — |
| dask__dask_2023.6.0_2023.6.1 / claude-code / workbuddy/glm-5.3-flash（r3，project） | timeout | 508 / 11 | unverified | — |

| 产品 | 终态 / 已见请求试次 | 生成用量完整 / 生成请求 | 计数请求 | 上游完成后断开 / 传输未确认 | 生成网关价下界 / 完整（美元） |
|---|---:|---:|---:|---:|---:|
| kiana | 237 / 234 | 6945 / 6946 | 0 | 0 / 0 | 50.93060 / — |
| codex | 237 / 236 | 9338 / 9349 | 0 | 578 / 8 | 36.01473 / — |
| claude-code | 237 / 235 | 9708 / 9716 | 36 | 1 / 7 | 33.98146 / — |

机器可读文件逐格保存原始 HTTP、生成、计数三种口径的逻辑 token 和网关价估价下界、完整值与缺测状态。连接关闭时，只有上游已经返回正确模型、成功结束标记和完整用量，才确认生成档位。客户端是否接收完整响应仍以其原生交付回执判断。计数服务缺少账单或 usage 时，金额和用量保持未知。

[逐格结构证据与计量](/data/kiana-evals/reports/formal-inference-review.json) · [原始快照](/data/kiana-evals/reports/formal-900-live.json)
