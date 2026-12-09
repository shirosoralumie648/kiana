//! System-1 routing and read-only advice. The caller owns inference and Work mutations.

use std::collections::{BTreeSet, VecDeque};

use kiana_json::js_object::stringify;
use serde::{Deserialize, Serialize};

pub const MAX_ROUTING_ALPHA: f64 = 0.01;
pub const READ_ONLY_CONFIDENCE: f64 = 0.75;
pub const FAST_LLM_MAX_TOKENS: usize = 256;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateEventKind {
    #[default]
    UserMessage,
    SubagentBatchCompleted,
    FileDrift,
    TimerTick,
}

/// The host supplies compact portfolio and tail summaries for a single inference request.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionGateInput {
    pub event_kind: GateEventKind,
    pub incoming_text: String,
    pub active_work_id: Option<String>,
    pub portfolio_summary: Vec<PortfolioWork>,
    pub workbench_metrics: WorkbenchMetrics,
    pub recent_tail_turns: Vec<RecentTailTurn>,
}

impl DecisionGateInput {
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_value(self).map(|value| stringify(&value))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortfolioWork {
    pub work_id: String,
    pub title: String,
    pub state: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkbenchMetrics {
    pub workbench_tokens: usize,
    pub epoch_delta_tokens: usize,
    pub epoch_turns: usize,
    pub evicted_stale_facts_count: usize,
    pub recent_tool_error_streak: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentTailTurn {
    pub role: String,
    pub summary: String,
}

/// All four inference heads arrive together. Their scores alone grant no write authority.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionGateOutput {
    pub work_routing: WorkRouting,
    pub memory_recall: MemoryRecall,
    pub workbench_epoch: WorkbenchEpoch,
    pub anomaly_guard: AnomalyGuard,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkRouting {
    pub action: RoutingAction,
    pub candidates: Vec<WorkCandidate>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingAction {
    #[default]
    Stay,
    SwitchExisting,
    CreateNew,
    MetaChat,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkCandidate {
    pub work_id: String,
    pub score: f64,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryRecall {
    pub level: RecallLevel,
    pub focus_facets: Vec<String>,
    pub confidence: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecallLevel {
    #[default]
    None,
    CompactBrief,
    Deep,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkbenchEpoch {
    pub should_rematerialize: bool,
    pub reason: EpochReason,
    pub confidence: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpochReason {
    WorkSwitched,
    EvictedStaleFacts,
    HardBloat,
    Milestone,
    #[default]
    None,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnomalyGuard {
    pub state: AnomalyState,
    pub confidence: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnomalyState {
    #[default]
    Normal,
    LoopDetected,
    SubagentConflict,
    RiskyAction,
}

/// Backend adapters supply typed results to the same scope guard.
pub trait DecisionGateBackend {
    fn predict(&self, input: &DecisionGateInput) -> DecisionGateOutput;

    fn is_calibrated(&self) -> bool {
        self.calibration_authority().is_some()
    }

    #[doc(hidden)]
    fn calibration_authority(&self) -> Option<calibration::Jev> {
        None
    }
}

mod calibration {
    pub struct Jev(pub(super) ());
}

/// `predict` supplies the four heads from one native Jev inference. The caller owns
/// transport and keeps separate calibration windows for different score distributions.
pub struct JevBackend<F>(F);

impl<F> JevBackend<F> {
    pub fn new(predict: F) -> Self {
        Self(predict)
    }
}

impl<F: Fn(&DecisionGateInput) -> DecisionGateOutput> DecisionGateBackend for JevBackend<F> {
    fn predict(&self, input: &DecisionGateInput) -> DecisionGateOutput {
        (self.0)(input)
    }

    fn calibration_authority(&self) -> Option<calibration::Jev> {
        Some(calibration::Jev(()))
    }
}

/// The caller configures Flash inference with thinking off, a strict output schema,
/// and at most [`FAST_LLM_MAX_TOKENS`] output tokens before supplying the typed result.
pub struct FastLlmBackend<F>(F);

impl<F> FastLlmBackend<F> {
    pub fn new(predict: F) -> Self {
        Self(predict)
    }
}

impl<F: Fn(&DecisionGateInput) -> DecisionGateOutput> DecisionGateBackend for FastLlmBackend<F> {
    fn predict(&self, input: &DecisionGateInput) -> DecisionGateOutput {
        (self.0)(input)
    }
}

/// Use with [`DecisionGate`] to recognize explicit commands without model inference.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeterministicOnlyBackend {}

impl DecisionGateBackend for DeterministicOnlyBackend {
    fn predict(&self, _: &DecisionGateInput) -> DecisionGateOutput {
        DecisionGateOutput::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedbackObservation {
    ExplicitConfirmed,
    ExplicitCorrected,
    CensoredSilence,
}

/// The original prediction's score for the explicitly observed true label, or zero if absent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalibrationSample {
    pub true_label_score: f64,
}

/// Rolling split-conformal calibration over explicitly observed labels. The nominal
/// alpha applies under exchangeability and does not establish coverage under arbitrary drift.
#[derive(Debug, Clone)]
pub struct OnlineConformalCalibrator {
    alpha: f64,
    window_capacity: usize,
    nonconformity: VecDeque<f64>,
}

impl Default for OnlineConformalCalibrator {
    fn default() -> Self {
        Self::new(MAX_ROUTING_ALPHA, 256)
    }
}

impl OnlineConformalCalibrator {
    pub fn new(alpha: f64, window_capacity: usize) -> Self {
        let alpha = if alpha.is_finite() {
            alpha.clamp(0.0, MAX_ROUTING_ALPHA)
        } else {
            0.0
        };
        Self {
            alpha,
            window_capacity,
            nonconformity: VecDeque::new(),
        }
    }

    pub fn sample_count(&self) -> usize {
        self.nonconformity.len()
    }

    /// Return whether this observation entered the calibration window.
    pub fn record_feedback(
        &mut self,
        sample: CalibrationSample,
        observation: FeedbackObservation,
    ) -> bool {
        if observation == FeedbackObservation::CensoredSilence
            || !is_probability(sample.true_label_score)
            || self.window_capacity == 0
        {
            return false;
        }
        if self.nonconformity.len() == self.window_capacity {
            self.nonconformity.pop_front();
        }
        self.nonconformity.push_back(1.0 - sample.true_label_score);
        true
    }

    /// With insufficient labels the conformal bound is infinite and all valid
    /// candidates remain possible. The scope guard also requires a finite bound.
    pub fn conformal_prediction_set(&self, candidates: &[WorkCandidate]) -> Vec<WorkCandidate> {
        prediction_set_at(candidates, self.quantile())
    }

    fn quantile(&self) -> Option<f64> {
        let count = self.nonconformity.len();
        // Equivalent to ceil((n+1)*(1-alpha)) without subtracting a small alpha from 1.
        let skipped_ranks = ((count + 1) as f64 * self.alpha).floor() as usize;
        if skipped_ranks == 0 {
            return None;
        }
        let mut scores: Vec<_> = self.nonconformity.iter().copied().collect();
        Some(
            *scores
                .select_nth_unstable_by(count - skipped_ranks, f64::total_cmp)
                .1,
        )
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub enum RoutingOutcome {
    #[default]
    Stay,
    MetaChat,
    /// The host's existing command parser validates and executes the explicit request.
    ExplicitWorkCommand {
        command: String,
    },
    /// A target absent from the request portfolio is a proposed new Work ID.
    AutoSwitch {
        work_id: String,
        l1_echo: String,
    },
    AbstainWithHints {
        candidates: Vec<WorkCandidate>,
    },
}

impl RoutingOutcome {
    pub fn gate_hints(&self) -> Option<String> {
        let Self::AbstainWithHints { candidates } = self else {
            return None;
        };
        let json = stringify(&serde_json::json!({ "candidates": candidates }));
        let escaped = json.replace('<', "\\u003c").replace('>', "\\u003e");
        Some(format!("<gate-hints>{escaped}</gate-hints>"))
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct DecisionGateDecision {
    pub work_routing: RoutingOutcome,
    pub memory_recall: Option<MemoryRecall>,
    pub workbench_epoch: WorkbenchEpoch,
    pub anomaly_guard: Option<AnomalyGuard>,
}

pub struct DecisionGate<B> {
    backend: B,
    calibrator: OnlineConformalCalibrator,
}

impl<B: DecisionGateBackend> DecisionGate<B> {
    pub fn new(backend: B, calibrator: OnlineConformalCalibrator) -> Self {
        Self {
            backend,
            calibrator,
        }
    }

    pub fn record_feedback(
        &mut self,
        sample: CalibrationSample,
        observation: FeedbackObservation,
    ) -> bool {
        self.calibrator.record_feedback(sample, observation)
    }

    pub fn evaluate(&self, input: &DecisionGateInput) -> DecisionGateDecision {
        let text = input.incoming_text.trim();
        if input.event_kind == GateEventKind::UserMessage
            && text.split_whitespace().next() == Some("/work")
        {
            return DecisionGateDecision {
                work_routing: RoutingOutcome::ExplicitWorkCommand {
                    command: text.to_owned(),
                },
                ..DecisionGateDecision::default()
            };
        }
        let output = self.backend.predict(input);
        let work_routing = self.route(input, output.work_routing);
        let workbench_epoch = match (&work_routing, output.workbench_epoch.reason) {
            (RoutingOutcome::AutoSwitch { .. }, _) => WorkbenchEpoch {
                should_rematerialize: true,
                reason: EpochReason::WorkSwitched,
                confidence: 1.0,
            },
            (_, EpochReason::WorkSwitched) => WorkbenchEpoch::default(),
            _ => output.workbench_epoch,
        };
        DecisionGateDecision {
            work_routing,
            memory_recall: (output.memory_recall.level != RecallLevel::None
                && permits_read_only(output.memory_recall.confidence))
            .then_some(output.memory_recall),
            workbench_epoch,
            anomaly_guard: (output.anomaly_guard.state != AnomalyState::Normal
                && permits_read_only(output.anomaly_guard.confidence))
            .then_some(output.anomaly_guard),
        }
    }

    fn route(&self, input: &DecisionGateInput, routing: WorkRouting) -> RoutingOutcome {
        match routing.action {
            RoutingAction::Stay => return RoutingOutcome::Stay,
            RoutingAction::MetaChat => return RoutingOutcome::MetaChat,
            RoutingAction::SwitchExisting | RoutingAction::CreateNew => {}
        }
        if !self.backend.is_calibrated() || self.backend.calibration_authority().is_none() {
            let candidates = if valid_candidates(&routing.candidates) {
                routing.candidates
            } else {
                Vec::new()
            };
            return RoutingOutcome::AbstainWithHints { candidates };
        }

        let quantile = self.calibrator.quantile();
        let candidates = prediction_set_at(&routing.candidates, quantile);
        let [candidate] = candidates.as_slice() else {
            return RoutingOutcome::AbstainWithHints { candidates };
        };
        let work = input
            .portfolio_summary
            .iter()
            .find(|work| work.work_id == candidate.work_id);
        if quantile.is_none() || (routing.action == RoutingAction::SwitchExisting) != work.is_some()
        {
            return RoutingOutcome::AbstainWithHints { candidates };
        }
        if input.active_work_id.as_ref() == Some(&candidate.work_id) {
            return RoutingOutcome::Stay;
        }
        let title = work.map_or("", |work| work.title.as_str());
        let label = echo_label(&format!("{} {title}", candidate.work_id));
        RoutingOutcome::AutoSwitch {
            work_id: candidate.work_id.clone(),
            l1_echo: format!("[当前项目: {label}]"),
        }
    }
}

fn prediction_set_at(candidates: &[WorkCandidate], quantile: Option<f64>) -> Vec<WorkCandidate> {
    if !valid_candidates(candidates) {
        return Vec::new();
    }
    candidates
        .iter()
        .filter(|candidate| quantile.is_none_or(|cutoff| 1.0 - candidate.score <= cutoff))
        .cloned()
        .collect()
}

fn valid_candidates(candidates: &[WorkCandidate]) -> bool {
    let mut ids = BTreeSet::new();
    candidates.iter().all(|candidate| {
        !candidate.work_id.trim().is_empty()
            && is_probability(candidate.score)
            && ids.insert(candidate.work_id.as_str())
    })
}

fn is_probability(value: f64) -> bool {
    (0.0..=1.0).contains(&value)
}

fn permits_read_only(confidence: f64) -> bool {
    (READ_ONLY_CONFIDENCE..=1.0).contains(&confidence)
}

fn echo_label(label: &str) -> String {
    label
        .chars()
        .map(|character| match character {
            '[' => '［',
            ']' => '］',
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => ' ',
            other if other.is_control() => ' ',
            other => other,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
