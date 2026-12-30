//! Environment variable names and their configuration roles.

use std::collections::HashSet;

use kiana_ai::providers::radius_config::DEFAULT_RADIUS_GATEWAY;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnvClass {
    A,
    B,
    Selector,
    Credential,
    Internal,
}

impl EnvClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::Selector => "Selector",
            Self::Credential => "Credential",
            Self::Internal => "Internal",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EnvVarSpec {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub class: EnvClass,
    pub settings_key: Option<&'static str>,
    /// Whether project settings may supply this variable to the owning Kiana component.
    pub project_allowed: bool,
    pub secret: bool,
    /// For class A, whether the variable participates in the EnvDefault layer.
    pub wired: bool,
    pub deferred: bool,
    /// A constant fallback, when the owning component has one.
    pub default: Option<&'static str>,
}

#[derive(Clone, Copy, Debug)]
pub struct EnvPrefixFamily {
    /// Literal prefix, or a prefix and suffix separated by `*`.
    pub prefix: &'static str,
    pub class: EnvClass,
    pub secret: bool,
}

impl EnvVarSpec {
    const fn new(name: &'static str, class: EnvClass) -> Self {
        Self {
            name,
            aliases: &[],
            class,
            settings_key: None,
            project_allowed: false,
            secret: matches!(class, EnvClass::Credential),
            wired: !matches!(class, EnvClass::A),
            deferred: false,
            default: None,
        }
    }

    const fn with_settings_key(mut self, key: Option<&'static str>) -> Self {
        self.settings_key = key;
        self
    }

    const fn with_default(mut self, value: &'static str) -> Self {
        self.default = Some(value);
        self
    }

    const fn with_secret(mut self) -> Self {
        self.secret = true;
        self
    }

    const fn with_wiring(mut self) -> Self {
        self.wired = true;
        self
    }

    const fn without_wiring(mut self) -> Self {
        self.wired = false;
        self
    }

    const fn defer(mut self) -> Self {
        self.wired = false;
        self.deferred = true;
        self
    }
}

const fn fallback(name: &'static str, key: Option<&'static str>) -> EnvVarSpec {
    EnvVarSpec::new(name, EnvClass::A).with_settings_key(key)
}

const fn credential(name: &'static str) -> EnvVarSpec {
    EnvVarSpec::new(name, EnvClass::Credential)
}

