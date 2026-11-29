use kiana_session_core::work_protocol::{
    commands::ApprovalRevokeGrant,
    envelope::Request,
    errors::ErrorCode,
    partitions::{
        DetailKind, DetailRead, DetailReadParams, DetailView, PortfolioParams, ReadParams,
    },
};

use super::{
    i18n::{Locale, MessageKey as Key, display_ref},
    portfolio::PortfolioView,
    request,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    S1,
    S2,
    S3,
    S4,
    S5,
    S6,
}

impl Phase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::S1 => "S1",
            Self::S2 => "S2",
            Self::S3 => "S3",
            Self::S4 => "S4",
            Self::S5 => "S5",
            Self::S6 => "S6",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unconnected {
    pub phase: Phase,
    pub doc_url: &'static str,
}

impl Unconnected {
    pub fn render(self, locale: Locale) -> String {
        locale.format(Key::Unconnected, &[self.phase.as_str(), self.doc_url])
    }
}

const D3A: &str = "docs/plans/design/work-design/modules/30-tui-work-interaction.md#d3a-契约-1-其余对象的入口矩阵";
const DESKTOP: &str =
    "docs/plans/design/work-design/modules/31-desktop-work-interaction.md#91-跨面差异表x01x19";
const WP21_WRITES: &str =
    "docs/plans/plan/v2/WP21-control-plane-protocol.v2.md#68-写面统一命令幂等与-cas";
const WP21_RECOVERY: &str =
    "docs/plans/plan/v2/WP21-control-plane-protocol.v2.md#612-空态错误态断线态恢复态";
const WP15_OPERATIONS: &str =
    "docs/plans/plan/v2/WP15-commands-tui.v2.md#wp15-ac12-compile-sub-pmhandoff记忆与-portfolios5";
const WP15_MEMORY: &str =
    "docs/plans/plan/v2/WP15-commands-tui.v2.md#wp15-ac36-记忆候选与-returnview-四段s2s5";
const WP15_BUDGET: &str = "docs/plans/plan/v2/WP15-commands-tui.v2.md#wp15-ac11-预算账本与降级s5";

const fn unconnected(phase: Phase, doc_url: &'static str) -> Unconnected {
    Unconnected { phase, doc_url }
}

pub const BUDGET_RELEASE: Unconnected = unconnected(Phase::S5, WP15_BUDGET);
pub const COMPILE_DEFERRED: Unconnected = unconnected(Phase::S5, WP15_OPERATIONS);
pub const SUBPM_DEFERRED: Unconnected = unconnected(Phase::S5, WP15_OPERATIONS);
pub const MEMORY_DELETE: Unconnected = unconnected(Phase::S5, WP15_MEMORY);
pub const MEMORY_SEARCH: Unconnected = unconnected(Phase::S5, WP15_MEMORY);
pub const PORTFOLIO_DEFERRED: Unconnected = unconnected(Phase::S5, WP15_OPERATIONS);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GovernanceObject {
    Profile,
    Scheduler,
    Workspace,
    Integration,
    RecoveryDeadLetter,
    EgressTrust,
    Audit,
    Model,
    Connector,
    Grants,
    WorkScopeHeaderViewerAccess,
    Portfolio,
}

