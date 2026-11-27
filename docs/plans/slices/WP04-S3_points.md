【落点与实现要点】
1. 依赖：crates/kiana-permissions/Cargo.toml 的 `[dependencies]` 按字母序加 `url = { workspace = true }`（workspace 已 pin `=2.5.8`，registry 已有 url-2.5.8、idna-1.1.0）。Cargo.lock 预期只多出 kiana-permissions → url 一条依赖边，不应出现新包或版本变化。ARCHITECTURE.md 附录 A 已有 url 一行，不改。
2. 新建 crates/kiana-permissions/src/domain.rs，lib.rs 加 `mod domain;`，并 `pub use domain::normalize_domain_host;`。
   签名：`pub fn normalize_domain_host(raw: &str) -> Result<String, DomainError>`。`DomainError` 是带 `message()` 的小枚举或结构体（中文 message），不得用 `String` 作错误。步骤依次是：
   a. 照抄 codex `normalize_network_rule_host` 的步骤 1-6：
      - trim，空串报错。
      - 含 `://`、`/`、`?`、`#` 时报错。
      - `[` 开头：`split_once(']')`，没有 `]` 报错；后缀只允许空或 `:数字`；host 取括号内部分。
      - 否则恰好一个 `:`，且两侧非空、端口全为 ASCII 数字时，剥离端口。
      - `trim_end_matches('.')`，trim，ASCII 小写，空串报错。
      - 含 `*` 或空白时报错。
      注释写明“校验与端口处理照抄 codex rule.rs:170-222”。
   b. Kiana 扩展（注释写明不是 codex 行为，codex 没有 IDNA）：
      - host 含 `:`（来自括号内或裸 IPv6）时，按 `std::net::Ipv6Addr` 解析，成功取 `addr.to_string()`，即不带括号的压缩形式，`[::1]`、`::1`、`0:0:0:0:0:0:0:1` 都得到 `::1`；失败报错。
      - 否则用 `url::Host::parse(&host)`：`Host::Domain(d)` 取 d（非 ASCII 经 IDNA 转为 punycode，ASCII 结果再小写一次）；`Host::Ipv4(a)` 取 `a.to_string()`；解析失败报错。
   c. IPv6 canonical 形式定死为不带括号的 `Ipv6Addr::to_string()`。规则侧和请求侧都走本函数，两边因此一致。
3. rule_parse.rs `parse_domain(host, tool)`：
   - 调用 `normalize_domain_host`，成功时构造 `PermissionRule::Domain { host: normalized, decision: self.decision, reason: None }`。
   - 失败时诊断 code 为 `invalid-domain`，message 用 DomainError 的说明：
     - 括号形态 `WebFetch(domain:..)`（tool = Some）走 `self.recover(Some(tool), ..., self.error_severity())`：Deny/Ask 得到 `Tool("web_fetch")` 和 `downgraded-to-tool-wide`，Allow 为 Dropped 加 Warning。
     - `domain:` 前缀形态（tool = None）：取舍改为也降级到 `Tool("web_fetch")`，即调用 `recover(Some("web_fetch"), ...)`，理由是前缀形态只服务于 web_fetch，与括号形态一致且更安全。Allow 仍为 Dropped。
     - 空 host 并入同一路径，保留原 message 也可以。
   - `PermissionRule::domain()` 构造函数保持 trim 加 ASCII 小写，不改签名，文档注释写明“不校验，文本和设置解析走 normalize_domain_host”。
