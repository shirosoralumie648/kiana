# 为脚本和编辑器签发 API 密钥

登录账号控制台，从「设置 → API 密钥」进入。每个集成单独创建一个密钥。创建、轮换、停用和删除需要最近十分钟内完成过登录。设置名称和到期时间，最长 366 天。可按当前目录里的模型 ID 限定可用模型，也可填写每天的请求上限。留空允许全部托管模型或沿用账号上限。每个账号最多保留 100 条密钥，已过期或停用的条目可以删除。

创建或轮换成功后完整密钥只在当前页出现一次。复制到密钥管理器后关闭弹窗。切换到后台、离开网页或两分钟后将清空展示。服务端只保存摘要和短前缀。泄漏扫描器可匹配 `kiana_sk_v1_[A-Za-z0-9_-]{43}`。若泄漏，请立即停用，并去「账号与安全」查看操作记录。

默认权限只包含四条推理路径。勾选「允许只读账号用量和额度」可额外读取 `GET /api/usage` 和 `GET /api/usage/quota`。密钥无权读取逐条请求日志、管理设备、访问备份、使用管家、审批或接入中继。脚本不需要登录 Cookie 或设备凭据。

新建密钥默认不允许联网搜索。勾选「允许联网搜索」后，该密钥才能在支持搜索的模型上使用模型自带的搜索工具，搜索次数和费用计入账号用量与额度。轮换会沿用这一权限。账号设置里的联网搜索开关和运营者按模型的开关同样需要打开；任一处关闭时带搜索的请求会被拒绝并返回明确原因。

## Python 客户端

由运行环境注入 `KIANA_API_KEY` 与账号服务的 HTTPS 根地址 `KIANA_ORIGIN`。下例中各模型变量填写「模型」页上对应协议的 ID。不要把密钥放在地址栏或命令行参数中。

```python
import os
from openai import OpenAI
from anthropic import Anthropic
from google import genai
from google.genai import types

key = os.environ["KIANA_API_KEY"]
origin = os.environ["KIANA_ORIGIN"].rstrip("/")
turn = [{"role": "user", "content": "你好"}]
with OpenAI(api_key=key, base_url=origin + "/v1") as client:
    print(client.chat.completions.create(
        model=os.environ["CHAT_MODEL"], messages=turn).choices[0].message.content)
    print(client.responses.create(
        model=os.environ["RESPONSES_MODEL"], input="你好").output_text)
with Anthropic(api_key=key, base_url=origin) as client:
    print(client.messages.create(
        model=os.environ["MESSAGES_MODEL"], messages=turn, max_tokens=128).content[0].text)
with genai.Client(api_key=key, http_options=types.HttpOptions(
        base_url=origin, api_version="v1beta")) as client:
    print(client.models.generate_content(
        model=os.environ["GEMINI_MODEL"], contents="你好").text)
```

示例分别使用 [OpenAI Python](https://github.com/openai/openai-python)、[Anthropic Python](https://github.com/anthropics/anthropic-sdk-python) 和 [Google Gen AI Python](https://github.com/googleapis/python-genai)。本地回归在 `cloud/test/hosted_sdk_clients.py`，对应版本记录在同目录的 `hosted_sdk_requirements.txt`。客户端连接真实的本地 Worker，登录和上游模型使用测试服务。

## 额度和轮换

请求准入同时检查密钥权限、密钥日上限、账号日上限和已配置的额度窗口。单个密钥达到上限返回 HTTP 429 和 `api_key_limit`，其他密钥仍可使用账号剩余额度。日、月统计按 UTC 统计已受理的请求，包含已受理后发生的错误。点击「请求记录」按公开编号筛选，记录保留 31 天。

轮换会创建一把独立计数的新密钥，沿用权限与每日上限。可设置 0 到 168 小时的并存期。旧密钥在原到期时间或并存期末尾失效，以较早者为准。新密钥无法找回，临时丢失时可以停用后重建。停用和删除立即阻止后续请求。已获准的流和普通请求可按原规则完成，仍计入用量。
