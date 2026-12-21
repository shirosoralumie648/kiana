//! User-facing sign-in methods. A provider implementing a low-level OAuth
//! adapter does not grant permission to offer that registration in Kiana.
//! All interactive clients must use this list before starting a login.

use std::{fmt, sync::Arc};

/// App-supplied context for `Models.login`。
///
/// `get_device_id` 是回调而非值：[`super::types::OAuthAuth::login`] 只在需要的流程里调用它（如 OpenAI 的
/// agent host ID），实现应返回稳定 ID。`Debug` 只报告是否提供该回调，不打印闭包。
#[derive(Clone, Default)]
pub struct LoginOptions {
    /// 返回本安装的稳定 ID（如 OpenAI 的 agent host ID）；仅在需要的流程里调用。
    pub get_device_id: Option<Arc<dyn Fn() -> String + Send + Sync>>,
    /// Optional account metadata directory, separate from the token store.
    /// Hosts without persistent storage may provide only `get_device_id`.
    pub registration_dir: Option<std::path::PathBuf>,
    /// 首次注册时展示给用户的应用名称。
    pub agent_name: Option<String>,
}

impl fmt::Debug for LoginOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginOptions")
            .field("get_device_id", &self.get_device_id.is_some())
            .field("registration_dir", &self.registration_dir.is_some())
            .field("agent_name", &self.agent_name)
            .finish()
    }
}