4. policy.rs `rule_from_settings_value` 的 `"domain"` 分支：`host.as_str()?` 之后调用 `normalize_domain_host`，失败时返回 None。本切片不接诊断通道（S4 再把 None 转成诊断）。成功后用规范化 host 构造，并保留 reason。既有用例 `{"domain":"example.com",...}` 往返不变。
5. request.rs：
   - `PermissionRequest` 新增 `pub hosts: Vec<String>`，位置在 `read_paths` 后面。文档注释：本次调用要访问的规范化主机，来自 web_fetch 的 url/urls 或 shell 的 curl/wget；为空表示没有可识别主机。
   - `ActionKind::Network` 分支：只在 `tool_name == "web_fetch"` 时收集。
     - 取目标的顺序与 kiana-coding-agent 的 `fetch_urls_from_params` 一致：`urls` 为非空数组时只看 `urls`，跳过其中的非字符串元素，不报错；否则取 `url` 字符串。
     - 对每个 URL 调 `url::Url::parse(raw.trim())`，`host_str()` 再经 `normalize_domain_host`。`url::Url` 的 `host_str()` 对 IPv6 带括号，normalize 会去括号。解析或规范化失败的跳过。
     - web_search 等其他 Network 工具的 hosts 为空。
   - Execute 分支：`VirtualOperation::WebFetch { host, .. }` 中非空 host 经 `normalize_domain_host` 后加入 hosts，失败的跳过。shell.rs 的 `url_host` 不改（D8）。
   - 函数末尾 `hosts.sort(); hosts.dedup();`，Self 字面量补上 `hosts`。
   - Read/Write/Mcp/Other 的 hosts 为空。
6. policy.rs `matches` 的 `Self::Domain` 分支替换占位（删除“S3 替换”注释）：
   ```
   Self::Domain { host, decision, .. } => match decision {
       RuleDecision::Allow => request.action == ActionKind::Network
           && !allow_rule_blocked(request)
           && !request.hosts.is_empty()
           && request.hosts.iter().all(|h| h == host),
       RuleDecision::Ask | RuleDecision::Deny => match request.action {
           ActionKind::Network => request.hosts.iter().any(|h| h == host),
           ActionKind::Execute => request.analysis_incomplete || request.hosts.iter().any(|h| h == host),
           ActionKind::Read | ActionKind::Write | ActionKind::Mcp | ActionKind::Other => false,
       },
   }
   ```
   - 必须穷举，不得写 `_ =>`。
   - Execute 加 analysis_incomplete 时命中，与 PathGlob 的 fail-closed 对齐：命令分析不可信时，可能藏着访问被拒主机的 curl。
   - 已知事实：web_fetch 请求的 `network` 字段为 false，只有 Execute 会设置它，所以 Allow 分支里 `allow_rule_blocked` 不会误拦 web_fetch，但 analysis_incomplete 仍会拦。确认这一点，并在报告第 7 节写一句。
   - 比较前 `host` 已规范化。若 `Domain` 由 `PermissionRule::domain()` 构造，host 只做了小写，例如测试里直接 `domain("Example.COM:443")`，比较时就不会命中。这是允许的，构造函数文档要写明这一点，测试一律经 parse 构造。
7. crates/kiana-session/src/memory_wiring.rs:1250 的全字段字面量补 `hosts: Vec::new()`。workspace 内其他编译错误（例如测试中的全字段字面量）按同样方式补齐，并在报告第 6 节列出。
8. 文档注释：lib.rs crate 文档中提到 web_fetch 或 virtual operation 的段落，补一句“Domain 规则按 hosts 匹配，Allow 只对 Network 生效”。只改这一处，不改其他文档。