// Keep canonical names sorted. KIANA_PERMISSIONS and KIANA_PERMISSION_MODE
// are both supported spellings; neither is a deprecated rename.
static ENV_REGISTRY: &[EnvVarSpec] = &[
    EnvVarSpec::new("AI_AGENT", EnvClass::Internal),
    credential("AI_GATEWAY_API_KEY"),
    credential("ANTHROPIC_API_KEY"),
    credential("ANTHROPIC_AUTH_TOKEN"),
    credential("ANTHROPIC_FEDERATION_RULE_ID"),
    credential("ANTHROPIC_IDENTITY_TOKEN_FILE"),
    // Retain the secret classification for inherited legacy environments.
    credential("ANTHROPIC_OAUTH_TOKEN"),
    credential("ANTHROPIC_ORGANIZATION_ID"),
    credential("ANTHROPIC_SERVICE_ACCOUNT_ID"),
    credential("ANTHROPIC_WORKSPACE_ID"),
    credential("ANT_LING_API_KEY"),
    credential("AWS_ACCESS_KEY_ID"),
    credential("AWS_BEARER_TOKEN_BEDROCK"),
    credential("AWS_BEDROCK_SKIP_AUTH"),
    credential("AWS_CONFIG_FILE"),
    credential("AWS_CONTAINER_AUTHORIZATION_TOKEN"),
    credential("AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE"),
    credential("AWS_CONTAINER_CREDENTIALS_FULL_URI"),
    credential("AWS_CONTAINER_CREDENTIALS_RELATIVE_URI"),
    credential("AWS_DEFAULT_PROFILE"),
    credential("AWS_DEFAULT_REGION"),
    credential("AWS_EC2_METADATA_DISABLED"),
    credential("AWS_EC2_METADATA_SERVICE_ENDPOINT"),
    credential("AWS_ENDPOINT_URL_STS"),
    credential("AWS_PROFILE"),
    credential("AWS_REGION"),
    credential("AWS_ROLE_ARN"),
    credential("AWS_ROLE_SESSION_NAME"),
    credential("AWS_SECRET_ACCESS_KEY"),
    credential("AWS_SESSION_TOKEN"),
    credential("AWS_SHARED_CREDENTIALS_FILE"),
    credential("AWS_STS_REGIONAL_ENDPOINTS"),
    credential("AWS_WEB_IDENTITY_TOKEN_FILE"),
    credential("AZURE_OPENAI_API_KEY"),
    credential("AZURE_OPENAI_API_VERSION").with_default("v1"),
    credential("AZURE_OPENAI_BASE_URL"),
    credential("AZURE_OPENAI_DEPLOYMENT_NAME_MAP"),
    credential("AZURE_OPENAI_RESOURCE_NAME"),
    credential("BASETEN_API_KEY"),
    credential("CEREBRAS_API_KEY"),
    credential("CLOUDFLARE_ACCOUNT_ID"),
    credential("CLOUDFLARE_API_KEY"),
    credential("CLOUDFLARE_GATEWAY_ID"),
    credential("COPILOT_GITHUB_TOKEN"),
    credential("DEEPSEEK_API_KEY"),
    credential("FIREWORKS_API_KEY"),
    credential("GCE_METADATA_HOST"),
    credential("GCE_METADATA_IP"),
    credential("GCLOUD_PROJECT"),
    credential("GEMINI_API_KEY"),
    credential("GOOGLE_APPLICATION_CREDENTIALS"),
    credential("GOOGLE_CLOUD_API_KEY"),
    credential("GOOGLE_CLOUD_LOCATION"),
    credential("GOOGLE_CLOUD_PROJECT"),
    credential("GROQ_API_KEY"),
    credential("HF_TOKEN"),
    EnvVarSpec::new("KIANA_A11Y", EnvClass::B).with_settings_key(Some("accessibility.linearMode")),
    EnvVarSpec::new("KIANA_ACCESSIBLE", EnvClass::B),
    EnvVarSpec::new("KIANA_AI_VERSION", EnvClass::Internal).without_wiring(),
    fallback("KIANA_API_BASE_URL", None),
    EnvVarSpec::new("KIANA_ASCII", EnvClass::B),
    EnvVarSpec::new("KIANA_ATTRIBUTION", EnvClass::Internal).without_wiring(),
    fallback("KIANA_BACKGROUND_CONCURRENCY", None).with_default("8"),
    fallback("KIANA_BIN", None),
    EnvVarSpec::new("KIANA_BUILD_ID", EnvClass::Internal),
    EnvVarSpec::new("KIANA_BUILD_SHA", EnvClass::Internal),
    fallback("KIANA_BWRAP", None),
    fallback("KIANA_CACHE_RETENTION", None).with_default("short"),
    EnvVarSpec::new("KIANA_CATALOG_PUBLIC_KEY", EnvClass::Internal),
    EnvVarSpec::new("KIANA_CLARIFICATION_POLICY", EnvClass::B).with_default("default"),
    fallback("KIANA_CLEAR_ON_SHRINK", Some("terminal.clearOnShrink")),
    EnvVarSpec::new("KIANA_CLIPBOARD", EnvClass::Internal).without_wiring(),
    fallback("KIANA_CLIPBOARD_OSC52", None),
    EnvVarSpec::new("KIANA_CLOUD_ORIGIN", EnvClass::Internal),
    EnvVarSpec::new("KIANA_CODEMODE_MAX_OUTPUT_TOKENS", EnvClass::B).with_default("25000"),
    EnvVarSpec::new("KIANA_CODEMODE_MAX_TIMEOUT_MS", EnvClass::B).with_default("300000"),
    fallback("KIANA_CODEMODE_MAX_WORKERS", None).with_default("2"),
    EnvVarSpec::new("KIANA_CODEMODE_WARM_CACHE_PROBE", EnvClass::Internal),
    // Only the launching process may select the executable that receives the UI token.
    EnvVarSpec::new("KIANA_CODEX_BIN", EnvClass::B),
    EnvVarSpec::new("KIANA_CODING_AGENT", EnvClass::Internal),
    fallback("KIANA_CODING_AGENT_DIR", None),
    fallback("KIANA_CODING_AGENT_SESSION_DIR", None),
    fallback("KIANA_CONTINUITY", Some("continuity")),
    fallback("KIANA_CONTINUITY_ACCEPTANCE", Some("continuity.acceptance")),
    fallback("KIANA_CONTINUITY_BACKGROUND", Some("continuity.background")),
    fallback(
        "KIANA_CONTINUITY_CHECKPOINTS",
        Some("continuity.checkpoints"),
    ),
    fallback("KIANA_CONTINUITY_DIR", Some("continuity.dir")),
    fallback("KIANA_CONTINUITY_EXECUTION", Some("continuity.execution")),
    fallback("KIANA_CONTINUITY_WORK", Some("continuity.work")),
    fallback("KIANA_CRON", Some("cron")),
    EnvVarSpec::new("KIANA_CRON_DRY_RUN_CONTEXT", EnvClass::Internal),
    EnvVarSpec::new("KIANA_CRON_DRY_RUN_SAMPLE", EnvClass::Internal),
    EnvVarSpec::new("KIANA_CRON_STATE_DIR", EnvClass::Internal),
    EnvVarSpec::new("KIANA_DEFAULT_CLOUD_ORIGIN", EnvClass::Internal),
    EnvVarSpec::new("KIANA_DESKTOP_HOST_BIN", EnvClass::B),
    EnvVarSpec::new("KIANA_DESKTOP_UPDATE_KEYS", EnvClass::Internal).without_wiring(),
    EnvVarSpec::new("KIANA_DISABLE_HOOKS", EnvClass::B).defer(),
    EnvVarSpec::new("KIANA_DISABLE_MEMORY", EnvClass::B),
    EnvVarSpec::new("KIANA_EPHEMERAL", EnvClass::B),
    EnvVarSpec::new("KIANA_EXPERIMENTAL", EnvClass::B),
    EnvVarSpec::new("KIANA_EXT_STRICT_NOCACHE", EnvClass::Internal),
    EnvVarSpec::new("KIANA_FILE_READ_MAX_OUTPUT_TOKENS", EnvClass::B).with_default("25000"),
    fallback("KIANA_FIRST_RUN", None),
    EnvVarSpec::new("KIANA_GITHUB_COPILOT_CLIENT_ID", EnvClass::Internal),
    fallback("KIANA_HARDWARE_CURSOR", Some("showHardwareCursor")),
    EnvVarSpec::new("KIANA_HOOK_DEPTH", EnvClass::Internal),
    EnvVarSpec::new("KIANA_HOOK_EVENT", EnvClass::Internal),
    EnvVarSpec::new("KIANA_HOOK_SOURCE", EnvClass::Internal),
    EnvVarSpec::new("KIANA_HOST_TOKEN", EnvClass::B).with_secret(),
    EnvVarSpec::new("KIANA_HTTP_CONNECT_TIMEOUT_MS", EnvClass::B).with_default("15000"),
    fallback("KIANA_HYPERLINKS", None),
    fallback("KIANA_IDE", None).with_default("1"),
    fallback("KIANA_IDE_DIR", None),
    // Only the desktop supervisor opts the child Host into terminal approvals.
    EnvVarSpec::new("KIANA_IDE_PROJECT_APPROVALS", EnvClass::B).with_default("0"),
    EnvVarSpec::new("KIANA_IDE_WORK_TARGET", EnvClass::Internal),
    fallback("KIANA_IMAGE_PROTOCOL", None),
    fallback("KIANA_INSTALLER_API_BASE", None),
    // The desk passes a digest of the reviewed ticket ID and limits to work take.
    EnvVarSpec::new("KIANA_INTERNAL_DISPATCH_LIMITS", EnvClass::Internal).with_secret(),
    EnvVarSpec::new("KIANA_KEEP_ALIVE", EnvClass::B),
    fallback("KIANA_LANG", Some("ui.locale")).defer(),
    EnvVarSpec::new("KIANA_LOG", EnvClass::B),
    EnvVarSpec::new("KIANA_MANAGED_INSTALL_ROOT", EnvClass::Internal),
    EnvVarSpec::new("KIANA_MCP_MAX_DIRECT_SCHEMA_TOKENS", EnvClass::B).with_default("8000"),
    EnvVarSpec::new("KIANA_MCP_MAX_DIRECT_TOOLS_PER_SERVER", EnvClass::B).with_default("32"),
    fallback("KIANA_MEMORY", None),
    fallback("KIANA_MEMORY_AUTO_EXTRACT", None),
    fallback("KIANA_MESH_DEVICE_ID", None),
    fallback("KIANA_MESH_RELAY", None),
    EnvVarSpec::new("KIANA_MESH_TOKEN", EnvClass::B).with_secret(),
    EnvVarSpec::new("KIANA_MODEL", EnvClass::Internal),
    EnvVarSpec::new("KIANA_MOTION", EnvClass::B),
    EnvVarSpec::new("KIANA_MOTION_ALLOW_MUX", EnvClass::B),
    EnvVarSpec::new("KIANA_NEXT_RENDER_CORE", EnvClass::Internal),
    EnvVarSpec::new("KIANA_NOTEBOOK_CRASH_BEFORE_RENAME", EnvClass::Internal),
    EnvVarSpec::new("KIANA_NOTIFICATIONS", EnvClass::B),
    fallback("KIANA_OAUTH_CALLBACK_HOST", None).with_default("127.0.0.1"),
    EnvVarSpec::new("KIANA_OFFLINE", EnvClass::B),
    EnvVarSpec::new("KIANA_OTLP_REDACT_LOCAL_PATHS", EnvClass::B).with_default("true"),
    fallback("KIANA_OUTPUT_LANGUAGE", Some("output_language")).with_wiring(),
    fallback("KIANA_PACKAGE_DIR", None),
    fallback("KIANA_PERMISSIONS", Some("permissions.mode")),
    fallback("KIANA_PERMISSION_MODE", Some("permissions.mode")),
    EnvVarSpec::new("KIANA_PLANNING", EnvClass::B).with_settings_key(Some("planning.planMode")),
    EnvVarSpec::new("KIANA_PLANNING_MODE", EnvClass::B)
        .with_settings_key(Some("planning.planMode")),
    EnvVarSpec::new("KIANA_PLANS_DIR", EnvClass::B)
        .with_settings_key(Some("planning.plansDirectory")),
    EnvVarSpec::new("KIANA_PROFILE", EnvClass::Selector),
    EnvVarSpec::new("KIANA_PROGRAM_STATUS", EnvClass::Internal),
    EnvVarSpec::new("KIANA_PROJECT_DIR", EnvClass::Internal),
    EnvVarSpec::new("KIANA_PROVIDER", EnvClass::Internal),
    EnvVarSpec::new("KIANA_QUICKJS_WASM", EnvClass::Internal),
    fallback("KIANA_RADIUS_GATEWAY", None).with_default(DEFAULT_RADIUS_GATEWAY),
    EnvVarSpec::new("KIANA_REASONING_LEVEL", EnvClass::Internal),
    EnvVarSpec::new("KIANA_REDUCED_MOTION", EnvClass::B),
    fallback("KIANA_REDUCE_MOTION", None),
    EnvVarSpec::new("KIANA_RELAY_PARENT", EnvClass::Internal).without_wiring(),
    EnvVarSpec::new("KIANA_RELEASE_UPDATE_KEYS", EnvClass::B),
    EnvVarSpec::new("KIANA_RPC_CLIENT_TEST_VAR", EnvClass::Internal),
    fallback("KIANA_SANDBOX", None).with_default("auto"),
    fallback("KIANA_SANDBOX_POLICY", None),
    fallback("KIANA_SCREEN_READER", None),
    EnvVarSpec::new("KIANA_SEARXNG_URL", EnvClass::B),
    EnvVarSpec::new("KIANA_SECRET", EnvClass::Internal).with_secret(),
    EnvVarSpec::new("KIANA_SESSION_FILE", EnvClass::Internal),
    EnvVarSpec::new("KIANA_SESSION_ID", EnvClass::Internal),
    fallback("KIANA_SHARE_VIEWER_URL", None),
    EnvVarSpec::new("KIANA_SKILL_LOOKUP", EnvClass::B).with_default("on"),
    EnvVarSpec::new("KIANA_SKIP_VERSION_CHECK", EnvClass::B),
    EnvVarSpec::new("KIANA_SOURCE_BUILD", EnvClass::B),
    EnvVarSpec::new("KIANA_STARTUP_BENCHMARK", EnvClass::Internal),
    EnvVarSpec::new("KIANA_TELEMETRY", EnvClass::B)
        .with_settings_key(Some("enableInstallTelemetry")),
    EnvVarSpec::new("KIANA_TERMINAL_CLIENT", EnvClass::B),
    EnvVarSpec::new("KIANA_TERMINAL_IDLE_TIMEOUT_SECS", EnvClass::B),
    EnvVarSpec::new("KIANA_TERMINAL_SESSION", EnvClass::Internal),
    EnvVarSpec::new("KIANA_TERMINAL_STATUS", EnvClass::Internal),
    EnvVarSpec::new("KIANA_TIMING", EnvClass::Internal),
    fallback("KIANA_TRUE_COLOR", None),
    EnvVarSpec::new("KIANA_TUI_DEBUG", EnvClass::B),
    EnvVarSpec::new("KIANA_TUI_DEBUG_REDRAW", EnvClass::B),
    EnvVarSpec::new("KIANA_TUI_ESC_TIMEOUT", EnvClass::Internal),
    EnvVarSpec::new("KIANA_TUI_MOUSE", EnvClass::B),
    EnvVarSpec::new("KIANA_TUI_WRITE_LOG", EnvClass::Internal),
    // The local bridge supplies both per launch. Ignore settings.env in every layer,
    // including user settings, and redact the one-session bearer token in diagnostics.
    EnvVarSpec::new("KIANA_UI_APP", EnvClass::B),
    EnvVarSpec::new("KIANA_UI_TOKEN", EnvClass::B).with_secret(),
    EnvVarSpec::new("KIANA_USER_AGENT_RE", EnvClass::Internal).without_wiring(),
    EnvVarSpec::new("KIANA_WORK_APPROVAL_TIMEOUT_MS", EnvClass::B),
    credential("KIMI_API_KEY"),
    credential("KIMI_CODE_OAUTH_HOST"),
    credential("KIMI_OAUTH_HOST"),
    credential("METADATA_SERVER_DETECTION"),
    credential("META_API_KEY"),
    credential("MINIMAX_API_KEY"),
    credential("MINIMAX_CN_API_KEY"),
    credential("MISTRAL_API_KEY"),
    credential("MOONSHOT_API_KEY"),
    credential("NVIDIA_API_KEY"),
    credential("OPENAI_API_KEY"),
    credential("OPENROUTER_API_KEY"),
    credential("QWEN_TOKEN_PLAN_API_KEY"),
    credential("QWEN_TOKEN_PLAN_CN_API_KEY"),
    credential("RADIUS_API_KEY"),
    credential("TOGETHER_API_KEY"),
    credential("TYPESAFE_API_KEY"),
    credential("XAI_API_KEY"),
    credential("XIAOMI_API_KEY"),
    credential("XIAOMI_TOKEN_PLAN_AMS_API_KEY"),
    credential("XIAOMI_TOKEN_PLAN_CN_API_KEY"),
    credential("XIAOMI_TOKEN_PLAN_SGP_API_KEY"),
    credential("ZAI_API_KEY"),
    credential("ZAI_CODING_CN_API_KEY"),
    credential("google_application_credentials"),
];

