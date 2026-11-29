//! Locale-independent message identifiers and terminal-safe translations.

use std::{
    fmt::Write as _,
    sync::atomic::{AtomicU8, Ordering},
};

use kiana_tui::sanitizer::sanitize_single_line;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Locale {
    #[default]
    En,
    ZhCn,
    Pseudo,
}

impl Locale {
    pub fn from_tag(tag: &str) -> Self {
        match tag {
            "zh" | "zh-CN" => Self::ZhCn,
            "en-XA" => Self::Pseudo,
            _ => Self::En,
        }
    }
}

macro_rules! messages {
    ($($key:ident => ($id:literal, $en:literal, $zh:literal)),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum MessageKey { $($key),+ }

        impl MessageKey {
            pub const ALL: &'static [Self] = &[$(Self::$key),+];

            pub const fn id(self) -> &'static str {
                match self { $(Self::$key => $id),+ }
            }

            fn template(self, locale: Locale) -> &'static str {
                match self {
                    $(Self::$key => if locale == Locale::ZhCn { $zh } else { $en }),+
                }
            }
        }
    }
}

messages! {
    Unknown => ("state.unknown", "Unknown", "未知"),
    Unsupported => ("state.unsupported", "Unsupported state", "不支持的状态"),
    Unconnected => ("work.unconnected", "Unconnected · {} · {}", "未接入 · {} · {}"),
    ReadGap => ("work.read_gap", "Read gap ({})", "读取缺口（{}）"),
    Empty => ("work.empty", "No entries", "暂无条目"),
    Offline => ("work.offline", "Read-only / offline / data may be stale", "只读 / 离线 / 数据可能过期"),
    ReadOnly => ("work.read_only", "Read-only", "只读"),
    WriteUnknown => ("work.write_unknown", "Write unconfirmed", "写入未确认"),
    FocusNone => ("focus_kind.none", "No focus", "无焦点"),
    FocusApplied => ("focus_kind.applied", "Focus applied", "已应用焦点"),
    FocusRequired => ("focus_kind.required", "Choose a Work", "请选择 Work"),
    FocusRepair => ("focus_kind.repair_required", "Focus repair required", "需要修复焦点"),
    LinkValid => ("link_resolution.valid", "Link preselected", "已预选链接"),
    LinkSuperseded => ("link_resolution.superseded", "Link superseded", "链接已被替代"),
    LinkExpired => ("link_resolution.expired", "Link expired", "链接已过期"),
    LinkForbidden => ("link_resolution.forbidden", "Link access denied", "链接访问被拒绝"),
    LinkNotFound => ("link_resolution.not_found", "Link target unavailable", "链接目标不可用"),
    Budget => ("budget.title", "Budget · {} · μUSD", "预算 · {} · 微美元"),
    BudgetKnown => ("budget.amount", "{}: used {} / limit {}", "{}：已用 {} / 上限 {}"),
    BudgetRemaining => ("budget.effective_remaining", "Effective remaining {} μUSD · tightest ancestor {} · source {}", "有效余额 {} 微美元 · 最紧祖先 {} · 来源 {}"),
    BudgetThresholds => ("budget.thresholds", "Warning thresholds: 0.5 / 0.8", "告警阈值：0.5 / 0.8"),
    BudgetNormal => ("budget_threshold.normal", "Within budget", "预算内"),
    BudgetHalf => ("budget_threshold.half", "Warning: 0.5", "告警：0.5"),
    BudgetNear => ("budget_threshold.near_limit", "Warning: 0.8", "告警：0.8"),
    BudgetExhausted => ("budget_threshold.exhausted", "Budget exhausted", "预算耗尽"),
    BudgetReserve => ("budget.reserve", "Verification reserve 15% (protected): {} μUSD", "验证预留 15%（受保护）：{} 微美元"),
    BudgetSettlement => ("budget.settlement", "In flight {} μUSD · settled {} μUSD · reservation TTL 120s", "在途 {} 微美元 · 已结算 {} 微美元 · 预留期限 120 秒"),
    BudgetDegradation => ("budget.degradation", "Budget degradation: {}", "预算降级：{}"),
    BudgetPartial => ("budget.partial", "Accept partial · Unverified", "接受部分结果 · 未验证"),
    BudgetTemporary => ("budget.temporary", "Temporary top-up", "临时追加"),
    BudgetPermanent => ("budget.permanent", "Permanent top-up", "永久追加"),
    BudgetWait => ("budget.wait", "Wait", "等待"),
    BudgetRelease => ("budget.release_reservation", "Release reservation: {}", "释放预留：{}"),
    BudgetCancelled => ("budget.cancelled", "Cancelled{BudgetExhausted} · Partial", "已取消{预算耗尽} · 部分结果"),
    CompileStrategy => ("compile.strategy", "4-Zone strategy: {}", "四区策略：{}"),
    CompileTokens => ("compile.tokens", "Input tokens · cached {} · uncached {} · thinking reserve {}", "输入 token · 已缓存 {} · 未缓存 {} · 思考预留 {}"),
    CompileConcord => ("compile.concord", "Concord · fresh {} · patched {} · suppressed {}", "Concord · 新鲜 {} · 已修补 {} · 已抑制 {}"),
    CompileInvalidation => ("compile.invalidation", "Invalidation · checked {} · invalidated {}", "失效检查 · 已检查 {} · 已失效 {}"),
    CompileItem => ("compile.item", "{} · {}", "{} · {}"),
    CompileFresh => ("compile_item_state.fresh", "Fresh", "新鲜"),
    CompilePatched => ("compile_item_state.patched", "Patched", "已修补"),
    CompileSuppressed => ("compile_item_state.suppressed", "Suppressed", "已抑制"),
    CompileFailed => ("compile_item_state.failed", "Failed", "失败"),
    CompileUnknown => ("compile_item_state.unknown", "Unknown", "未知"),
    CompileNotSent => ("compile.not_sent", "Model request was NOT sent", "未发送模型请求"),
    CompileAttestation => ("compile.attestation", "Attestation: {}", "证明：{}"),
    CompileVersion => ("compile.version", "Compile version: {}", "编译版本：{}"),
    SubPm => ("subpm.title", "Sub-PM · {}", "子 PM · {}"),
    SubPmWork => ("subpm.child_work", "Child Work {} · {}", "子 Work {} · {}"),
    SubPmRun => ("subpm.child_run", "Child Run {}", "子 Run {}"),
    SubPmDecision => ("subpm.decision", "TeamDecision {} · delegation reason {}", "团队决策 {} · 委派原因 {}"),
    SubPmReceipt => ("subpm.receipt", "Receipt or output reference: {}", "回执或输出引用：{}"),
    SubPmBudget => ("subpm.budget", "Budget reference: {}", "预算引用：{}"),
    SubPmPage => ("subpm.page", "Page {} / {}", "第 {} / {} 页"),
    SubPmDepth => ("subpm.depth", "Depth 1 · further delegation unavailable", "深度 1 · 不可再派"),
    HandoffStatus => ("handoff.status", "① Status / severity · {} · {} · version {}", "① 状态 / 严重度 · {} · {} · 版本 {}"),
    HandoffSummary => ("handoff.summary", "② Summary", "② 摘要"),
    HandoffDone => ("handoff.done", "③ Done / remaining", "③ 已完成 / 剩余"),
    HandoffRisks => ("handoff.risks", "④ Risks / unknowns", "④ 风险 / 未知"),
    HandoffNext => ("handoff.next", "⑤ Next steps", "⑤ 下一步"),
    HandoffCompleted => ("handoff.completed", "Done: {}", "已完成：{}"),
    HandoffOutstanding => ("handoff.outstanding", "Remaining: {}", "剩余：{}"),
    HandoffEvidence => ("handoff.evidence", "Evidence {} · observed {} · version {}", "证据 {} · 观察版本 {} · 来源版本 {}"),
    HandoffRisk => ("handoff.risk", "Risk: {}", "风险：{}"),
    HandoffUnknown => ("handoff.unknown", "Unknown: {}", "未知：{}"),
    HandoffAssumption => ("handoff.assumption", "Assumption: {}", "假设：{}"),
    HandoffDoNothing => ("handoff.do_nothing", "Do nothing: {}", "不采取行动：{}"),
    MemoryCandidate => ("memory.candidate", "Candidate {} · {} · trust {}", "候选 {} · {} · 信任级别 {}"),
    MemoryProposed => ("memory_candidate_state.proposed", "Proposed", "待审核"),
    MemoryPromoted => ("memory_candidate_state.promoted", "Promoted", "已提升"),
    MemoryDiscarded => ("memory_candidate_state.discarded", "Discarded", "已弃用"),
    MemoryInvalidated => ("memory_candidate_state.invalidated", "Invalidated", "已失效"),
    MemoryQuarantined => ("memory_candidate_state.quarantined", "Quarantined", "已隔离"),
    MemoryReference => ("memory.reference", "Reference: {}", "引用：{}"),
    MemoryApprove => ("memory.approve", "Approve candidate", "批准候选"),
    MemorySuppress => ("memory.suppress", "Suppress candidate", "抑制候选"),
    MemoryApproveAgain => ("memory.approve_again", "Confirm candidate promotion again", "再次确认提升候选"),
    MemoryDelete => ("memory.delete", "Delete: {}", "删除：{}"),
    MemorySearch => ("memory.search", "Search: {}", "搜索：{}"),
    Portfolio => ("portfolio.title", "Portfolio · read-only", "组合 · 只读"),
    PortfolioRelation => ("portfolio.relation", "{} → {} · {}", "{} → {} · {}"),
    PortfolioWatermark => ("portfolio.watermark", "Watermark {}: {}", "水位 {}：{}"),
    PortfolioComputed => ("portfolio.computed", "Computed at {} ms", "计算于 {} 毫秒"),
    PortfolioPin => ("portfolio.pin", "Pin: {}", "固定：{}"),
    NotifyClarification => ("notify.clarification", "Work needs clarification", "Work 需要澄清"),
    NotifyPlan => ("notify.plan", "Work has a plan for review", "Work 有计划待审阅"),
    NotifyAcceptance => ("notify.acceptance", "Work has a result for review", "Work 有结果待审阅"),
    NotifyPermission => ("notify.permission", "Work has a permission request", "Work 有权限请求"),
    NotifyTakeover => ("notify.takeover", "Work has a focus request", "Work 有焦点请求"),
    NotifyFailure => ("notify.failure", "Work needs attention", "Work 需要关注"),
    NotifyProactive => ("notify.proactive", "Work has an update", "Work 有更新"),
    NotifyProgress => ("notify.progress", "Work progress updated", "Work 进度已更新"),
    A11yNotifications => ("a11y.notifications", "Notifications", "通知"),
    A11yFooter => ("a11y.footer", "Footer", "底栏"),
    A11yMain => ("a11y.main_content", "Main content", "主内容"),
    A11yDialog => ("a11y.dialog", "Dialog", "对话框"),
    A11yComposer => ("a11y.composer", "Composer", "输入区"),
    Selected => ("a11y.selected", "> {}", "> {}"),
    DiffAdded => ("status.diff_added", "Added", "新增"),
    DiffRemoved => ("status.diff_removed", "Removed", "删除"),
    ApprovalPending => ("status.approval_pending", "Approval pending", "等待审批"),
    ApprovalRisk => ("status.approval_risk", "High approval risk", "高风险审批"),
    Accepted => ("status.accepted", "Accepted", "已验收"),
    Rejected => ("status.rejected", "Rejected", "已拒绝"),
    Unverified => ("status.unverified", "Unverified", "未验证"),
    TerminalLevel => ("terminal.level", "Terminal {} · {}×{}", "终端 {} · {}×{}"),
    TerminalTooSmall => ("terminal.too_small", "Terminal too small · minimum 20×10", "终端过小 · 至少 20×10"),
    TerminalDegraded => ("terminal.degraded", "Reduced terminal capabilities · use slash commands", "终端能力受限 · 请使用斜杠命令"),
    TerminalTruncated => ("terminal.truncated", "… [truncated]", "…［已截断］"),
    ApprovalSlash => ("terminal.approval_slash", "Approval: /work approvals", "审批：/work approvals"),
    AcceptanceSlash => ("terminal.acceptance_slash", "Acceptance: /work acceptance", "验收：/work acceptance"),
    ApprovalKey => ("terminal.approval_key", "Approval: F5 or /work approvals", "审批：F5 或 /work approvals"),
    GovernanceObject => ("governance.object", "{} · {}", "{} · {}"),
    AuditDetail => ("governance.audit_detail", "Single audit item · read-only", "单条审计 · 只读"),
    AuditRecord => ("governance.audit_record", "Audit {} · sequence {} · version {}", "审计 {} · 序列 {} · 版本 {}"),
    AuditAdvanced => ("governance.audit_advanced", "Query / verify / replay: {}", "查询 / 验证 / 回放：{}"),
    GrantRevoke => ("governance.grant_revoke", "Revoke existing grant", "撤销现有授权"),
    GrantList => ("governance.grant_list", "List grants: {}", "列出授权：{}"),
}