impl GovernanceObject {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Profile => "Profile",
            Self::Scheduler => "Scheduler",
            Self::Workspace => "Workspace",
            Self::Integration => "Integration",
            Self::RecoveryDeadLetter => "Recovery/DeadLetter",
            Self::EgressTrust => "Egress/Trust",
            Self::Audit => "Audit",
            Self::Model => "Model",
            Self::Connector => "Connector",
            Self::Grants => "Grants",
            Self::WorkScopeHeaderViewerAccess => "WorkScopeHeader/ViewerAccess",
            Self::Portfolio => "Portfolio",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GovernanceAccess {
    Unconnected(Unconnected),
    AuditDetail { advanced: Unconnected },
    GrantsRevoke { list: Unconnected },
    PortfolioRead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GovernanceEntry {
    pub object: GovernanceObject,
    pub access: GovernanceAccess,
}

impl GovernanceEntry {
    const fn disabled(object: GovernanceObject, phase: Phase, doc_url: &'static str) -> Self {
        Self {
            object,
            access: GovernanceAccess::Unconnected(unconnected(phase, doc_url)),
        }
    }

    pub const fn method(self) -> Option<&'static str> {
        match self.access {
            GovernanceAccess::Unconnected(_) => None,
            GovernanceAccess::AuditDetail { .. } => Some("detail.read"),
            GovernanceAccess::GrantsRevoke { .. } => Some("approval.revoke_grant"),
            GovernanceAccess::PortfolioRead => Some("portfolio.list"),
        }
    }

    pub fn render(self, locale: Locale) -> Vec<String> {
        let mut lines = vec![locale.format(
            Key::GovernanceObject,
            &[
                self.object.name(),
                &match self.access {
                    GovernanceAccess::Unconnected(entry) => entry.render(locale),
                    GovernanceAccess::AuditDetail { .. } => locale.text(Key::AuditDetail),
                    GovernanceAccess::GrantsRevoke { .. } => locale.text(Key::GrantRevoke),
                    GovernanceAccess::PortfolioRead => locale.text(Key::ReadOnly),
                },
            ],
        )];
        match self.access {
            GovernanceAccess::AuditDetail { advanced } => {
                lines.push(locale.format(Key::AuditAdvanced, &[&advanced.render(locale)]))
            }
            GovernanceAccess::GrantsRevoke { list } => {
                lines.push(locale.format(Key::GrantList, &[&list.render(locale)]))
            }
            GovernanceAccess::Unconnected(_) | GovernanceAccess::PortfolioRead => {}
        }
        lines
    }

    pub fn audit_detail(self, id: &str, audit_id: &str) -> Result<Request, ErrorCode> {
        if !matches!(self.access, GovernanceAccess::AuditDetail { .. })
            || audit_id.trim().is_empty()
        {
            return Err(ErrorCode::InvalidParams);
        }
        request(
            id,
            "detail.read",
            &DetailReadParams {
                kind: DetailKind::Audit,
                id: audit_id.into(),
                view: None,
                page: ReadParams::default(),
            },
        )
    }

    /// Render only allowlisted audit metadata from a single backend detail response.
    pub fn render_audit_detail(
        self,
        detail: &DetailRead,
        locale: Locale,
    ) -> Result<String, ErrorCode> {
        if !matches!(self.access, GovernanceAccess::AuditDetail { .. }) {
            return Err(ErrorCode::CapabilityDenied);
        }
        let DetailView::Audit(record) = &detail.view else {
            return Err(ErrorCode::InvalidParams);
        };
        let event_id = record["event_id"]
            .as_str()
            .map(display_ref)
            .unwrap_or_default();
        if event_id.is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        Ok(locale.format(
            Key::AuditRecord,
            &[
                &event_id,
                &detail.as_of_seq.to_string(),
                &display_ref(&detail.source_version),
            ],
        ))
    }

    /// Call after the user confirms revocation of an identified grant.
    pub fn revoke_grant(
        self,
        id: &str,
        params: &ApprovalRevokeGrant,
    ) -> Result<Request, ErrorCode> {
        if !matches!(self.access, GovernanceAccess::GrantsRevoke { .. })
            || params.grant_id.trim().is_empty()
            || params
                .idempotency_key
                .as_deref()
                .is_none_or(|key| key.trim().is_empty())
        {
            return Err(ErrorCode::InvalidParams);
        }
        request(id, "approval.revoke_grant", params)
    }

    pub fn portfolio(self, id: &str, params: &PortfolioParams) -> Result<Request, ErrorCode> {
        if self.access != GovernanceAccess::PortfolioRead {
            return Err(ErrorCode::CapabilityDenied);
        }
        PortfolioView::read(id, params)
    }
}

use GovernanceObject as Object;
use Phase::*;

pub const GOVERNANCE_REGISTRY: [GovernanceEntry; 12] = [
    GovernanceEntry::disabled(Object::Profile, S6, D3A),
    GovernanceEntry::disabled(Object::Scheduler, S6, D3A),
    GovernanceEntry::disabled(Object::Workspace, S5, D3A),
    GovernanceEntry::disabled(Object::Integration, S6, D3A),
    GovernanceEntry::disabled(Object::RecoveryDeadLetter, S5, WP21_RECOVERY),
    GovernanceEntry::disabled(Object::EgressTrust, S6, D3A),
    GovernanceEntry {
        object: Object::Audit,
        access: GovernanceAccess::AuditDetail {
            advanced: unconnected(S6, D3A),
        },
    },
    GovernanceEntry::disabled(Object::Model, S6, D3A),
    GovernanceEntry::disabled(Object::Connector, S6, D3A),
    GovernanceEntry {
        object: Object::Grants,
        access: GovernanceAccess::GrantsRevoke {
            list: unconnected(S3, D3A),
        },
    },
    GovernanceEntry::disabled(Object::WorkScopeHeaderViewerAccess, S6, D3A),
    GovernanceEntry {
        object: Object::Portfolio,
        access: GovernanceAccess::PortfolioRead,
    },
];

pub fn governance_entry(object: GovernanceObject) -> &'static GovernanceEntry {
    GOVERNANCE_REGISTRY
        .iter()
        .find(|entry| entry.object == object)
        .expect("complete governance registry")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryId {
    M30(u8),
    M31(u8),
}

impl std::fmt::Display for EntryId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::M30(index) => write!(f, "M30-P{index:02}"),
            Self::M31(index) => write!(f, "M31-P{index:02}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryState {
    Connected(&'static [u8]),
    Unconnected(Unconnected),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopClassification {
    Same,
    DesktopEnhanced,
    DesktopOnly,
    TuiOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryLocation {
    Terminal {
        phase: Phase,
        surface: &'static str,
    },
    Desktop {
        classification: DesktopClassification,
        tui_pointers: &'static [EntryId],
        surface: &'static str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryRow {
    pub id: EntryId,
    pub object: &'static str,
    pub location: EntryLocation,
    pub state: EntryState,
    /// M30-P16 separately registers contract review.
    pub contract: Option<EntryState>,
}

const fn terminal(
    index: u8,
    object: &'static str,
    phase: Phase,
    surface: &'static str,
    state: EntryState,
) -> EntryRow {
    EntryRow {
        id: EntryId::M30(index),
        object,
        location: EntryLocation::Terminal { phase, surface },
        state,
        contract: None,
    }
}

const fn desktop(
    index: u8,
    object: &'static str,
    classification: DesktopClassification,
    tui_pointers: &'static [EntryId],
    surface: &'static str,
    state: EntryState,
) -> EntryRow {
    EntryRow {
        id: EntryId::M31(index),
        object,
        location: EntryLocation::Desktop {
            classification,
            tui_pointers,
            surface,
        },
        state,
        contract: None,
    }
}

use DesktopClassification::*;
use EntryId::M30;
use EntryState::Connected;

const DESKTOP_UNCONNECTED: EntryState = EntryState::Unconnected(unconnected(S6, DESKTOP));

pub const WORK_ENTRY_MATRIX: [EntryRow; 37] = [
    terminal(
        1,
        "Work header and four layers",
        S1,
        "Status strip / /work status",
        Connected(&[1, 2]),
    ),
    terminal(
        2,
        "Session and timeline",
        S2,
        "Linear timeline empty and error states",
        Connected(&[3]),
    ),
    terminal(
        3,
        "Inbox and ReturnView",
        S2,
        "F4 and return card",
        Connected(&[5, 6]),
    ),
    terminal(
        4,
        "Approval card and center",
        S3,
        "F5 overlay",
        Connected(&[8]),
    ),
    terminal(
        5,
        "Binding and parameter changes",
        S3,
        "Full-screen text v/e, 16 fields",
        Connected(&[8]),
    ),
    terminal(
        6,
        "Evidence and layered reads",
        S4,
        "4K / 64K / 32K read-only views",
        Connected(&[9]),
    ),
    terminal(
        7,
        "Facts and needs_review",
        S4,
        "List and version history",
        Connected(&[9]),
    ),
    terminal(
        8,
        "Acceptance and GateOutcome",
        S4,
        "Fixed vocabulary and three keys",
        Connected(&[10]),
    ),
    terminal(
        9,
        "Budget and ledger",
        S5,
        "Summary and detail, four actions",
        Connected(&[11]),
    ),
    terminal(
        10,
        "CompileReport",
        S5,
        "Metadata list gated by backend",
        Connected(&[12]),
    ),
    terminal(
        11,
        "Sub-PM tree",
        S5,
        "Collapsible single level",
        Connected(&[12]),
    ),
    terminal(
        12,
        "Memory candidates",
        S5,
        "F10 / inbox",
        Connected(&[12, 36]),
    ),
    terminal(
        13,
        "One-minute handoff",
        S5,
        "Five sections with all fields",
        Connected(&[12]),
    ),
    terminal(
        14,
        "Notification delivery and ack",
        S6,
        "Terminal and optional OSC 9",
        Connected(&[6, 17]),
    ),
    terminal(
        15,
        "Focus lease",
        S6,
        "Explicit takeover and server epoch",
        Connected(&[5]),
    ),
    EntryRow {
        contract: Some(EntryState::Unconnected(unconnected(S4, WP21_WRITES))),
        ..terminal(
            16,
            "Structured plan and contract review",
            S4,
            "Plan card with CAS",
            Connected(&[34]),
        )
    },
    terminal(
        17,
        "Desktop windows, rich media and columns",
        S6,
        "Desktop only",
        DESKTOP_UNCONNECTED,
    ),
    terminal(
        18,
        "Alternate-screen workbench",
        S6,
        "F2 and L0–L6 capability fallback",
        Connected(&[15, 17]),
    ),
    desktop(
        1,
        "Four completion layers",
        Same,
        &[M30(1)],
        "Status strip",
        Connected(&[1, 2]),
    ),
    desktop(
        2,
        "PM decision",
        Same,
        &[],
        "/work decisions and decision card",
        Connected(&[34]),
    ),
    desktop(3, "Receipt", Same, &[M30(6)], "Receipt", Connected(&[9])),
    desktop(
        4,
        "Evidence handle",
        DesktopEnhanced,
        &[M30(6)],
        "Text baseline",
        Connected(&[9]),
    ),
    desktop(
        5,
        "Facts and needs_review",
        Same,
        &[M30(7)],
        "Fact history",
        Connected(&[9]),
    ),
    desktop(
        6,
        "Acceptance",
        Same,
        &[M30(8)],
        "Acceptance view",
        Connected(&[10]),
    ),
    desktop(7, "Inbox", Same, &[M30(3)], "Inbox", Connected(&[6])),
    desktop(
        8,
        "ReturnView",
        Same,
        &[M30(3)],
        "ReturnView",
        Connected(&[5, 36]),
    ),
    desktop(
        9,
        "Handoff packet",
        Same,
        &[M30(13)],
        "One-minute handoff",
        Connected(&[12]),
    ),
    desktop(
        10,
        "Approval card",
        Same,
        &[M30(4), M30(5)],
        "Approval card and binding",
        Connected(&[8]),
    ),
    desktop(
        11,
        "Memory candidate",
        Same,
        &[M30(12)],
        "Candidate panel",
        Connected(&[36]),
    ),
    desktop(
        12,
        "Budget ledger",
        DesktopEnhanced,
        &[M30(9)],
        "Budget panel",
        Connected(&[11]),
    ),
    desktop(
        13,
        "CompileReport",
        Same,
        &[M30(10)],
        "Compile metadata",
        Connected(&[12]),
    ),
    desktop(
        14,
        "Sub-PM tree",
        Same,
        &[M30(11)],
        "Sub-PM drawer",
        Connected(&[12]),
    ),
    desktop(
        15,
        "Notification",
        DesktopEnhanced,
        &[M30(14)],
        "Terminal delivery",
        Connected(&[6, 17]),
    ),
    desktop(
        16,
        "Mini-window, tray and global hotkeys",
        DesktopOnly,
        &[],
        "Desktop only",
        DESKTOP_UNCONNECTED,
    ),
    desktop(
        17,
        "Rich media preview",
        DesktopOnly,
        &[M30(6)],
        "Text equivalent",
        DESKTOP_UNCONNECTED,
    ),
    desktop(
        18,
        "Compact alternate-screen workbench",
        TuiOnly,
        &[M30(18)],
        "F2 workbench",
        Connected(&[15, 17]),
    ),
    desktop(
        19,
        "Focus lease and takeover",
        Same,
        &[M30(15)],
        "Lease and explicit takeover",
        Connected(&[5]),
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageTarget {
    M30(&'static [Phase]),
    BeforeM30,
    Infrastructure,
    DesktopOnly,
    CrossCutting,
    DesktopStages(&'static [u8]),
}

use StageTarget::M30 as Stage;
use StageTarget::{BeforeM30, CrossCutting, DesktopStages, Infrastructure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageNumbering {
    M30,
    M31,
    Wp22,
    Wp23,
    Wp24,
    Wp15,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StageMapping {
    pub numbering: StageNumbering,
    pub first_stage: u8,
    pub targets: &'static [StageTarget],
}

pub const STAGE_CROSS_REFERENCE: [StageMapping; 6] = [
    StageMapping {
        numbering: StageNumbering::M30,
        first_stage: 1,
        targets: &[
            Stage(&[S1]),
            Stage(&[S2]),
            Stage(&[S3]),
            Stage(&[S4]),
            Stage(&[S5]),
            Stage(&[S6]),
        ],
    },
    StageMapping {
        numbering: StageNumbering::M31,
        first_stage: 1,
        targets: &[
            Stage(&[S1]),
            Stage(&[S2, S3, S4]),
            Stage(&[S2, S3, S4, S5]),
            Stage(&[S2, S5, S6]),
            Stage(&[S6]),
            StageTarget::DesktopOnly,
            CrossCutting,
        ],
    },
    StageMapping {
        numbering: StageNumbering::Wp22,
        first_stage: 0,
        targets: &[
            BeforeM30,
            Infrastructure,
            Stage(&[S1, S2]),
            Stage(&[S4, S5]),
            Stage(&[S3, S4]),
            Stage(&[S2]),
            Stage(&[S4]),
            Stage(&[S6]),
            Stage(&[S6]),
            CrossCutting,
            CrossCutting,
        ],
    },
    StageMapping {
        numbering: StageNumbering::Wp23,
        first_stage: 1,
        targets: &[
            Infrastructure,
            Stage(&[S1]),
            Stage(&[S1]),
            Infrastructure,
            Stage(&[S1, S2]),
            Stage(&[S4, S5]),
            Stage(&[S2, S4]),
            Stage(&[S4]),
            Stage(&[S3]),
            Stage(&[S2, S6]),
            Stage(&[S5]),
            Stage(&[S6]),
            CrossCutting,
            CrossCutting,
            DesktopStages(&[6]),
            DesktopStages(&[7]),
        ],
    },
    StageMapping {
        numbering: StageNumbering::Wp24,
        first_stage: 1,
        targets: &[
            Stage(&[S1]),
            Stage(&[S1]),
            Stage(&[S2]),
            Stage(&[S3]),
            Stage(&[S4, S5]),
            Stage(&[S6]),
            CrossCutting,
            CrossCutting,
            CrossCutting,
            CrossCutting,
            CrossCutting,
            DesktopStages(&[5, 6, 7]),
            CrossCutting,
        ],
    },
    StageMapping {
        numbering: StageNumbering::Wp15,
        first_stage: 1,
        targets: &[
            Stage(&[S1]),
            Stage(&[S2]),
            Stage(&[S3]),
            Stage(&[S4]),
            Stage(&[S5]),
            Stage(&[S6]),
        ],
    },
];

pub const WP24_AC52_STAGES: StageTarget = Stage(&[S2, S3, S4, S5, S6]);