const fn internal_family(prefix: &'static str, secret: bool) -> EnvPrefixFamily {
    EnvPrefixFamily {
        prefix,
        class: EnvClass::Internal,
        secret,
    }
}

// Test credentials, forwarded evaluation variables, and MCP variables can contain secrets.
// Match the more specific families before the child sentinel suffix.
static ENV_PREFIX_FAMILIES: &[EnvPrefixFamily] = &[
    internal_family("KIANA_AI_TEST_", true),
    internal_family("KIANA_ENV_", true),
    internal_family("KIANA_EVAL_", true),
    internal_family("KIANA_MCP_", true),
    internal_family("KIANA_*_CHILD", false),
];

pub fn env_registry() -> &'static [EnvVarSpec] {
    ENV_REGISTRY
}

pub fn env_prefix_families() -> &'static [EnvPrefixFamily] {
    ENV_PREFIX_FAMILIES
}

pub fn env_internal_family(name: &str) -> Option<&'static EnvPrefixFamily> {
    env_prefix_families().iter().find(|family| {
        if let Some((prefix, suffix)) = family.prefix.split_once('*') {
            name.strip_prefix(prefix)
                .is_some_and(|tail| tail.ends_with(suffix))
        } else {
            name.starts_with(family.prefix)
        }
    })
}

