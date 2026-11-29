use std::collections::HashSet;

use kiana_session_core::work_protocol::{
    WireState,
    envelope::Request,
    errors::ErrorCode,
    partitions::{EvidenceStatus, HandoffPacket, WorkReadParams},
};
use kiana_tui::sanitizer::sanitize_single_line;
use serde_json::Value;

use super::{
    i18n::{Locale, MessageKey as Key, display_ref},
    request,
};

pub const HANDOFF_READ_SECONDS: u64 = 60;

pub struct HandoffView<'a>(&'a HandoffPacket);

impl<'a> HandoffView<'a> {
    pub fn read(id: &str, params: &WorkReadParams) -> Result<Request, ErrorCode> {
        request(id, "handoff.get", params)
    }

    pub fn new(packet: &'a HandoffPacket) -> Result<Self, ErrorCode> {
        let substantive = |value: &str| !sanitize_single_line(value).trim().is_empty();
        let evidence = packet
            .evidence
            .iter()
            .filter(|handle| {
                handle.status == WireState::Known(EvidenceStatus::Available)
                    && !display_ref(&handle.evidence_id).is_empty()
                    && substantive(&handle.observed_version)
                    && handle.source_version == packet.source_version
            })
            .map(|handle| &handle.evidence_id)
            .collect::<HashSet<_>>();
        if !substantive(&packet.summary)
            || !substantive(&packet.state)
            || display_ref(&packet.source_version).trim().is_empty()
            || packet
                .do_nothing
                .as_deref()
                .is_none_or(|value| !substantive(value))
            || !packet.unknowns.iter().all(|value| substantive(value))
            || !packet.completed.iter().all(|value| substantive(value))
            || packet.completed.len() > evidence.len()
        {
            return Err(ErrorCode::HandoffIncomplete);
        }
        Ok(Self(packet))
    }

    /// The five sections are a view of the packet, with no synthesized content.
    pub fn sections(&self, locale: Locale) -> [Vec<String>; 5] {
        let packet = self.0;
        let unsupported = locale.text(Key::Unsupported);
        let severity = match &packet.severity {
            WireState::Known(severity) => severity.as_str(),
            WireState::UnsupportedState(_) => &unsupported,
        };
        let map =
            |key, lines: &'a [String]| lines.iter().map(move |line| locale.format(key, &[line]));
        let status = vec![locale.format(
            Key::HandoffStatus,
            &[
                &packet.state,
                severity,
                &display_ref(&packet.source_version),
            ],
        )];
        let summary = vec![
            locale.text(Key::HandoffSummary),
            sanitize_single_line(&packet.summary),
        ];
        let mut work = vec![locale.text(Key::HandoffDone)];
        work.extend(map(Key::HandoffCompleted, &packet.completed));
        work.extend(map(Key::HandoffOutstanding, &packet.outstanding));
        work.extend(packet.evidence.iter().map(|handle| {
            locale.format(
                Key::HandoffEvidence,
                &[
                    &display_ref(&handle.evidence_id),
                    &display_ref(&handle.observed_version),
                    &display_ref(&handle.source_version),
                ],
            )
        }));
        let mut risks = vec![locale.text(Key::HandoffRisks)];
        risks.extend(map(Key::HandoffRisk, &packet.risks));
        risks.extend(map(Key::HandoffUnknown, &packet.unknowns));
        risks.extend(map(Key::HandoffAssumption, &packet.assumptions));
        let mut next = vec![locale.text(Key::HandoffNext)];
        next.extend(
            packet
                .next_steps
                .iter()
                .map(|line| sanitize_single_line(line)),
        );
        next.push(locale.format(
            Key::HandoffDoNothing,
            &[packet.do_nothing.as_deref().unwrap_or_default()],
        ));
        [status, summary, work, risks, next]
    }

    pub fn render(&self, locale: Locale) -> String {
        self.sections(locale)
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Decode the shared packet and map missing fields to the handoff error.
pub fn decode_handoff(value: Value) -> Result<HandoffPacket, ErrorCode> {
    let packet = serde_json::from_value(value).map_err(|_| ErrorCode::HandoffIncomplete)?;
    HandoffView::new(&packet)?;
    Ok(packet)
}
