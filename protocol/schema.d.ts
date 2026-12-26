// Generated from manifest.json by the work_protocol_contract test.

export type WorkCommand = "plan.approve" | "plan.reject" | "plan.change_goal" | "plan.force_accept" | "run.pause" | "run.resume" | "run.cancel" | "run.steer" | "acceptance.submit" | "acceptance.prove" | "acceptance.replan" | "acceptance.close_or_reconcile" | "acceptance.accept_unverified" | "budget.topup_temporary" | "budget.topup_permanent" | "budget.accept_partial" | "budget.wait" | "context.expand" | "context.recompile" | "fact.correct" | "work.archive" | "work.deadline.set" | "work.visibility.change" | "memory.candidate.promote" | "memory.candidate.discard" | "review.continue" | "review.request_evidence" | "review.request_change" | "review.replan" | "review.revoke" | "review.reassign";

export type WriteState = "held" | "committed" | "failed" | "unknown";

export type ApprovalState = "Pending" | "ApprovedPendingExecution" | "Executing" | "Executed" | "Failed" | "Denied" | "Expired" | "Invalidated" | "OutcomeUnknown";

export type ApprovalDecision = "allow_once" | "allow_always" | "deny";

export type RiskLevel = "low" | "medium" | "high" | "critical";

export type Reversibility = "ReadOnly" | "Reversible" | "Irreversible" | "Unknown";

export type RecoveryAction = "Resume" | "RetryStep" | "MarkExecuted" | "MarkNotExecutedAndRetry" | "Abandon" | "RestoreWorkspace" | "ReviewLateResult" | "Defer" | "Escalate";

export type AttentionOutcome = "answer" | "later" | "delegate" | "proceed" | "decline";

export type NotificationFact = "seen" | "dismissed" | "acted";

export type EventKind = "event";

export type Response = ResultResponse | ErrorResponse;

export type ErrorCode = "E_ALREADY_INITIALIZED" | "E_BACKPRESSURE" | "E_BUSY" | "E_CAPABILITY_DENIED" | "E_CAPACITY" | "E_CONFLICT" | "E_DEPRECATED_METHOD" | "E_FEATURE_DEFERRED" | "E_FOCUS_REPAIR_REQUIRED" | "E_HANDOFF_INCOMPLETE" | "E_IDEMPOTENCY_EXPIRED" | "E_IDEMPOTENCY_MISMATCH" | "E_INVALID" | "E_INVALID_PARAMS" | "E_LINE_TOO_LONG" | "E_METHOD_NOT_FOUND" | "E_NOT_FOUND" | "E_NOT_IMPLEMENTED" | "E_NOT_INITIALIZED" | "E_PROTOCOL_VERSION" | "E_RATE_LIMITED" | "E_RESYNC_REQUIRED" | "E_RETENTION_EXPIRED" | "E_SEQ_GAP" | "E_SESSION_BUSY" | "E_STALE_CLAIM" | "E_TIMEOUT" | "E_TOKEN_INVALID" | "E_UI_REQUEST_GONE" | "E_UNSUPPORTED_SCHEMA";

export type UiState = "empty" | "error" | "offline" | "expired" | "conflict";

export type EmptyReason = "no_work" | "work_disabled" | "no_permission" | "offline" | "filtered_empty";

export type MessageArg = string | number | boolean | null;

export type FocusKind = "none" | "applied" | "required" | "repair_required";

export type WorkLifecycle = "Open" | "Running" | "AwaitingApproval" | "Submitted" | "Accepted" | "UserAcceptedUnverified" | "NeedsManualReconciliation" | "Rejected" | "Closed" | "Archived";

export type RunState = "Pending" | "Running" | "AwaitingApproval" | "Terminal";

export type TerminalOutcome = "Success" | "Failed" | "TimedOut" | "Cancelled" | "Interrupted";

export type ReceiptStatus = "Completed" | "Partial" | "Failed" | "Cancelled" | "Interrupted";

export type Verdict = "Passed" | "Failed" | "Unverified" | "Unverifiable" | "UserAcceptedUnverified" | "SpecTestConflict";

export type GateOutcome = "Accept" | "Reject" | "StaySubmitted" | "Superseded" | "NeedsManualReconciliation" | "SpecTestConflict";

export type RoutingStrategy = "SingleAgent" | "PmWorkers";

export type ForegroundEventType = "focus_changed" | "entry_appended" | "inbox_added" | "inbox_read" | "receipt_status_changed";

export type ReplayState = "awaiting_snapshot" | "current" | "resnapshot_required" | "offline";

export type ReplayEffect = "applied" | "ignored" | "heartbeat";

export type ForegroundEvent = {
  type: "focus_changed";
  payload: FocusChanged;
} | {
  type: "entry_appended";
  payload: EntryAppended;
} | {
  type: "inbox_added";
  payload: InboxAdded;
} | {
  type: "inbox_read";
  payload: InboxReadEvent;
} | {
  type: "receipt_status_changed";
  payload: ReceiptStatusChanged;
};

export type DynamicWorkEvent = {
  type: "routing_changed";
  payload: DynamicRouting;
} | {
  type: "local_repair";
  payload: LocalRepair;
} | {
  type: "deadlock_detected";
  payload: DeadlockDetected;
} | {
  type: "failure_event";
  payload: FailureEvent;
};

export type Capability = "read" | "control" | "administer";

export type ClientPurpose = "tui" | "desktop" | "headless" | "daemon-rpc" | "extension" | "test";

export type ConnectorState = "deferred" | "disabled";