pub fn resolve_alias(name: &str) -> Option<&'static EnvVarSpec> {
    resolve_name(env_registry(), name)
}

fn resolve_name<'a>(specs: &'a [EnvVarSpec], name: &str) -> Option<&'a EnvVarSpec> {
    specs
        .iter()
        .find(|spec| spec.name == name)
        .or_else(|| specs.iter().find(|spec| spec.aliases.contains(&name)))
}

/// Looks up names and reports each deprecated spelling once per resolution context.
pub struct EnvAliasResolver<'a> {
    specs: &'a [EnvVarSpec],
    warned: HashSet<&'static str>,
}

impl Default for EnvAliasResolver<'static> {
    fn default() -> Self {
        Self::with_specs(env_registry())
    }
}

impl<'a> EnvAliasResolver<'a> {
    pub fn with_specs(specs: &'a [EnvVarSpec]) -> Self {
        Self {
            specs,
            warned: HashSet::new(),
        }
    }

    pub fn resolve(&mut self, name: &str) -> (Option<&'a EnvVarSpec>, Option<String>) {
        let spec = resolve_name(self.specs, name);
        let warning = spec.and_then(|spec| {
            let alias = spec.aliases.iter().copied().find(|alias| *alias == name)?;
            self.warned.insert(alias).then(|| {
                format!(
                    "environment variable {alias} is deprecated; use {}",
                    spec.name
                )
            })
        });
        (spec, warning)
    }
}