impl Locale {
    pub fn text(self, key: MessageKey) -> String {
        self.format(key, &[])
    }

    /// Substitutes into a trusted template. Arguments are never parsed as templates.
    pub fn format(self, key: MessageKey, args: &[&str]) -> String {
        let template = key.template(self);
        let mut pieces = template.split("{}");
        if pieces.clone().count() != args.len() + 1 {
            return key.id().into();
        }
        let mut text = String::new();
        if self == Self::Pseudo {
            text.push('［');
        }
        for (index, piece) in pieces.by_ref().enumerate() {
            text.push_str(piece);
            if let Some(arg) = args.get(index) {
                text.push_str(&sanitize_single_line(arg));
            }
        }
        if self == Self::Pseudo {
            let growth = template.replace("{}", "").chars().count() * 3 / 10;
            for _ in 0..growth {
                text.push('~');
            }
            text.push('］');
        }
        text
    }

    pub fn by_id(self, id: &str, args: &[&str]) -> String {
        MessageKey::ALL
            .iter()
            .find(|key| key.id() == id)
            .map_or_else(|| sanitize_single_line(id), |key| self.format(*key, args))
    }
}

#[derive(Debug, Default)]
pub struct I18nCatalog(AtomicU8);

impl I18nCatalog {
    pub fn switch(&self, tag: &str) {
        self.0.store(Locale::from_tag(tag) as u8, Ordering::Relaxed);
    }