export type NegotiatedHello = LegacyHelloResponse | HelloResponse;

export type MustNotChangeKind = "active" | "tombstone";

export type PlanNodeState = "Pending" | "Ready" | "Running" | "Blocked" | "Submitted" | "Complete" | "Cancelled";

export type EvidenceStatus = "Available" | "Moved" | "Stale" | "Missing";

export type EvidenceVerdict = "Verified" | "Failed" | "Unverifiable";

export type FactState = "Current" | "Historical" | "Unknown";

export type AcceptanceReason = "CriteriaMissing" | "CriteriaNotEvaluable" | "CriteriaChanged" | "TestSourceModified" | "TestSourceChanged" | "TestSourceUnavailable" | "TestWeakened" | "ArtifactChanged" | "ArtifactDiverged" | "EnvironmentDrift" | "RunnerUntrusted" | "EvidenceMismatch" | "TestsFailed" | "TestsFlaky" | "NoPatchControlFailed" | "VerifierDisagreement" | "VerifierLimited" | "JudgeUnparseable" | "BudgetExhausted" | "SubmissionBudgetExhausted" | "Stale" | "Superseded" | "PolicyBlock" | "CannotComplete" | "Disputed" | "LegacyRecord";

export type FindingSeverity = "P0" | "P1" | "P2" | "P3";

export type AcceptanceDecider = "Gate" | "UserOverride" | "ManualReconciliation";

export type InboxKind = "approval" | "attention" | "acceptance" | "notification";

export type BudgetThreshold = "normal" | "half" | "near_limit" | "exhausted";

export type MemoryCandidateState = "Proposed" | "Promoted" | "Discarded" | "Invalidated";

export type CompileStrategy = "C1" | "C2_ReFold" | "C3_SCH";

export type CompileItemState = "Fresh" | "Patched" | "Suppressed" | "Failed" | "Unknown";

export type DetailKind = "return_view" | "handoff" | "approval" | "evidence" | "plan_diff" | "fact" | "budget" | "compile_report" | "audit" | "receipt";

export type PreviewRequest = {
  kind: "text";
  max_bytes: number;
} | {
  kind: "diff";
  max_bytes: number;
} | {
  kind: "image";
  max_dimension: number;
} | {
  kind: "pdf";
  max_pages: number;
};

export type PreviewResponse = {
  kind: "text";
  content: string;
  truncated: boolean;
} | {
  kind: "diff";
  hunks: Array<string>;
  truncated: boolean;
} | {
  kind: "image";
  bytes_ref: string;
  width: number;
  height: number;
} | {
  kind: "pdf";
  pages: number;
  bytes_ref: string;
} | {
  kind: "too_large";
  limit: number;
  actual: number;
} | {
  kind: "unsupported";
  reason: string;
};

export type DetailView = {
  kind: "return_view";
  data: ReturnView;
} | {
  kind: "handoff";
  data: HandoffPacket;
} | {
  kind: "approval";
  data: ApprovalRequest;
} | {
  kind: "evidence";
  data: EvidencePreview;
} | {
  kind: "plan_diff";
  data: PlanDiff;
} | {
  kind: "fact";
  data: FactVersion;
} | {
  kind: "budget";
  data: BudgetSnapshot;
} | {
  kind: "compile_report";
  data: CompileReport;
} | {
  kind: "audit";
  data: unknown;
} | {
  kind: "receipt";
  data: Receipt;
};

export type InboxListResponse = InboxList | NotModified;

export type InboxCountsResponse = InboxListCounts | NotModified;

export type DetailReadResponse = DetailRead | NotModified;

export type LinkResolution = "Valid" | "Superseded" | "Expired" | "Forbidden" | "NotFound";

export type AcceptanceKey = {
  work_uid: string;
  run_id: string;
  submission_seq: number;
  epoch: number;
  criteria_version: number;
  criteria_hash: string;
  base: string;
  head: string;
  artifact_digest: string;
  test_source_hash: string;
  env: string;
  runner_id: string;
  verifier_id?: string;
  policy_version: number;
  hash_scheme: string;
};

export type WorkCommandRequest = {
  work_uid: string;
  command: WorkCommand;
  expected_revision?: number | null;
  expected_owner_epoch?: number | null;
  expected_graph_rev?: number | null;
  graph_hash?: string | null;
  acceptance_key?: AcceptanceKey | null;
  expected_focus_epoch?: number | null;
  expected_repair_generation?: number | null;
  payload: unknown;
  idempotency_key: string;
};

export type CommandAccepted = {
  command_id: string;
  state: WriteState;
  server_time_ms: number;
  trace_id: string;
};

export type PromptAttachment = {
  attachment_ref: string;
  media_type: string;
};

export type SessionPrompt = {
  session_id?: string | null;
  text: string;
  attachments: Array<PromptAttachment>;
  expected_focus_epoch: number;
  idempotency_key: string;
};

export type PromptAccepted = {
  turn_id: string;
  accepted_seq: number;
  server_time_ms: number;
  trace_id: string;
};

export type SessionCompact = {
  session_id?: string;
  expected_focus_epoch: number;
  idempotency_key: string;
  custom_instructions?: string;
};

export type SessionCompacted = {
  summary: string;
  tokens_before: number;
  estimated_tokens_after: number | null;
};

export type SessionHandoff = {
  session_id?: string;
  expected_focus_epoch: number;
  idempotency_key: string;
  work_uid?: string;
};

export type SessionHandoffResult = {
  handoff: HandoffPacket;
};

export type SessionInterrupt = {
  session_id: string;
  idempotency_key: string;
};

