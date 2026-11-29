use kiana_session_core::work_protocol::{
    WireState,
    envelope::Request,
    errors::ErrorCode,
    partitions::{CompileItemState, CompileReadParams, CompileReport},
};

use super::{
    governance::COMPILE_DEFERRED,
    i18n::{Locale, MessageKey as Key, append_line, display_ref, state_key},
    request,
};

/// A compile failure is supplied by the caller, independently of a read failure.
pub enum CompileReportView<'a> {
    Report {
        report: &'a CompileReport,
        version: Option<&'a str>,
    },
    CompileFailed,
    Unknown,
    Deferred,
}

impl CompileReportView<'_> {
    pub fn read(id: &str, params: &CompileReadParams) -> Result<Request, ErrorCode> {
        request(id, "compile.report", params)
    }

    pub fn render(&self, locale: Locale) -> String {
        let Self::Report { report, version } = self else {
            return match self {
                Self::CompileFailed => locale.text(Key::CompileNotSent),
                Self::Deferred => COMPILE_DEFERRED.render(locale),
                _ => locale.text(Key::Unknown),
            };
        };
        let strategy = match &report.strategy {
            WireState::Known(strategy) => strategy.as_str(),
            WireState::UnsupportedState(_) => return locale.text(Key::Unsupported),
        };
        let mut output = String::new();
        append_line(
            &mut output,
            &locale.format(Key::CompileStrategy, &[strategy]),
        );
        append_line(
            &mut output,
            &locale.format(
                Key::CompileTokens,
                &[
                    &report.cached_input_tokens.to_string(),
                    &report.uncached_input_tokens.to_string(),
                    &report.thinking_reserve.to_string(),
                ],
            ),
        );
        append_line(
            &mut output,
            &locale.format(
                Key::CompileConcord,
                &[
                    &report.concord.fresh.to_string(),
                    &report.concord.patched.to_string(),
                    &report.concord.suppressed.to_string(),
                ],
            ),
        );
        append_line(
            &mut output,
            &locale.format(
                Key::CompileInvalidation,
                &[
                    &report.invalidation_counts.checked.to_string(),
                    &report.invalidation_counts.invalidated.to_string(),
                ],
            ),
        );
        let unknown = locale.text(Key::Unknown);
        let attestation = report.attestation_ref.as_deref().map(display_ref);
        let version = version.map(display_ref);
        append_line(
            &mut output,
            &locale.format(
                Key::CompileAttestation,
                &[attestation
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&unknown)],
            ),
        );
        append_line(
            &mut output,
            &locale.format(
                Key::CompileVersion,
                &[version
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&unknown)],
            ),
        );
        for item in &report.items {
            let state = match &item.state {
                WireState::Known(state) => {
                    locale.text(state_key("CompileItemState", state.as_str()))
                }
                WireState::UnsupportedState(_) => locale.text(Key::Unsupported),
            };
            // The free-form reason is not a safe source of compile metadata.
            append_line(
                &mut output,
                &locale.format(Key::CompileItem, &[&display_ref(&item.id), &state]),
            );
        }
        if report
            .items
            .iter()
            .any(|item| item.state == WireState::Known(CompileItemState::Failed))
        {
            append_line(&mut output, &locale.text(Key::CompileNotSent));
        }
        output
    }
}