【测试】
- 新增 crates/kiana-permissions/tests/domain_rules.rs，含一个用例 `domain_rule_parse_match_and_shell`（名称固定），覆盖 AC07 的全部场景：
  a. `WebFetch(domain:Example.COM:443)` 与 `WebFetch(domain:example.com)` 解析后 host 都是 `example.com`，诊断为空。`domain:EXAMPLE.com` 前缀形态得到相同结果。
  b. `WebFetch(domain:*.example.com)`、`WebFetch(domain:https://example.com/x)`、`WebFetch(domain:example.com/x)`、`WebFetch(domain:a b)`：
     - Deny 与 Ask 下 rule == `Tool("web_fetch", 同决策)`，诊断为 `invalid-domain` 加 `downgraded-to-tool-wide` 加 Error。
     - Allow 下 rule 为 None，诊断为 `dropped` 加 Warning。
     - `domain:*.example.com` 前缀形态在 Deny 下同样得到 `Tool("web_fetch", Deny)`。
  c. 经 parse 得到的 `example.com` Deny 规则用 `matches`：
     - 命中 web_fetch 的 `{"url":"https://example.com/a"}` 和 `{"url":"https://EXAMPLE.com"}`。
     - 不命中 `https://sub.example.com`，也不命中 `https://other.example`。
     - `{"urls":["https://x.test","https://example.com"]}` 命中（any）。
     - `{"urls":[],"url":"https://example.com"}` 取 url，命中。
     - `{"urls":["https://x.test"],"url":"https://example.com"}` 只看 urls，不命中。
  d. punycode：
     - `normalize_domain_host("例え.jp") == normalize_domain_host("xn--r8jz45g.jp") == Ok("xn--r8jz45g.jp")`。
     - `WebFetch(domain:例え.jp)` 的 Deny 规则命中 `{"url":"https://xn--r8jz45g.jp/"}`。
     - `WebFetch(domain:xn--r8jz45g.jp)` 命中 `{"url":"https://例え.jp/"}`。
  e. IPv6：
     - `normalize_domain_host("[::1]")`、`("[::1]:8080")`、`("::1")`、`("0:0:0:0:0:0:0:1")` 都等于 `Ok("::1")`。
     - `WebFetch(domain:[::1])` 的 Deny 规则命中 `{"url":"http://[::1]:8080/"}`。
     - `[::1` 报错。
  f. 用 `PermissionEngine::evaluate`（Default 模式，workspace 为临时目录）：
     - Allow `example.com`：web_fetch `https://example.com` 为 Allow；`https://sub.example.com` 不被它放行，仍是基线 Ask；`urls` 含一个 example.com 加一个 x.test 时不被放行（all）。
     - Deny `example.com`：bash `curl https://example.com` 为 Deny；`curl https://other.test` 不被它 Deny。
     - Allow `example.com`：bash `curl https://example.com` 不是 Allow。
     - Ask `example.com`：bash `curl https://example.com` 为 Ask，且 reason 或 prompt 来自规则。断言其为 Ask 即可。
  g. 请求侧：
     - web_fetch 请求的 `hosts` 字段是规范化且排序去重的。`{"urls":["https://B.test","https://b.test:8443/x","not a url"]}` 得到 `["b.test"]`。
     - web_search 的 hosts 为空。
     - bash `curl https://Example.com/x && wget http://[::1]/` 得到 `["::1","example.com"]`（排序后）。
- 修改 tests/rule_parse.rs `display_text_with_reason_and_actions` 末尾的 S1 占位断言（约 415-432 行）：
  - `domain.matches(&network)`，即 `example.com` 对 `https://other.example`，期望从 `restrictive` 改为三种决策都是 `false`。
  - 再补一组：对 `https://example.com`，Deny/Ask 为 true，Allow 为 true。web_fetch 的 network=false，Allow 生效。
  - 报告第 6 节记录旧期望和新期望。
- 修改 tests/security_baseline.rs `new_rule_variants_keep_deny_first_order` 中 Domain 的部分：保留 incomplete_network 为 Ask 的断言，并补充：
  - 同一 Allow Domain 规则在 `analysis_incomplete == false` 时让 web_fetch `https://example.com` 为 Allow。
  - Domain Deny 加 Tool("bash", Allow) 时，`curl https://example.com` 为 Deny（AC12 的 Domain 部分：Deny 优先，且对 shell 生效）。
  - Domain Allow 加 Tool("bash", Allow) 之外不再加其它 Allow 时，`curl https://example.com` 不因 Domain Allow 变成 Allow。如果 Tool(bash, Allow) 本身会被 network 拦成 Ask，就断言为 Ask。
- 其余既有测试不得改期望，必须改的在报告第 6 节逐条说明。

【验收】
- AC07：`cargo nextest run -p kiana-permissions --test domain_rules` 通过。
- AC12（Domain 部分）与 AC11（Domain 部分）：security_baseline 通过。
- 回归：rule_parse、path_glob、rule_diagnostics、exact_argv_rule、shell_analysis、extension_authz 全部通过，kiana-permissions 全量通过。
- `rg -n "S3 替换" crates/kiana-permissions/src` 零命中；`rg -n "_ =>" crates/kiana-permissions/src/domain.rs` 零命中。