export type ApprovalBinding = {
  approval_id: string;
  work_uid: string;
  run_id: string;
  tool_call_id: string;
  attempt: number;
  owner_epoch: number;
  tool_fingerprint: string;
  args_digest: string;
  resource_scope_digest: string;
  policy_hash: string;
  policy_seq: number;
  grant_id: string | null;
  principal_id: string;
  agent_chain: Array<string>;
  binding_version: number;
  request_digest: string;
};

export type SecretUse = {
  purpose: string;
  scope: string;
};

export type ApprovalPayload = {
  size: number;
  truncated: boolean;
  full_ref?: string | null;
  pages: number;
};

export type GrantPreview = {
  resource_scope: Array<string>;
  expires_at_ms: number;
};

export type StandingGrant = {
  grant_id: string;
  principal_id: string;
  scope: GrantPreview;
};

export type RecoveryProposal = {
  action: RecoveryAction;
  reversibility: Reversibility;
  scope: Array<string>;
  confirmations: number;
  message_key: string;
  message_args: Array<string>;
};

export type ApprovalRequest = {
  binding: ApprovalBinding;
  status: ApprovalState | (string & {});
  decision_seq: number;
  deadline_at_ms: number;
  risk: RiskLevel | (string & {});
  message_key: string;
  message_args: Array<string>;
  reversibility: Reversibility | (string & {});
  affected_resources: Array<string>;
  payload: ApprovalPayload;
  secret_uses: Array<SecretUse>;
  grant_preview?: GrantPreview | null;
  actions: Array<ApprovalDecision>;
  legacy_user_rule?: string | null;
  recovery: Array<RecoveryProposal>;
};

export type ApprovalDecide = {
  approval_id: string;
  decision_seq: number;
  decision: ApprovalDecision;
  scope?: GrantPreview | null;
  reason?: string | null;
  idempotency_key?: string | null;
};

export type ApprovalDecided = {
  approval_id: string;
  decision: ApprovalDecision;
  decision_seq: number;
  decided_by: string;
  decided_at_ms: number;
};

export type ApprovalCas = {
  approval_id: string;
  status: ApprovalState;
  decision_seq: number;
};

export type ApprovalBatchItem = {
  approval_id: string;
  decision_seq: number;
};

export type ApprovalDecideBatch = {
  items: Array<ApprovalBatchItem>;
  reason: string;
  idempotency_key?: string | null;
};

export type ApprovalBatchOutcome = {
  approval_id: string;
  result?: ApprovalCas | null;
  error?: ProtocolError | null;
};

export type ApprovalRevokeGrant = {
  grant_id: string;
  idempotency_key?: string | null;
};

export type GrantRevoked = {
  effective_at_ms: number;
};

export type ApprovalGrantRevoked = {
  grant_id: string;
  effective_at_ms: number;
};

export type FocusUse = {
  work_uid: string;
  expected_focus_epoch: number;
  idempotency_key?: string | null;
};

export type FocusRenew = {
  expected_focus_epoch: number;
  idempotency_key?: string | null;
};

export type FocusRelease = {
  expected_focus_epoch: number;
  idempotency_key?: string | null;
};

export type FocusReleased = {
  released: true;
  focus_epoch: number;
};

export type AttentionClaim = {
  request_id: string;
  claim_epoch?: number | null;
  idempotency_key?: string | null;
};

export type AttentionClaimed = {
  claim_epoch: number;
  expires_at_ms: number;
};

export type AttentionResponse = {
  request_id: string;
  claim_epoch: number;
  outcome: AttentionOutcome;
  answer?: string | null;
  idempotency_key?: string | null;
};

export type AttentionTimeout = {
  request_id: string;
  claim_epoch?: number | null;
  idempotency_key?: string | null;
};

export type InboxRead = {
  ids: Array<string>;
  dedup_key?: string | null;
  idempotency_key?: string | null;
};

export type InboxAck = {
  ids: Array<string>;
  dedup_key?: string | null;
  idempotency_key?: string | null;
};

export type NotifyAck = {
  id: string;
  fact: NotificationFact;
  idempotency_key?: string | null;
};

export type ReadReceipt = {
  receipt_id: string;
  client_id: string;
  read_at_ms: number;
};

export type Accepted = {
  accepted: true;
};

export type Interrupted = {
  interrupt_seq: number;
};

export type InboxReadResult = {
  unread_count: number;
};

export type AttentionAnswered = {
  outcome: AttentionOutcome;
};

export type AttentionTimedOut = {
  default_action: AttentionOutcome;
};

export type AttentionAsk = {
  request_id: string;
  message_key: string;
  message_args: Array<string>;
  deadline_at_ms: number;
};

export type ExtensionUiRequest = {
  method: string;
  message_key: string;
  message_args: Array<MessageArg>;
};

export type ExtensionUiResponse = {
  cancelled: boolean;
  value?: unknown | null;
};

export type Request = {
  v: 1;
  id: string;
  method: string;
  params: Record<string, unknown>;
};

export type ResultResponse = {
  v: 1;
  id: string;
  result: unknown;
};

export type ErrorResponse = {
  v: 1;
  id: string;
  error: ProtocolError;
};

export type EventEnvelope = {
  v: 1;
  schema_version: number;
  kind: EventKind;
  type: string;
  work_uid: string;
  contract_hash: string;
  revision: number;
  owner_epoch: number;
  seq: number;
  watermark: number;
  origin: string;
  ids: Array<string>;
  invalidates: Array<string>;
  evidence_refs: Array<string>;
  payload: unknown;
  trace_id: string;
};