    /// Take one locale snapshot per frame so a concurrent switch cannot mix languages.
    pub fn locale(&self) -> Locale {
        match self.0.load(Ordering::Relaxed) {
            value if value == Locale::ZhCn as u8 => Locale::ZhCn,
            value if value == Locale::Pseudo as u8 => Locale::Pseudo,
            _ => Locale::En,
        }
    }
}

pub(crate) fn display_ref(raw: &str) -> String {
    // References are opaque identifiers. Never render a filesystem path or URL with credentials.
    let safe = sanitize_single_line(raw);
    if safe.contains(['/', '\\', '@']) {
        String::new()
    } else {
        safe
    }
}

/// Shared protocol enum spelling mapped to the catalog entry used by the view.
pub const PARITY_STATE_TABLE: &[(&str, &str, MessageKey)] = &[
    ("FocusKind", "none", MessageKey::FocusNone),
    ("FocusKind", "applied", MessageKey::FocusApplied),
    ("FocusKind", "required", MessageKey::FocusRequired),
    ("FocusKind", "repair_required", MessageKey::FocusRepair),
    ("LinkResolution", "Valid", MessageKey::LinkValid),
    ("LinkResolution", "Superseded", MessageKey::LinkSuperseded),
    ("LinkResolution", "Expired", MessageKey::LinkExpired),
    ("LinkResolution", "Forbidden", MessageKey::LinkForbidden),
    ("LinkResolution", "NotFound", MessageKey::LinkNotFound),
    ("BudgetThreshold", "normal", MessageKey::BudgetNormal),
    ("BudgetThreshold", "half", MessageKey::BudgetHalf),
    ("BudgetThreshold", "near_limit", MessageKey::BudgetNear),
    ("BudgetThreshold", "exhausted", MessageKey::BudgetExhausted),
    ("CompileItemState", "Fresh", MessageKey::CompileFresh),
    ("CompileItemState", "Patched", MessageKey::CompilePatched),
    (
        "CompileItemState",
        "Suppressed",
        MessageKey::CompileSuppressed,
    ),
    ("CompileItemState", "Failed", MessageKey::CompileFailed),
    ("CompileItemState", "Unknown", MessageKey::CompileUnknown),
    (
        "MemoryCandidateState",
        "Proposed",
        MessageKey::MemoryProposed,
    ),
    (
        "MemoryCandidateState",
        "Promoted",
        MessageKey::MemoryPromoted,
    ),
    (
        "MemoryCandidateState",
        "Discarded",
        MessageKey::MemoryDiscarded,
    ),
    (
        "MemoryCandidateState",
        "Invalidated",
        MessageKey::MemoryInvalidated,
    ),
    (
        "MemoryCandidateState",
        "Quarantined",
        MessageKey::MemoryQuarantined,
    ),
];

pub fn state_key(domain: &str, value: &str) -> MessageKey {
    PARITY_STATE_TABLE
        .iter()
        .find_map(|&(kind, state, key)| (kind == domain && state == value).then_some(key))
        .unwrap_or(MessageKey::Unsupported)
}

pub(crate) fn append_line(output: &mut String, line: &str) {
    let _ = writeln!(output, "{line}");
}
