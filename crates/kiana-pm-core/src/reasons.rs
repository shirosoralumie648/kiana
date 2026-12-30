//! 执行设备失败原因分类。回执和对话只传固定类别和固定文案，
//! 不传项目内容或上游返回的原始报错。
#![forbid(unsafe_code)]

pub const MODEL_AUTH_FAILED: &str = "model_auth_failed";
pub const NO_MODEL: &str = "no_model";
pub const SANDBOX_FAILED: &str = "sandbox_failed";
pub const APPROVAL_EXPIRED: &str = "approval_expired";
pub const TIMEOUT: &str = "timeout";
pub const CHECKS_UNVERIFIABLE: &str = "checks_unverifiable";
pub const WORKSPACE_UNAVAILABLE: &str = "workspace_unavailable";
pub const WORKSPACE_NOT_WRITABLE: &str = "workspace_not_writable";
pub const NOT_READY_PREFIX: &str = "device_not_ready:";

/// 固定原因类别对应的中文文案。未知类别返回 `None`，调用方不能把
/// 原始错误文本当作类别传出去。
pub fn label(code: &str) -> Option<&'static str> {
    Some(match code {
        MODEL_AUTH_FAILED => "模型鉴权失败",
        NO_MODEL => "没有可用模型",
        SANDBOX_FAILED => "沙箱启动失败",
        APPROVAL_EXPIRED => "审批过期，未及时处理",
        TIMEOUT => "超时",
        CHECKS_UNVERIFIABLE => "验收条件无法检查",
        WORKSPACE_UNAVAILABLE => "允许目录不可用",
        WORKSPACE_NOT_WRITABLE => "允许目录不可写",
        _ => return None,
    })
}

pub fn is_known(code: &str) -> bool {
    label(code).is_some()
}

/// 设备只接受原有的未就绪原因。审批过期属于工单回执，不能阻止设备接单。
pub fn is_readiness_reason(code: &str) -> bool {
    matches!(
        code,
        MODEL_AUTH_FAILED
            | NO_MODEL
            | SANDBOX_FAILED
            | TIMEOUT
            | CHECKS_UNVERIFIABLE
            | WORKSPACE_UNAVAILABLE
            | WORKSPACE_NOT_WRITABLE
    )
}

/// 执行者拒绝接单时使用的错误码：`device_not_ready:<类别>`。
pub fn not_ready_code(reason: &str) -> String {
    format!("{NOT_READY_PREFIX}{reason}")
}

pub fn not_ready_reason(error: &str) -> Option<&str> {
    error
        .strip_prefix(NOT_READY_PREFIX)
        .filter(|reason| is_readiness_reason(reason))
}

pub fn not_ready_message(reason: &str) -> String {
    format!("设备未就绪：{}", label(reason).unwrap_or("原因未知"))
}

/// 给用户看的修复命令或下一步提示，只依赖固定类别。
pub fn fix_hint(code: &str) -> &'static str {
    match code {
        MODEL_AUTH_FAILED => "运行 kiana auth login --provider <渠道名> 重新登录模型渠道。",
        NO_MODEL => {
            "运行 kiana config set defaultProvider <渠道名> --string --scope user 和 kiana config set defaultModel <模型名> --string --scope user 设置默认模型。"
        }
        SANDBOX_FAILED => {
            "检查沙箱是否可用（例如安装 bubblewrap），或检查 KIANA_SANDBOX 设置；修复后重启执行者。"
        }
        WORKSPACE_UNAVAILABLE => "检查 --allow-root 指向的目录是否存在并且当前用户可读。",
        WORKSPACE_NOT_WRITABLE => {
            "检查 --allow-root 指向的目录当前用户是否可写，或去掉 --allow-write。"
        }
        APPROVAL_EXPIRED => "请核对工单后重新派工。",
        TIMEOUT => "检查网络或缩小任务范围后重试。",
        CHECKS_UNVERIFIABLE => "请在项目中核对未完成的验收条件。",
        _ => "运行 kiana daemon status 查看执行者状态。",
    }
}
