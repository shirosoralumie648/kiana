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
    CockpitSession => ("cockpit.pulse.session", "Session", "会话"),
    CockpitModeWork => ("cockpit.pulse.mode_work", "Work", "工作"),
    CockpitModePlan => ("cockpit.pulse.mode_plan", "Plan", "计划"),
    CockpitModeChat => ("cockpit.pulse.mode_chat", "Chat", "对话"),
    CockpitPulseStep => ("cockpit.pulse.step", "Step {}/{} · {}", "步骤 {}/{} · {}"),
    CockpitPulseReady => ("cockpit.pulse.ready", "Ready", "就绪"),
    CockpitPulseThinking => ("cockpit.pulse.thinking", "Thinking", "思考中"),
    CockpitPulseExecuting => ("cockpit.pulse.executing", "Executing", "执行中"),
    CockpitPulseVerifying => ("cockpit.pulse.verifying", "Verifying", "验证中"),
    CockpitPulseWaiting => ("cockpit.pulse.waiting", "Waiting for you", "等待你处理"),
    CockpitPulseVerified => ("cockpit.pulse.verified", "Verified", "已验证"),
    CockpitPulseBlocked => ("cockpit.pulse.blocked", "Blocked", "已阻塞"),
    CockpitPulseTokens => ("cockpit.pulse.tokens", "{} tokens · {}% cache", "{} 词元 · 缓存 {}%"),
    CockpitPulseContext => ("cockpit.pulse.context", "ctx {}%", "上下文 {}%"),
    CockpitPulseApprovals => ("cockpit.pulse.approvals", "Approvals {}", "待审批 {}"),
    CockpitPulseWorkers => ("cockpit.pulse.workers", "Workers {}", "并行 {}"),
    CockpitPulseBlockAborted => ("cockpit.pulse.abort", "Run stopped", "运行已停止"),
    CockpitPulseBlockModel => ("cockpit.pulse.error", "Model request failed", "模型请求失败"),
    CockpitExplore => ("cockpit.exec.exploring", "Explore", "探索"),
    CockpitExploreReads => ("cockpit.exec.reads", "read {}", "读取 {}"),
    CockpitExploreSearches => ("cockpit.exec.searches", "search {}", "搜索 {}"),
    CockpitExploreLsp => ("cockpit.exec.lsp", "LSP {}", "LSP 查询 {}"),
    CockpitExploreExpand => ("cockpit.exec.expand", "[Alt+O] Details", "[Alt+O] 详情"),
    CockpitExploreCollapse => ("cockpit.exec.collapse", "[Alt+O] Collapse", "[Alt+O] 折叠"),
    CockpitExplorePending => ("cockpit.exec.pending", "queued", "已排队"),
    CockpitExploreRunning => ("cockpit.exec.running", "running", "运行中"),
    CockpitExploreComplete => ("cockpit.exec.complete", "done", "完成"),
    CockpitExploreFailed => ("cockpit.exec.failed", "failed", "失败"),
    CockpitDecision => ("cockpit.decision.title", "Decision", "决策"),
    CockpitDecisionAlternative => ("cockpit.decision.alternative", "Alternative dropped · {}", "放弃备选 · {}"),
    CockpitDecisionEvidence => ("cockpit.decision.evidence", "Evidence · {}", "依据 · {}"),
    CockpitDecisionPivot => ("cockpit.decision.pivot", "Attempt {} · {}", "尝试 {} · {}"),
    CockpitDecisionSteer => ("cockpit.decision.steer", "[s] Steer (Alt+S)", "[s] 纠偏（Alt+S）"),
    CockpitDecisionApproved => ("cockpit.decision.approved", "Permission granted · {}", "已授权 · {}"),
    CockpitDecisionDenied => ("cockpit.decision.denied", "Permission denied · {}", "已拒绝 · {}"),
    CockpitDecisionOverride => ("cockpit.decision.override", "User correction · {}", "用户纠偏 · {}"),
    CockpitApprovalKeys => ("cockpit.bottom.approval_keys", "[y] Allow once  [n] Deny  [Tab] Deny with reason", "[y] 允许一次  [n] 拒绝  [Tab] 带意见拒绝"),
    CockpitApprovalDangerKeys => ("cockpit.bottom.approval_danger_keys", "↑/↓ Select  [Ctrl+Enter / Y] Confirm selected  [n] Deny  [Tab] Deny with reason", "↑/↓ 选择  [Ctrl+Enter / 大写 Y] 确认所选项  [n] 拒绝  [Tab] 带意见拒绝"),
    CockpitApprovalAlways => ("cockpit.bottom.approval_always", "[a] {}", "[a] {}"),
    CockpitDenyReason => ("cockpit.bottom.deny_reason", "Deny with reason · Enter to send · Esc to go back", "带意见拒绝 · 回车发送 · Esc 返回"),
    CockpitSteerTitle => ("cockpit.bottom.steer", "Correct {}", "纠偏：{}"),
    CockpitSteerKeys => ("cockpit.bottom.steer_keys", "Enter to steer · Esc to cancel", "回车提交纠偏 · Esc 取消"),
    CockpitSteerMessage => ("cockpit.bottom.steer_message", "Correction for {}: {}", "针对{}的纠偏：{}"),
    CockpitSetupTitle => ("cockpit.bottom.setup", "Connect a model", "连接模型"),
    CockpitSetupLocal => ("cockpit.bottom.setup_local", "Find local Ollama models", "查找本机 Ollama 模型"),
    CockpitSetupLogin => ("cockpit.bottom.setup_login", "Connect a provider", "连接模型提供商"),
    CockpitSetupLater => ("cockpit.bottom.setup_later", "Set up later", "稍后配置"),
    CockpitSetupNoLocal => ("cockpit.bottom.setup_no_local", "No Ollama models detected at 127.0.0.1:11434.", "在 127.0.0.1:11434 未检测到 Ollama 模型。"),
    CockpitSetupSelect => ("cockpit.bottom.setup_select", "↑/↓ Select · Enter Confirm · Esc Back", "↑/↓ 选择 · 回车确认 · Esc 返回"),
    CockpitSetupFailed => ("cockpit.bottom.setup_failed", "Model setup could not be completed.", "无法完成模型设置。"),
    CockpitSetupNoProvider => ("cockpit.bottom.setup_no_provider", "No API key providers are available.", "没有可使用 API 密钥的提供商。"),
    CockpitSetupNoModels => ("cockpit.bottom.setup_no_models", "No models are currently available from this provider.", "此提供商目前没有可用模型。"),
    CockpitSetupCredentialKeys => ("cockpit.bottom.setup_credential_keys", "Enter to submit · Esc to cancel", "回车提交 · Esc 取消"),
    CockpitPalette => ("cockpit.palette.title", "Command palette", "命令面板"),
    CockpitPaletteSearch => ("cockpit.palette.search", "Search commands", "搜索命令"),
    CockpitPaletteEmpty => ("cockpit.palette.empty", "No matches", "无匹配项"),
    CockpitPaletteKeys => ("cockpit.palette.keys", "↑/↓ Select · Enter Run · Esc Back", "↑/↓ 选择 · 回车执行 · Esc 返回"),
    CockpitPaletteModel => ("cockpit.palette.model", "Switch model", "切换模型"),
    CockpitPaletteTheme => ("cockpit.palette.theme", "Switch theme", "切换主题"),
    CockpitPaletteSettings => ("cockpit.palette.settings", "Settings", "设置"),
    CockpitPaletteConfig => ("cockpit.palette.config", "Configuration", "配置"),
    CockpitPaletteScoped => ("cockpit.palette.scoped", "Configure model scope", "配置模型范围"),
    CockpitPalettePlan => ("cockpit.palette.plan", "Plan mode", "计划模式"),
    CockpitPaletteThinking => ("cockpit.palette.thinking", "Thinking effort", "思考档位"),
    CockpitPaletteFast => ("cockpit.palette.fast", "Fast mode", "快速模式"),
    CockpitPaletteResume => ("cockpit.palette.resume", "Switch session", "切换会话"),
    CockpitPaletteNew => ("cockpit.palette.new", "New session", "新建会话"),
    CockpitPaletteSession => ("cockpit.palette.session", "Session information", "会话信息"),
    CockpitPaletteTree => ("cockpit.palette.tree", "Conversation tree", "会话分支"),
    CockpitPaletteTasks => ("cockpit.palette.tasks", "Background tasks", "后台任务"),
    CockpitPaletteTodos => ("cockpit.palette.todos", "Plan tasks", "计划任务"),
    CockpitPaletteWork => ("cockpit.palette.work", "Work switchboard", "Work 切换面板"),
    CockpitPalettePermissions => ("cockpit.palette.permissions", "Permissions and approval mode", "权限与审批模式"),
    CockpitPaletteContext => ("cockpit.palette.context", "Context inspection", "检查上下文"),
    CockpitPaletteHooks => ("cockpit.palette.hooks", "Manage hooks", "管理 Hooks"),
    CockpitPaletteMcp => ("cockpit.palette.mcp", "Manage MCP servers", "管理 MCP 服务"),
    CockpitPaletteMemory => ("cockpit.palette.memory", "Manage memory", "管理记忆"),
    CockpitPaletteHandoff => ("cockpit.palette.handoff", "Work handoff", "Work 交接"),
    CockpitPaletteCompact => ("cockpit.palette.compact", "Compact conversation", "压缩会话"),
    CockpitPaletteRewind => ("cockpit.palette.rewind", "Rewind conversation", "回退会话"),
    CockpitPaletteDiff => ("cockpit.palette.diff", "Review changes full screen", "全屏审查改动"),
    CockpitPaletteRelease => ("cockpit.palette.release", "Read all release notes", "阅读全部发行说明"),
    CockpitInspectorNarrow => ("cockpit.inspector.narrow", "The Inspector needs 110 columns. Use /context inspect for a text view.", "检查器需要 110 列。可用 /context inspect 查看文本。"),
    CockpitDocumentKeys => ("cockpit.document.keys", "↑/↓/j/k Scroll · PgUp/PgDn Page · Esc/q Close", "↑/↓/j/k 滚动 · PgUp/PgDn 翻页 · Esc/q 关闭"),
    CockpitDiffEmpty => ("cockpit.document.diff_empty", "No uncommitted changes.", "没有未提交的改动。"),
    CockpitDiffSummary => ("cockpit.document.diff_summary", "Baseline {} · {} files · +{} / −{}", "基线 {} · {} 个文件 · +{} / −{}"),
    CockpitDiffBefore => ("cockpit.document.diff_before", "Before", "改动前"),
    CockpitDiffAfter => ("cockpit.document.diff_after", "After", "改动后"),
    CockpitDiffBinary => ("cockpit.document.diff_binary", "Binary file content omitted.", "已省略二进制文件内容。"),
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
    InspectorPlan => ("cockpit.inspector.plan", "Plan / DAG", "计划 / 依赖图"),
    InspectorChanges => ("cockpit.inspector.changes", "Changes", "改动"),
    InspectorAcceptance => ("cockpit.inspector.acceptance", "Acceptance", "验收"),
    InspectorContext => ("cockpit.inspector.context", "Context X-Ray", "上下文透视"),
    InspectorNavigation => ("cockpit.inspector.navigation", "←/→ views · ↑/↓ scroll", "←/→ 切换视图 · ↑/↓ 滚动"),
    InspectorNoPlan => ("cockpit.inspector.no_plan", "No recorded plan steps", "暂无计划步骤"),
    InspectorPlanProgress => ("cockpit.inspector.plan_progress", "{}/{} complete · revision {}", "已完成 {}/{} · 修订 {}"),
    InspectorGraph => ("cockpit.inspector.graph", "Work DAG", "Work 依赖图"),
    InspectorGraphError => ("cockpit.inspector.graph_error", "Work DAG unavailable", "无法读取 Work 依赖图"),
    InspectorNoChanges => ("cockpit.inspector.no_changes", "No uncommitted changes", "暂无未提交的改动"),
    InspectorChangesError => ("cockpit.inspector.changes_error", "Workspace changes unavailable", "无法读取工作区改动"),
    InspectorLoading => ("cockpit.inspector.loading", "Reading workspace changes…", "正在读取工作区改动…"),
    InspectorNoWork => ("cockpit.inspector.no_work", "No focused Work", "当前没有选中的 Work"),
    InspectorRun => ("cockpit.inspector.run", "Run", "运行"),
    InspectorReceipt => ("cockpit.inspector.receipt", "Receipt", "回执"),
    InspectorVerification => ("cockpit.inspector.verification", "Verification", "验证"),
    InspectorSettlement => ("cockpit.inspector.settlement", "Settlement", "结算"),
    InspectorPending => ("cockpit.inspector.pending", "Pending", "待处理"),
    InspectorRunning => ("cockpit.inspector.running", "Running", "进行中"),
    InspectorDone => ("cockpit.inspector.done", "Done", "已完成"),
    InspectorFailed => ("cockpit.inspector.failed", "Failed", "失败"),
    InspectorBlocked => ("cockpit.inspector.blocked", "Blocked", "受阻"),
    InspectorTimedOut => ("cockpit.inspector.timed_out", "Timed out", "已超时"),
    InspectorCancelled => ("cockpit.inspector.cancelled", "Cancelled", "已取消"),
    InspectorInterrupted => ("cockpit.inspector.interrupted", "Interrupted", "已中断"),
    InspectorSuspended => ("cockpit.inspector.suspended", "Suspended", "已挂起"),
    InspectorSkipped => ("cockpit.inspector.skipped", "Skipped", "已跳过"),
    InspectorSubmitted => ("cockpit.inspector.submitted", "Submitted", "已提交"),
    InspectorPartial => ("cockpit.inspector.partial", "Partial", "部分完成"),
    InspectorPassed => ("cockpit.inspector.passed", "Passed", "已通过"),
    InspectorUnverifiable => ("cockpit.inspector.unverifiable", "Unverifiable", "无法验证"),
    InspectorConflict => ("cockpit.inspector.conflict", "Spec/test conflict", "规格与测试冲突"),
    InspectorOpen => ("cockpit.inspector.open", "Open", "待结算"),
    InspectorClosed => ("cockpit.inspector.closed", "Closed", "已关闭"),
    InspectorArchived => ("cockpit.inspector.archived", "Archived", "已归档"),
    InspectorUserAccepted => ("cockpit.inspector.user_accepted", "User accepted · unverified", "用户已接受 · 未验证"),
    InspectorReconcile => ("cockpit.inspector.reconcile", "Needs reconciliation", "待人工核对"),
    InspectorNoContext => ("cockpit.inspector.no_context", "No model request captured", "尚无模型请求记录"),
    InspectorContextNavigation => ("cockpit.inspector.context_navigation", "←/→ Views · PgUp/PgDn Scroll", "←/→ 切换视图 · PgUp/PgDn 滚动"),
    InspectorContextControls => ("cockpit.inspector.context_controls", "↑/↓ Select · p Pin · x Exclude · r Reset", "↑/↓ 选择 · p 固定 · x 排除 · r 重置"),
    InspectorContextFile => ("cockpit.inspector.context_file", "File · {}", "文件 · {}"),
    InspectorContextPinned => ("cockpit.inspector.context_pinned", "Pinned · {}", "已固定 · {}"),
    InspectorContextMemory => ("cockpit.inspector.context_memory", "Memory · {}", "记忆 · {}"),
    InspectorContextExcluded => ("cockpit.inspector.context_excluded", "Excluded · {}", "已排除 · {}"),
    InspectorContextUnreadable => ("cockpit.inspector.context_unreadable", "Pin a readable UTF-8 workspace file up to 32 KiB", "请选择不超过 32 KiB 且可读的 UTF-8 工作区文件"),
    InspectorContextCapacity => ("cockpit.inspector.context_capacity", "Context selection is full", "上下文选择已满"),
    InspectorContextInvalidMemory => ("cockpit.inspector.context_invalid_memory", "Invalid memory identifier", "记忆标识符无效"),
    InspectorContextUse => ("cockpit.inspector.context_use", "Est. {} / {} tokens ({}%)", "估算 {} / {} 令牌（{}%）"),
    InspectorContextCache => ("cockpit.inspector.context_cache", "Cache hit {}", "缓存命中率 {}"),
    InspectorRules => ("cockpit.inspector.rules", "Rules", "规则"),
    InspectorPlanBucket => ("cockpit.inspector.plan_bucket", "Plan", "计划"),
    InspectorMemory => ("cockpit.inspector.memory", "Memory", "记忆"),
    InspectorFiles => ("cockpit.inspector.files", "Files", "文件"),
    InspectorHistory => ("cockpit.inspector.history", "History", "历史"),
    InspectorContextBucket => ("cockpit.inspector.context_bucket", "{} · {} tokens ({}%)", "{} · {} 令牌（{}%）"),
    InspectorPrompt => ("cockpit.inspector.prompt", "System prompt", "系统提示词"),
    InspectorPromptLayer => ("cockpit.inspector.prompt_layer", "{} · {} · {} tokens", "{} · {} · {} 令牌"),
    InspectorCachedPrefix => ("cockpit.inspector.cached_prefix", "Cached prefix", "缓存前缀"),
    InspectorDynamicSuffix => ("cockpit.inspector.dynamic_suffix", "Dynamic suffix", "动态后缀"),
    InspectorPromptMode => ("cockpit.inspector.prompt.mode", "Mode contract", "模式契约"),
    InspectorPromptModeDescription => ("cockpit.inspector.prompt.mode_description", "Operating rules for the selected mode.", "当前模式的运行规则。"),
    InspectorPromptTruth => ("cockpit.inspector.prompt.truth", "Evidence & cockpit contract", "证据与驾驶舱契约"),
    InspectorPromptTruthDescription => ("cockpit.inspector.prompt.truth_description", "Shared rules for grounding claims in evidence and recording decisions.", "各角色共用的证据引用与决策记录规则。"),
    InspectorPromptTools => ("cockpit.inspector.prompt.tools", "Tools, rules & docs", "工具、规则与文档"),
    InspectorPromptToolsDescription => ("cockpit.inspector.prompt.tools_description", "Visible tools, their usage rules, and built-in documentation guidance.", "可见工具、工具使用规则及内置文档指引。"),
    InspectorPromptRole => ("cockpit.inspector.prompt.role", "Role & steering", "角色与纠偏约束"),
    InspectorPromptRoleDescription => ("cockpit.inspector.prompt.role_description", "Role instructions, workflow constraints, addenda, and the output language rule.", "角色指令、工作流约束、补充指令和输出语言规则。"),
    InspectorPromptOutputLanguage => ("cockpit.inspector.prompt.output_language", "4e · Output language", "4e · 输出语言"),
    InspectorPromptSectionTokens => ("cockpit.inspector.prompt.section_tokens", "{} · {} tokens", "{} · {} 令牌"),
    InspectorPromptProject => ("cockpit.inspector.prompt.project", "Project context", "项目上下文"),
    InspectorPromptProjectDescription => ("cockpit.inspector.prompt.project_description", "Instructions and rules that apply to the project.", "适用于当前项目的指令和规则。"),
    InspectorPromptSkills => ("cockpit.inspector.prompt.skills", "Skill catalog", "技能目录"),
    InspectorPromptSkillsDescription => ("cockpit.inspector.prompt.skills_description", "Available skills and when to use them.", "可用技能及其触发条件。"),
    InspectorPromptWorkspace => ("cockpit.inspector.prompt.workspace", "Workspace, memory & plan", "工作区、记忆与计划"),
    InspectorPromptWorkspaceDescription => ("cockpit.inspector.prompt.workspace_description", "Working directory, Git status, memory, planning details, and relevant paths.", "工作目录、Git 状态、记忆、计划详情及相关路径。"),
    InspectorPromptRaw => ("cockpit.inspector.prompt.raw", "Raw system prompt", "系统提示词原文"),
    InspectorPromptExpand => ("cockpit.inspector.prompt.expand", "[Enter] Show raw system prompt", "[回车] 展开系统提示词原文"),
    InspectorPromptCollapse => ("cockpit.inspector.prompt.collapse", "[Enter] Hide raw system prompt", "[回车] 折叠系统提示词原文"),
    InspectorCacheLedger => ("cockpit.inspector.cache_ledger", "Cache miss attribution", "缓存未命中归因"),
    InspectorCacheLedgerCount => ("cockpit.inspector.cache_ledger.count", "{} · {} requests · {} uncached tokens", "{} · {} 次请求 · {} 未缓存令牌"),
    InspectorCacheLedgerLatest => ("cockpit.inspector.cache_ledger.latest", "Latest cause · {}", "最近一次原因 · {}"),
    InspectorCacheLedgerUnavailable => ("cockpit.inspector.cache_ledger.unavailable", "No cache usage recorded", "暂无缓存用量记录"),
    InspectorCacheLedgerNoMiss => ("cockpit.inspector.cache_ledger.no_miss", "No cache misses recorded", "暂无缓存未命中记录"),
    InspectorCacheNormalSuffixGrowth => ("cockpit.inspector.cache_ledger.normal_suffix_growth", "Normal suffix growth", "正常新增后缀"),
    InspectorCacheCompactionRepay => ("cockpit.inspector.cache_ledger.compaction_repay", "Cache rebuild after compaction", "压缩重付"),
    InspectorCacheUpstreamTtlExpired => ("cockpit.inspector.cache_ledger.upstream_ttl_expired", "Upstream cache TTL expired", "上游 TTL 过期"),
    InspectorCacheModelOrPrefixChanged => ("cockpit.inspector.cache_ledger.model_or_prefix_changed", "Model or prefix changed", "模型或前缀变更"),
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