export type ProtocolError = {
  code: ErrorCode;
  message_key: string;
  message_args: Array<MessageArg>;
  retryable: boolean;
  data?: unknown;
};

export type SuggestedAction = {
  command: string;
  label_key: string;
};

export type UiError = {
  state: UiState;
  reason: string;
  message_key: string;
  message_args: Array<MessageArg>;
  doc_url?: string | null;
  trace_id: string;
  retry_after_ms?: number | null;
  suggested_action?: SuggestedAction | null;
};

export type FocusSlot = {
  work_uid: string;
  focus_epoch: number;
  owner_client_id: string;
  lease_expires_at_ms: number;
};

export type FocusCandidate = {
  work_uid: string;
  reference: string;
};

export type InboxCounts = {
  receipt: number;
  failure: number;
  needs_user: number;
  approval: number;
  unread: number;
};

export type RunTerminal = {
  state: RunState | (string & {});
  terminal?: TerminalOutcome | (string & {});
};

export type SpecTestConflict = {
  frozen_clause_refs: Array<string>;
  reproduction_evidence_refs: Array<string>;
};

export type AcceptanceView = {
  verdict?: Verdict | (string & {}) | null;
  gate_outcome?: GateOutcome | (string & {}) | null;
  spec_test_conflict?: SpecTestConflict;
};

export type BudgetSummary = {
  used_micro_usd: number;
  limit_micro_usd?: number | null;
};

export type AttentionSummary = {
  blocking: number;
  open: number;
};

export type DynamicRouting = {
  strategy: RoutingStrategy | (string & {});
  fallback_reason?: string | null;
};

export type LocalRepair = {
  scope: Array<string>;
  generation: number;
};

export type WaitForEdge = {
  waiting_on: string;
  blocked: string;
};

export type DeadlockDetected = {
  wait_for_cycle: Array<WaitForEdge>;
};

export type FailureEvent = {
  probe_id: string;
  observed_at_ms: number;
  message_key: string;
  message_args: Array<string>;
  evidence_refs: Array<string>;
};

export type WorkForegroundView = {
  work_uid: string;
  header_revision: number;
  lifecycle: WorkLifecycle | (string & {});
  run_terminal: RunTerminal;
  last_receipt_status: ReceiptStatus | (string & {}) | null;
  acceptance: AcceptanceView;
  budget_summary: BudgetSummary;
  attention_summary: AttentionSummary;
  timeline_cursor: string;
  as_of_seq: number;
  incomplete: boolean;
  routing?: DynamicRouting;
  local_repair?: LocalRepair;
  deadlock_detected?: DeadlockDetected;
  failure_event?: FailureEvent;
};

export type ForegroundSnapshot = {
  schema_version: number;
  session_id: string;
  watermark_seq: number;
  focus: FocusResolution;
  candidates: Array<FocusCandidate>;
  inbox_counts: InboxCounts;
  work_views: Array<WorkForegroundView>;
  incomplete: boolean;
};

export type FocusChanged = {
  focus: FocusResolution;
  candidates: Array<FocusCandidate>;
};

export type EntryAppended = {
  entry_ids: Array<string>;
  timeline_cursor: string;
  work_view?: WorkForegroundView | null;
};

export type InboxAdded = {
  item: InboxItem;
  counts: InboxCounts;
};

export type InboxReadEvent = {
  id: string;
  counts: InboxCounts;
};

export type ReceiptStatusChanged = {
  receipt_id: string;
  status: ReceiptStatus | (string & {}) | null;
};

export type DeltaEvent = {
  work_uid: string;
  contract_hash?: string;
  seq: number;
  at_ms?: number;
  ids?: Array<string>;
  invalidates?: Array<string>;
  evidence_refs?: Array<string>;
  type: string;
  payload: unknown;
};

export type ForegroundDelta = {
  from_seq: number;
  to_seq: number;
  events: Array<DeltaEvent>;
};

export type Heartbeat = {
  last_seq: number;
  server_time_ms: number;
};

export type Overflow = {
  dropped_from_seq: number;
  resnapshot_required: true;
  snapshot_ref: string;
};

export type VersionRange = {
  min: number;
  max: number;
};

export type ClientHello = {
  purpose: ClientPurpose;
  locale?: string | null;
};

export type HelloRequest = {
  protocol: VersionRange;
  protocol_schema?: VersionRange | null;
  client: ClientHello;
  features?: Array<string>;
  token?: string | null;
  limits?: RequestedLimits | null;
};

export type TtlBounds = {
  min: number;
  default: number;
  max: number;
};

export type EventRetention = {
  max_events: number;
  max_age_ms: number;
};

export type PreviewLimits = {
  text: number;
  page: number;
  diff: number;
};

export type Limits = {
  max_line_bytes: number;
  max_in_flight: number;
  heartbeat_ms: number;
  approval_ttl_ms: TtlBounds;
  event_retention: EventRetention;
  attachment_bytes: number;
  diff_bytes: number;
  snapshot_max_works: number;
  delta_max_events: number;
  delta_max_bytes: number;
  preview: PreviewLimits;
};

export type RequestedLimits = {
  max_line_bytes?: number | null;
  max_in_flight?: number | null;
  heartbeat_ms?: number | null;
  approval_ttl_ms?: TtlBounds | null;
};

export type ServerIdentity = {
  name: string;
  version: string;
  build: string;
};

export type ClientIdentity = {
  client_id: string;
  principal_id: string;
  tenant_id?: string;
  purpose: ClientPurpose;
  expires_at_ms?: number | null;
};