/// Parse a positive decimal integer, accepting a numeric prefix like JavaScript `parseInt`.
///
/// An absent or empty value uses the spec's default silently. Invalid values use
/// that default with a warning, and positive values outside the range are capped.
/// Warnings omit the supplied value so that they can be shown in diagnostics.
pub fn bounded_int(
    spec: &EnvVarSpec,
    raw: Option<&str>,
    min: i64,
    max: i64,
) -> (Option<i64>, Option<String>) {
    assert!(min <= max, "invalid environment integer bounds");
    let default = spec.default.and_then(|value| value.parse::<i64>().ok());
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return (default, None);
    };

    let value = raw
        .trim_start_matches(|ch: char| ch == '\u{feff}' || (ch != '\u{85}' && ch.is_whitespace()));
    let value = value.strip_prefix('+').unwrap_or(value);
    let digit_count = value.bytes().take_while(u8::is_ascii_digit).count();
    let digits = &value[..digit_count];
    if digits.trim_start_matches('0').is_empty() {
        let fallback = default.map_or_else(|| "unset".to_string(), |value| value.to_string());
        let warning = format!(
            "environment variable {} is not a positive integer; using default {fallback}",
            spec.name
        );
        return (default, Some(warning));
    }

    let (value, capped) = match digits.parse::<i64>() {
        Ok(value) => {
            let effective = value.clamp(min, max);
            (effective, effective != value)
        }
        Err(_) => (max, true),
    };
    let warning = capped.then(|| {
        format!(
            "environment variable {} is outside the supported range; capped to {value}",
            spec.name
        )
    });
    (Some(value), warning)
}
