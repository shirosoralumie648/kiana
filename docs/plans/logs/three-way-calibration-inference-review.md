# 原生推理档位独立复核

冻结快照 2026-12-09T08:24:28.980093+00:00，范围 `calibration_high`，计划 96 格。可查原始请求的终态为 96 个，档位复核通过 93 个。生成请求 3328 个，token 计数 HTTP 请求 3 个，其他端点 0 个。

下表列出调用计数端点的试次。生成档位、网关结束状态和返回模型逐请求核对。独立交付列另要求原始验收可验证且原判的唯一障碍可追溯到计数端点。冻结主结果继续作为主口径。

| 题 / 产品 / 模型 | 主结果 | 生成 / 计数 | 推理档位 | 独立交付 |
|---|---|---:|---|---|
| instance_internetarchive__openlibrary-1351c59fd43689753de1fca32c78d539a116ffc1-v29f82c9cf21d57b242f8d8b0e541525d259e2d63 / claude-code / workbuddy/glm-5.3-flash（r1，single） | unverified | 67 / 2 | verified | passed |
| pydantic__pydantic_v2.7.0_v2.7.1 / claude-code / workbuddy/glm-5.3-flash（r1，project） | timeout | 149 / 1 | verified | — |

| 产品 | 终态 / 已见请求试次 | 生成用量完整 / 生成请求 | 计数请求 | 上游完成后断开 / 传输未确认 | 生成网关价下界 / 完整（美元） |
|---|---:|---:|---:|---:|---:|
| kiana | 32 / 32 | 946 / 947 | 0 | 0 / 1 | 7.37243 / — |
| codex | 32 / 32 | 1328 / 1329 | 0 | 80 / 1 | 5.69696 / — |
| claude-code | 32 / 32 | 1052 / 1052 | 3 | 0 / 0 | 3.50577 / 3.50577 |

机器可读文件逐格保存原始 HTTP、生成、计数三种口径的逻辑 token 和网关价估价下界、完整值与缺测状态。连接关闭时，只有上游已经返回正确模型、成功结束标记和完整用量，才确认生成档位。客户端是否接收完整响应仍以其原生交付回执判断。计数服务缺少账单或 usage 时，金额和用量保持未知。

[逐格结构证据与计量](/data/kiana-evals/reports/calibration-inference-review.json) · [原始快照](/data/kiana-evals/reports/calibration-96-live.json)