export type HelloResponse = {
  protocol: number;
  protocol_schema: 3;
  schema_version: 3;
  work_ledger_schema: number;
  server: ServerIdentity;
  identity: ClientIdentity;
  features: Array<string>;
  capabilities: Array<Capability>;
  locale: string;
  limits: Limits;
  effective_limits: Limits;
  server_time_ms: number;
  last_seq: number;
  ack_watermark: number;
  session_id: string;
  watermark_seq: number;
  legacy_projection: false;
  storage_epoch?: StorageEpoch;
};

export type StorageEpoch = {
  epoch: number;
};

export type LegacyLimits = {
  max_line_bytes: number;
  max_in_flight: number;
  heartbeat_ms: number;
  approval_ttl_ms: number;
};

export type LegacyHelloResponse = {
  protocol: number;
  server: ServerIdentity;
  limits: LegacyLimits;
  schema_version: 1;
  legacy_projection: true;
};

export type AuthStatus = {
  schema_version: number;
  work_ledger_schema: number;
  identity: ClientIdentity;
  external_oauth?: ConnectorState;
};

export type AuthRevoke = {
  client_id: string;
};

export type AuthRenewed = {
  expires_at_ms: number;
};

export type ConfigSet = {
  scope: string;
  key: string;
  value: unknown;
  expected_version?: number | null;
};

export type ConfigGet = {
  scope?: string | null;
  key?: string | null;
};

export type ConfigResponse = {
  schema_version: number;
  work_ledger_schema: number;
  version: number;
  values: Record<string, unknown>;
};

export type ConfigChanged = {
  scope: string;
  key: string;
  version: number;
};

export type VersionApplied = {
  version: number;
};

export type ServerRevoked = {
  client_id: string;
};

export type Shutdown = {
  reason: string;
};

export type SubscribeParams = {
  session_id: string;
  since?: number | null;
};

export type SessionAck = {
  seq: number;
};

