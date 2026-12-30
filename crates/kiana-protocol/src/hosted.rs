//! 账号推理的公开路径。客户端在附加设备凭据前、服务端在选择上游前共用同一套规则。
//! 路径必须来自已验证的账号地址，不能包含重定向、任意查询参数或层级模型名。

/// OpenAI Chat Completions。
pub const OPENAI: &str = "openai-completions";
/// Anthropic Messages。
pub const MESSAGES: &str = "anthropic-messages";
/// OpenAI Responses。
pub const RESPONSES: &str = "openai-responses";
/// Google Gemini 原生生成接口。
pub const GEMINI: &str = "google-generative-ai";

/// 供模型目录和适配器使用。调用方先验证 origin，且不含尾部斜线。
pub fn base_url(origin: &str, api: &str) -> Option<String> {
    match api {
        OPENAI | RESPONSES => Some(format!("{origin}/v1")),
        MESSAGES => Some(origin.to_owned()),
        GEMINI => Some(format!("{origin}/v1beta")),
        _ => None,
    }
}

/// 只接受能直接放进一个 URL 段的公开模型 ID。
pub fn valid_gemini_id(id: &str) -> bool {
    !matches!(id, "" | "." | "..")
        && id.len() <= 180
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// 由已匹配的请求路径决定的字段。其余字段从请求体获取。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route<'a> {
    /// 公开目录中的协议标识。
    pub api: &'static str,
    /// 只有 Gemini 在地址中携带模型。
    pub model: Option<&'a str>,
    /// 只有 Gemini 在地址中选择流式方式。
    pub stream: Option<bool>,
}

/// 匹配原始 POST 目标的路径和查询字符串。不能在校验前解码或拼接用户提供的 URL。
pub fn route(target: &str) -> Option<Route<'_>> {
    let api = match target {
        "/v1/chat/completions" => OPENAI,
        "/v1/messages" | "/v1/messages?beta=true" => MESSAGES,
        "/v1/responses" => RESPONSES,
        other => {
            let (id, action) = other.strip_prefix("/v1beta/models/")?.split_once(':')?;
            if !valid_gemini_id(id) {
                return None;
            }
            let stream = match action {
                "generateContent" => false,
                "streamGenerateContent" | "streamGenerateContent?alt=sse" => true,
                _ => return None,
            };
            return Some(Route {
                api: GEMINI,
                model: Some(id),
                stream: Some(stream),
            });
        }
    };
    Some(Route {
        api,
        model: None,
        stream: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_bearer_is_only_for_explicit_gateway_targets() {
        for (target, api) in [
            ("/v1/chat/completions", OPENAI),
            ("/v1/messages?beta=true", MESSAGES),
            ("/v1/responses", RESPONSES),
        ] {
            assert_eq!(
                route(target)
                    .expect("hosted chat, messages and responses endpoints must resolve")
                    .api,
                api
            );
        }
        assert_eq!(
            route("/v1beta/models/g-1.0_test:streamGenerateContent?alt=sse"),
            Some(Route {
                api: GEMINI,
                model: Some("g-1.0_test"),
                stream: Some(true)
            })
        );
        assert_eq!(
            route("/v1beta/models/g:generateContent")
                .expect("Gemini generateContent must have a route")
                .stream,
            Some(false)
        );
        for target in [
            "@evil.example/v1/responses",
            ".evil/v1/responses",
            "/v1/responses/123",
            "/v1/responses?key=bad",
            "/v1beta/models/../x:generateContent",
            "/v1beta/models/%2F:generateContent",
            "/v1beta/models/:generateContent",
            "/v1beta/models/m:generateContent?key=x",
            "/v1beta/models/m:countTokens",
            "/v1beta/models/m:streamGenerateContent?alt=sse&key=bad",
        ] {
            assert!(route(target).is_none(), "{target}");
        }
    }
}