/// A public registration is supplied by the distributor, never borrowed
/// from another client. No registration means there is no device login.
pub fn copilot_application_id() -> Option<&'static str> {
    option_env!("KIANA_GITHUB_COPILOT_CLIENT_ID").filter(|id| {
        (8..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}

/// Reject consumer subscription tokens even when pasted into a developer
/// key field or supplied as a bearer header during model discovery.
pub fn unsupported_subscription(value: &str) -> bool {
    value.contains("sk-ant-oat")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginMethod {
    ChatGpt,
    OpenRouter,
    Copilot,
    Aws,
    Gcloud,
    Azure,
    Cloudflare,
    Local,
    ApiKey,
    Legacy,
}

impl LoginMethod {
    pub fn for_provider(provider: &str) -> Self {
        match provider {
            "openai" => Self::ChatGpt,
            "openrouter" => Self::OpenRouter,
            #[cfg(not(target_arch = "wasm32"))]
            "github-copilot" if copilot_application_id().is_some() => Self::Copilot,
            "amazon-bedrock" => Self::Aws,
            "google-vertex" => Self::Gcloud,
            "azure" | "azure-openai" => Self::Azure,
            "cloudflare-workers-ai" | "cloudflare-ai-gateway" => Self::Cloudflare,
            "ollama" | "lmstudio" | "lm-studio" => Self::Local,
            "openai-codex" => Self::Legacy,
            _ => Self::ApiKey,
        }
    }

    pub fn interactive(self) -> bool {
        matches!(self, Self::ChatGpt | Self::OpenRouter | Self::Copilot)
    }

    pub fn cloud(self) -> bool {
        matches!(
            self,
            Self::Aws | Self::Gcloud | Self::Azure | Self::Cloudflare
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ChatGpt => "用 ChatGPT 登录",
            Self::OpenRouter => "浏览器授权",
            Self::Copilot => "GitHub 设备码",
            Self::Aws => "使用 AWS 凭证",
            Self::Gcloud => "使用 gcloud 凭证",
            Self::Azure => "使用 Azure 凭证",
            Self::Cloudflare => "使用 Cloudflare 凭证",
            Self::ApiKey => "使用 API 密钥",
            Self::Local => "无需登录",
            Self::Legacy => "请改用 openai 登录",
        }
    }

    pub fn guidance(self) -> &'static str {
        match self {
            Self::Aws => "配置 AWS_PROFILE、AWS 访问凭证或 AWS_BEARER_TOKEN_BEDROCK。",
            Self::Gcloud => {
                "配置应用默认凭证、Google Cloud 项目和区域，或设置 GOOGLE_CLOUD_API_KEY。"
            }
            Self::Azure => "配置 AZURE_OPENAI_API_KEY 和资源端点。检测到密钥不代表部署已可用。",
            Self::Cloudflare => "配置 Cloudflare 账号、API 令牌及所选服务要求的网关信息。",
            Self::Local => "本机服务可直接通过 /model add 设置地址并选择模型。",
            Self::Legacy => "请在 /login openai 使用 Kiana 的 ChatGPT 登录。",
            _ => self.label(),
        }
    }

    pub fn describe(self, detected: bool) -> String {
        let status = if self.cloud() {
            if detected {
                " · 已检测到"
            } else {
                " · 未检测到"
            }
        } else if detected && !matches!(self, Self::Local | Self::Legacy) {
            " · 已配置"
        } else {
            ""
        };
        format!("{}{status}", self.label())
    }
}

/// Exact model API roots that may receive a built-in account credential.
/// OpenRouter exposes both the versioned API and native protocol adapters.
/// Copilot resolves a token-specific service URL after this initial check.
pub fn account_endpoints(provider: &str) -> &'static [&'static str] {
    match provider {
        "openai" => &["https://api.openai.com/v1"],
        "openrouter" => &["https://openrouter.ai/api/v1", "https://openrouter.ai/api"],
        "github-copilot" => &[
            "https://api.individual.githubcopilot.com",
            "https://api.githubcopilot.com",
        ],
        _ => &[],
    }
}

/// Stable first-party dashboards or setup instructions. Unknown private
/// gateways have no trusted application link, so never guess one from the ID.
pub fn credential_page(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "openai" => "https://platform.openai.com/api-keys",
        "openrouter" => "https://openrouter.ai/settings/keys",
        "anthropic" => "https://platform.claude.com/settings/keys",
        "google" => "https://aistudio.google.com/apikey",
        "deepseek" => "https://platform.deepseek.com/api_keys",
        "groq" => "https://console.groq.com/keys",
        "huggingface" => "https://huggingface.co/settings/tokens",
        "mistral" => {
            "https://docs.mistral.ai/getting-started/quickstarts/studio/activate-and-generate-api-key"
        }
        "xai" => "https://console.x.ai/",
        "cerebras" => "https://cloud.cerebras.ai/platform",
        "baseten" => "https://docs.baseten.co/overview",
        "fireworks" => "https://app.fireworks.ai/settings/users/api-keys",
        "together" => "https://api.together.ai/settings/api-keys",
        "vercel-ai-gateway" => "https://vercel.com/docs/ai-gateway/authentication-and-byok",
        "nvidia" => "https://build.nvidia.com/",
        "kimi-coding" => "https://www.kimi.com/code/console",
        "moonshotai" => "https://platform.moonshot.ai/console/api-keys",
        "moonshotai-cn" => "https://platform.moonshot.cn/console/api-keys",
        "minimax" => "https://platform.minimax.io/user-center/basic-information/interface-key",
        "minimax-cn" => "https://platform.minimaxi.com/user-center/basic-information/interface-key",
        "xiaomi" | "xiaomi-token-plan-ams" | "xiaomi-token-plan-cn" | "xiaomi-token-plan-sgp" => {
            "https://platform.xiaomimimo.com/#/console/api-keys"
        }
        "zai-coding-cn" => "https://open.bigmodel.cn/usercenter/proj-mgmt/apikeys",
        "zai" => "https://z.ai/manage-apikey/apikey-list",
        "typesafe" => "https://console.typesafe.ai/keys",
        "meta" => "https://dev.meta.ai/help/api-keys/create-api-key",
        "ant-ling" => "https://developer.ant-ling.com/zh-CN/docs/getting-started/quickstart/",
        "amazon-bedrock" => {
            "https://docs.aws.amazon.com/sdkref/latest/guide/standardized-credentials.html"
        }
        "google-vertex" => "https://cloud.google.com/docs/authentication/provide-credentials-adc",
        "cloudflare-workers-ai" | "cloudflare-ai-gateway" => {
            "https://developers.cloudflare.com/fundamentals/api/get-started/create-token/"
        }
        "azure" | "azure-openai" => "https://portal.azure.com/",
        "github-copilot" => "https://github.com/settings/tokens",
        "qwen-token-plan" => "https://www.alibabacloud.com/help/en/model-studio/token-plan-faq",
        "qwen-token-plan-cn" | "qwen-token-plan-individual" => {
            "https://help.aliyun.com/zh/model-studio/token-plan-overview"
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_logins_follow_registered_applications() {
        for id in [
            "anthropic",
            "kimi-coding",
            "xai",
            "meta",
            "radius",
            "openai-codex",
        ] {
            assert!(!LoginMethod::for_provider(id).interactive(), "{id}");
        }
        assert_eq!(
            LoginMethod::for_provider("amazon-bedrock").describe(true),
            "使用 AWS 凭证 · 已检测到"
        );
        assert_eq!(
            LoginMethod::for_provider("google-vertex").describe(false),
            "使用 gcloud 凭证 · 未检测到"
        );
        for id in ["ollama", "lmstudio", "lm-studio"] {
            assert_eq!(LoginMethod::for_provider(id).describe(false), "无需登录");
        }
        assert_eq!(LoginMethod::for_provider("custom"), LoginMethod::ApiKey);
    }
}