export type ReadParams = {
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type WorkReadParams = {
  work_uid: string;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type ReceiptReadParams = {
  work_uid: string;
  receipt_id: string;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type ReceiptsListParams = {
  work_uid: string;
  status?: ReceiptStatus | null;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type FactsListParams = {
  work_uid: string;
  state?: FactState | null;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type MemoryCandidatesParams = {
  work_uid: string;
  state?: MemoryCandidateState | null;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type CompileReadParams = {
  work_uid: string;
  run_id: string;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type PageMeta = {
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
};

export type NotModified = {
  not_modified: true;
  as_of_seq: number;
  etag: string;
};

export type MustNotChange = {
  constraint_id: string;
  intent_revision: number;
  change: MustNotChangeKind | (string & {});
  constraint?: string | null;
};

export type GoalContract = {
  objective: string;
  intent_revision: number;
  must_not: Array<MustNotChange>;
};

export type WorkHeader = {
  work_uid: string;
  revision: number;
  owner_epoch: number;
  contract_hash: string;
  lifecycle: WorkLifecycle | (string & {});
  reference: string;
  goal_contract: GoalContract;
};

export type PlanNodeView = {
  node_id: string;
  title: string;
  state: PlanNodeState | (string & {});
  prerequisites: Array<string>;
  child_work_uid?: string | null;
};

export type ProgressView = {
  completed: number;
  total: number;
  blocked: number;
};

export type PlanFrontier = {
  work_uid: string;
  graph_rev: number;
  graph_hash: string;
  nodes: Array<PlanNodeView>;
  progress: ProgressView;
};

export type PlanDiffParams = {
  work_uid: string;
  from_revision: number;
  to_revision: number;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type PlanDiff = {
  from_revision: number;
  to_revision: number;
  added: Array<PlanNodeView>;
  removed: Array<string>;
  changed: Array<PlanNodeView>;
  truncated: boolean;
  summary_ref?: string | null;
};

export type DecisionRecord = {
  decision_id: string;
  work_uid: string;
  round: number;
  reason_code: string;
  selected_refs: Array<string>;
  evidence_refs: Array<string>;
  decided_at_ms: number;
};

export type Receipt = {
  receipt_id: string;
  work_uid: string;
  run_id: string;
  status: ReceiptStatus | (string & {});
  objective: string;
  summary: string;
  artifact_refs: Array<string>;
  evidence_refs: Array<string>;
  unknowns: Array<string>;
  limitations: Array<string>;
  started_at_ms: number;
  finished_at_ms: number;
};

export type EvidenceHandle = {
  evidence_id: string;
  status: EvidenceStatus | (string & {});
  observed_version: string;
  source_version: string;
  verdict: EvidenceVerdict | (string & {});
};

export type EvidencePreviewParams = {
  work_uid: string;
  evidence_id: string;
  view: PreviewRequest;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type EvidencePreview = {
  evidence: EvidenceHandle;
  preview?: PreviewResponse | null;
};

export type FactVersion = {
  fact_id: string;
  version: number;
  state: FactState | (string & {});
  needs_review: boolean;
  evidence_refs: Array<string>;
};

export type AcceptanceFinding = {
  severity: FindingSeverity | (string & {});
  message_key: string;
  message_args: Array<string>;
  evidence_refs: Array<string>;
};

export type AcceptanceSnapshot = {
  acceptance_key?: AcceptanceKey | null;
  verdict?: Verdict | (string & {}) | null;
  gate_outcome?: GateOutcome | (string & {}) | null;
  spec_test_conflict?: SpecTestConflict;
  tested_sha?: string | null;
  accepted_sha?: string | null;
  reasons: Array<AcceptanceReason | (string & {})>;
  findings: Array<AcceptanceFinding>;
  decider?: AcceptanceDecider | (string & {}) | null;
  deadline_at_ms?: number | null;
};

export type InboxItem = {
  id: string;
  work_uid: string;
  kind: InboxKind | (string & {});
  dedup_key: string;
  message_key: string;
  message_args: Array<string>;
  read: boolean;
  acknowledged: boolean;
  detail_id: string;
};

export type InboxReadParams = {
  kind?: InboxKind | null;
  read?: boolean | null;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type InboxList = {
  items: Array<InboxItem>;
  counts: InboxCounts;
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
};

export type InboxListCounts = {
  counts: InboxCounts;
  as_of_seq: number;
  etag: string;
};

export type BudgetNode = {
  budget_id: string;
  used_micro_usd: number;
  limit_micro_usd?: number | null;
  threshold: BudgetThreshold | (string & {});
  children: Array<BudgetNode>;
};

export type BudgetSnapshot = {
  work_uid: string;
  root: BudgetNode;
};

export type MemoryCandidate = {
  candidate_id: string;
  state: MemoryCandidateState | (string & {});
  source_refs: Array<string>;
  trust_label: string;
  summary_ref: string;
};

export type PortfolioParams = {
  principal_id?: string | null;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type WorkRelation = {
  source_work_uid: string;
  target_work_uid: string;
  relation: string;
};

export type SubPmSummary = {
  work_uid: string;
  lifecycle: WorkLifecycle | (string & {});
  output_ref?: string | null;
};

export type SubPmTree = {
  work_uid: string;
  children: Array<SubPmSummary>;
};

export type ConcordCounts = {
  fresh: number;
  patched: number;
  suppressed: number;
};

export type InvalidationCounts = {
  checked: number;
  invalidated: number;
};

export type CompileItem = {
  id: string;
  state: CompileItemState | (string & {});
  reason?: string | null;
};

export type CompileReport = {
  work_uid: string;
  run_id: string;
  strategy: CompileStrategy | (string & {});
  cached_input_tokens: number;
  uncached_input_tokens: number;
  thinking_reserve: number;
  concord: ConcordCounts;
  invalidation_counts: InvalidationCounts;
  items: Array<CompileItem>;
  attestation_ref?: string | null;
};

export type ReturnWorkRef = {
  work_uid: string;
  evidence_staleness: Array<EvidenceHandle>;
};

export type ReturnView = {
  work: ReturnWorkRef;
  objective: string;
  acceptance: Array<AcceptanceSnapshot>;
  last_decision?: DecisionRecord | null;
  unseen_receipts: Array<Receipt>;
  stale_facts: Array<FactVersion>;
  generated_at_ms: number;
};

export type HandoffPacket = {
  state: string;
  severity: FindingSeverity | (string & {});
  summary: string;
  completed: Array<string>;
  outstanding: Array<string>;
  risks: Array<string>;
  unknowns: Array<string>;
  next_steps: Array<string>;
  evidence: Array<EvidenceHandle>;
  assumptions: Array<string>;
  do_nothing?: string | null;
  source_version: string;
};

export type DetailReadParams = {
  kind: DetailKind;
  id: string;
  view?: PreviewRequest | null;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type DetailRead = {
  view: DetailView;
  as_of_seq: number;
  source_version: string;
};

export type SessionHeader = {
  session_id: string;
  name?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
};

export type SessionReadParams = {
  session_id: string;
  limit?: number | null;
  cursor?: string | null;
  etag?: string | null;
  as_of_seq?: number | null;
};

export type SessionMessage = {
  entry_id: string;
  timestamp_ms: number;
  message: unknown;
};

export type DeepLink = {
  work_uid: string;
  run_id: string;
  notification_id?: string | null;
  attention_id?: string | null;
  version?: string | null;
  as_of_seq?: number | null;
};

export type WorkHeaderResponse = {
  view: WorkHeader;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type PlanFrontierResponse = {
  view: PlanFrontier;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type PlanDiffResponse = {
  view: PlanDiff;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type ReceiptsListResponse = {
  items: Array<Receipt>;
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
} | NotModified;

export type ReceiptResponse = {
  view: Receipt;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type EvidencePreviewResponse = {
  view: EvidencePreview;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type AcceptanceResponse = {
  view: AcceptanceSnapshot;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type DecisionsListResponse = {
  items: Array<DecisionRecord>;
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
} | NotModified;

export type FactsListResponse = {
  items: Array<FactVersion>;
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
} | NotModified;

export type BudgetResponse = {
  view: BudgetSnapshot;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type CompileReportResponse = {
  view: CompileReport;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type SubPmTreeResponse = {
  view: SubPmTree;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type HandoffResponse = {
  view: HandoffPacket;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type ReturnViewResponse = {
  view: ReturnView;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type MemoryCandidatesResponse = {
  items: Array<MemoryCandidate>;
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
} | NotModified;

export type PortfolioResponse = {
  items: Array<WorkRelation>;
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
} | NotModified;

export type SessionsListResponse = {
  items: Array<SessionHeader>;
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
} | NotModified;

export type SessionGetResponse = {
  view: SessionHeader;
  as_of_seq: number;
  etag: string;
} | NotModified;

export type SessionMessagesResponse = {
  items: Array<SessionMessage>;
  as_of_seq: number;
  etag: string;
  next_cursor?: string | null;
} | NotModified;

export type EmptyParams = Record<string, unknown>;

export type LegacyParams = Record<string, unknown>;

export type LegacyResult = unknown;

export type ApprovalBatchResults = Array<ApprovalBatchOutcome>;

export type FocusResolution = {
  resolution: "none";
} | {
  resolution: "applied";
  work_uid: string;
  focus_epoch: number;
  owner_client_id: string;
  lease_expires_at_ms: number;
} | {
  resolution: "required";
} | {
  resolution: "repair_required";
  repair_reason: string;
} | {
  resolution: string;
};

export type SessionRecover = {
  session_id: string;
  action: string;
  expected_focus_epoch: number;
  expected_last_message: string;
  idempotency_key: string;
};

export type SessionRecoverResult = {
  accepted: boolean;
  action: string;
  has_images: boolean;
  applied: boolean;
  turn_id?: string;
  draft?: string;
  last_message?: string;
};

export interface ProtocolMethods {
  "work.header": { request: WorkReadParams; response: WorkHeaderResponse; };
  "plan.frontier": { request: WorkReadParams; response: PlanFrontierResponse; };
  "plan.diff": { request: PlanDiffParams; response: PlanDiffResponse; };
  "receipts.list": { request: ReceiptsListParams; response: ReceiptsListResponse; };
  "receipts.get": { request: ReceiptReadParams; response: ReceiptResponse; };
  "evidence.preview": { request: EvidencePreviewParams; response: EvidencePreviewResponse; };
  "acceptance.get": { request: WorkReadParams; response: AcceptanceResponse; };
  "decisions.list": { request: WorkReadParams; response: DecisionsListResponse; };
  "facts.list": { request: FactsListParams; response: FactsListResponse; };
  "budget.get": { request: WorkReadParams; response: BudgetResponse; };
  "compile.report": { request: CompileReadParams; response: CompileReportResponse; };
  "sub_pm.tree": { request: WorkReadParams; response: SubPmTreeResponse; };
  "handoff.get": { request: WorkReadParams; response: HandoffResponse; };
  "return_view.get": { request: WorkReadParams; response: ReturnViewResponse; };
  "inbox.list": { request: InboxReadParams; response: InboxListResponse; };
  "inbox.list.counts": { request: ReadParams; response: InboxCountsResponse; };
  "memory_candidates.list": { request: MemoryCandidatesParams; response: MemoryCandidatesResponse; };
  "portfolio.list": { request: PortfolioParams; response: PortfolioResponse; };
  "detail.read": { request: DetailReadParams; response: DetailReadResponse; };
  "hello": { request: HelloRequest; response: NegotiatedHello; };
  "sessions.list": { request: ReadParams; response: SessionsListResponse; };
  "sessions.get": { request: SessionReadParams; response: SessionGetResponse; };
  "sessions.messages": { request: SessionReadParams; response: SessionMessagesResponse; };
  "sessions.subscribe": { request: SubscribeParams; response: Accepted; };
  "session.ack": { request: SessionAck; response: Accepted; };
  "foreground.snapshot": { request: EmptyParams; response: ForegroundSnapshot; };
  "config.get": { request: ConfigGet; response: ConfigResponse; };
  "auth.status": { request: EmptyParams; response: AuthStatus; };
  "auth.renew": { request: EmptyParams; response: AuthRenewed; };
  "auth.revoke": { request: AuthRevoke; response: Accepted; };
  "config.set": { request: ConfigSet; response: VersionApplied; };
  "session.prompt": { request: SessionPrompt; response: PromptAccepted; };
  "session.compact": { request: SessionCompact; response: SessionCompacted; };
  "session.handoff": { request: SessionHandoff; response: SessionHandoffResult; };
  "session.interrupt": { request: SessionInterrupt; response: Interrupted; };
  "work.command": { request: WorkCommandRequest; response: CommandAccepted; };
  "focus.use": { request: FocusUse; response: FocusSlot; };
  "focus.renew": { request: FocusRenew; response: FocusSlot; };
  "focus.release": { request: FocusRelease; response: FocusReleased; };
  "approval.decide": { request: ApprovalDecide; response: ApprovalCas; };
  "approval.decide_batch": { request: ApprovalDecideBatch; response: ApprovalBatchResults; };
  "approval.revoke_grant": { request: ApprovalRevokeGrant; response: GrantRevoked; };
  "attention.claim": { request: AttentionClaim; response: AttentionClaimed; };
  "attention.response": { request: AttentionResponse; response: AttentionAnswered; };
  "attention.timeout": { request: AttentionTimeout; response: AttentionTimedOut; };
  "inbox.read": { request: InboxRead; response: InboxReadResult; };
  "inbox.ack": { request: InboxAck; response: InboxReadResult; };
  "notify.ack": { request: NotifyAck; response: Accepted; };
  "shutdown": { request: Shutdown; response: Accepted; };
  "approval.request": { request: ApprovalRequest; response: ApprovalDecide; };
  "attention.ask": { request: AttentionAsk; response: AttentionResponse; };
  "extension.ui.request": { request: ExtensionUiRequest; response: ExtensionUiResponse; };
  "abort": { request: LegacyParams; response: LegacyResult; };
  "abort_bash": { request: LegacyParams; response: LegacyResult; };
  "abort_retry": { request: LegacyParams; response: LegacyResult; };
  "bash": { request: LegacyParams; response: LegacyResult; };
  "clear_queue": { request: LegacyParams; response: LegacyResult; };
  "clone": { request: LegacyParams; response: LegacyResult; };
  "compact": { request: LegacyParams; response: LegacyResult; };
  "cycle_model": { request: LegacyParams; response: LegacyResult; };
  "cycle_thinking_level": { request: LegacyParams; response: LegacyResult; };
  "export_html": { request: LegacyParams; response: LegacyResult; };
  "follow_up": { request: LegacyParams; response: LegacyResult; };
  "fork": { request: LegacyParams; response: LegacyResult; };
  "get_available_models": { request: LegacyParams; response: LegacyResult; };
  "get_available_thinking_levels": { request: LegacyParams; response: LegacyResult; };
  "get_commands": { request: LegacyParams; response: LegacyResult; };
  "get_entries": { request: LegacyParams; response: LegacyResult; };
  "get_fork_messages": { request: LegacyParams; response: LegacyResult; };
  "get_last_assistant_text": { request: LegacyParams; response: LegacyResult; };
  "get_messages": { request: LegacyParams; response: LegacyResult; };
  "get_session_stats": { request: LegacyParams; response: LegacyResult; };
  "get_state": { request: LegacyParams; response: LegacyResult; };
  "get_tree": { request: LegacyParams; response: LegacyResult; };
  "new_session": { request: LegacyParams; response: LegacyResult; };
  "prompt": { request: LegacyParams; response: LegacyResult; };
  "set_auto_compaction": { request: LegacyParams; response: LegacyResult; };
  "set_auto_retry": { request: LegacyParams; response: LegacyResult; };
  "set_follow_up_mode": { request: LegacyParams; response: LegacyResult; };
  "set_model": { request: LegacyParams; response: LegacyResult; };
  "set_session_name": { request: LegacyParams; response: LegacyResult; };
  "set_steering_mode": { request: LegacyParams; response: LegacyResult; };
  "set_thinking_level": { request: LegacyParams; response: LegacyResult; };
  "steer": { request: LegacyParams; response: LegacyResult; };
  "switch_session": { request: LegacyParams; response: LegacyResult; };
  "work.approval_capability": { request: LegacyParams; response: LegacyResult; };
  "work.approvals": { request: LegacyParams; response: LegacyResult; };
  "work.approve": { request: LegacyParams; response: LegacyResult; };
  "work.deny": { request: LegacyParams; response: LegacyResult; };
  "work.verify": { request: LegacyParams; response: LegacyResult; };
  "work.accept": { request: LegacyParams; response: LegacyResult; };
  "work.reject": { request: LegacyParams; response: LegacyResult; };
  "work.graph": { request: LegacyParams; response: LegacyResult; };
  "work.list": { request: LegacyParams; response: LegacyResult; };
  "work.get": { request: LegacyParams; response: LegacyResult; };
  "finish_work_verification": { request: LegacyParams; response: LegacyResult; };
  "extension_ui_response": { request: LegacyParams; response: LegacyResult; };
  "list_checkpoints": { request: LegacyParams; response: LegacyResult; };
  "preview_checkpoint": { request: LegacyParams; response: LegacyResult; };
  "restore_checkpoint": { request: LegacyParams; response: LegacyResult; };
  "session.recover": { request: SessionRecover; response: SessionRecoverResult; };
}

export interface ProtocolEvents {
  "foreground.snapshot": { payload: ForegroundSnapshot; };
  "foreground.delta": { payload: ForegroundDelta; };
  "server.connected": { payload: Heartbeat; };
  "server.heartbeat": { payload: Heartbeat; };
  "overflow": { payload: Overflow; };
  "config.changed": { payload: ConfigChanged; };
  "client.revoked": { payload: ServerRevoked; };
  "work.routing_changed": { payload: DynamicRouting; };
  "work.local_repair": { payload: LocalRepair; };
  "work.deadlock_detected": { payload: DeadlockDetected; };
  "work.failure_event": { payload: FailureEvent; };
  "approval.requested": { payload: ApprovalRequest; };
  "approval.decided": { payload: ApprovalDecided; };
  "approval.expired": { payload: ApprovalCas; };
  "approval.grant_revoked": { payload: ApprovalGrantRevoked; };
  "approval.invalidated": { payload: ApprovalCas; };
  "approval.superseded": { payload: ApprovalCas; };
  "approval.execution_started": { payload: ApprovalCas; };
  "approval.execution_result": { payload: ApprovalCas; };
  "acceptance.submitted": { payload: AcceptanceSnapshot; };
  "acceptance.verdict": { payload: AcceptanceSnapshot; };
  "acceptance.decided": { payload: AcceptanceSnapshot; };
  "acceptance.reconciled": { payload: AcceptanceSnapshot; };
  "acceptance.superseded": { payload: AcceptanceSnapshot; };
}

export interface ForegroundEvents {
  "focus_changed": { payload: FocusChanged; };
  "entry_appended": { payload: EntryAppended; };
  "inbox_added": { payload: InboxAdded; };
  "inbox_read": { payload: InboxReadEvent; };
  "receipt_status_changed": { payload: ReceiptStatusChanged; };
}

export type ProtocolMethod = keyof ProtocolMethods;
export type ProtocolEventType = keyof ProtocolEvents;
export type RequestFor<M extends ProtocolMethod> = Omit<Request, "method" | "params"> & {
  method: M;
  params: ProtocolMethods[M]["request"];
};
export type ResponseFor<M extends ProtocolMethod> = (Omit<ResultResponse, "result"> & { result: ProtocolMethods[M]["response"] }) | ErrorResponse;
export type EventFor<E extends ProtocolEventType> = Omit<EventEnvelope, "type" | "payload"> & {
  type: E;
  payload: ProtocolEvents[E]["payload"];
};
