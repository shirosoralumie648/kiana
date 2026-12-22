# 通知中心和邮件

| 页面字段 | 内容 |
| --- | --- |
| 页面范围 | 通知中心、浏览器推送、邮件设置和自托管接入 |
| 负责维护者 | `cloud/web/`、`cloud/src/service/notices/` |
| 最后核对 | 2026-12-23 |
| 权威性 | 通知类型和投递规则以账号服务及其迁移为准 |

在「设置 → 通知中心」查看需要处理、账单、安全、任务进展和产品公告。标记已读可同步到同一账号的其他浏览器。点击通知进入相关页面。安全与账单的站内提醒保持启用。其他类别可关闭站内提醒，也可分别打开邮件和已有的管家浏览器推送。推送只提示打开通知中心，内容在已登录页面读取。

邮箱可以有多个，单个账号最多十个。新增、重发和更改账单邮箱要求先通过近期 GitHub 登录。邮箱验证链接有效 30 分钟，绑定发起验证的账号，成功后只能用一次。未验证地址只可接收验证邮件。账单邮件优先选择明确指定的已验证地址。其他邮件选择最早验证的可用地址。退信和投诉会立即停发并清除账单地址标记，界面提示更换邮箱。同一账号移除后也不能重新启用已被停发的地址。

相同类别按每 15 分钟窗口合并。免打扰期间保留站内通知，外发推迟到该时段结束，按保存时浏览器的 UTC 偏移计算。待投递超过两天会过期。临时错误以 15、30、60、120 分钟间隔重试，永久错误、未配置通道或无可用接收地址会进入终态并留下最近投递记录。站内事件和投递记录保留 90 天。同一事件在此保留期内重复提交只记一次。

## 自托管配置

默认邮件关闭。配置 `KIANA_NOTICE_MAIL_URL` 为自管 HTTPS 适配器地址，并绑定至少 32 字符的 `KIANA_NOTICE_MAIL_TOKEN`。适配器接收 JSON 的 `to`、`subject`、`text`、`language` 和不透明的 `addressId`，以 Bearer 令牌鉴权。必须依据 `Idempotency-Key` 去重，如果已受理但响应丢失，重试应返回原始发送结果。普通邮件只用固定中英文纯文本模板与通知中心链接。验证邮件含一次性账号绑定凭据。通知风格依据控制台偏好语言，默认中文。

适配器在确认退信或投诉后，向 `POST /api/notices/mail-callback` 发送 `{"address_id":"…","kind":"bounce"}` 或 `{"address_id":"…","kind":"complaint"}`，使用独立的 `KIANA_NOTICE_CALLBACK_TOKEN` 作为 `X-Kiana-Notice-Token` 请求头。仅把投递时返回的地址 ID 用作回调标识。令牌不得放进 URL 或日志。

当前生产触发器直接接入设备配对、撤销、访问密钥变更与模型额度接近上限。账单、正式邀请、任务与公告生产方可用 `POST /api/notices/event` 发送 `{"account":"…","kind":"invitation","event":"unique-source-event-id"}`，鉴权请求头相同但使用独立的 `KIANA_NOTICE_EVENT_TOKEN`。允许的类型为 `invitation`、`billing_due`、`balance_low`、`task_progress`、`product_announcement`。服务端只保存经过摘要的源事件编号以及固定类别。此配置接口并不代替账单、邀请和产品公告的业务数据源。

## 本地验证

```sh
python3 -B cloud/test/notifications_sqlite_test.py
cd cloud
node --test test/notifications.test.mjs
```

本地 Worker 测试需要最近构建。它使用模拟发信适配器与虚构的 `example.invalid` 收件地址，验证未验证地址隔离、读状态隔离、重复事件合并、重试编号相同、英中模板、投诉停发和待投递过期。供应商交付与移动邮件客户端仍需在隔离测试环境实测。
