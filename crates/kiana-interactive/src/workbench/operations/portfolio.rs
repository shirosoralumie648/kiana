use std::collections::BTreeMap;

use kiana_session_core::work_protocol::{
    envelope::Request,
    errors::ErrorCode,
    partitions::{PortfolioParams, ReadPage, WorkRelation},
};

use super::{
    governance::PORTFOLIO_DEFERRED,
    i18n::{Locale, MessageKey as Key, append_line, display_ref},
    request,
};

/// A partition read error reported by the host alongside a partial projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadGap<'a> {
    pub partition: &'a str,
    pub code: ErrorCode,
}

pub enum PortfolioView<'a> {
    Deferred,
    ReadGap(ErrorCode),
    Page {
        page: &'a ReadPage<WorkRelation>,
        watermarks: BTreeMap<&'a str, u64>,
        computed_at_ms: Option<u64>,
        incomplete: Vec<ReadGap<'a>>,
    },
}

impl PortfolioView<'_> {
    pub fn read(id: &str, params: &PortfolioParams) -> Result<Request, ErrorCode> {
        if params.principal_id.is_some() {
            return Err(ErrorCode::CapabilityDenied);
        }
        request(id, "portfolio.list", params)
    }

    pub fn read_error(error: ErrorCode) -> Self {
        if error == ErrorCode::FeatureDeferred {
            Self::Deferred
        } else {
            Self::ReadGap(error)
        }
    }

    pub fn render(&self, locale: Locale) -> String {
        let mut output = String::new();
        append_line(&mut output, &locale.text(Key::Portfolio));
        match self {
            Self::Deferred => append_line(&mut output, &PORTFOLIO_DEFERRED.render(locale)),
            Self::ReadGap(error) => {
                append_line(&mut output, &locale.format(Key::ReadGap, &[error.as_str()]))
            }
            Self::Page {
                page,
                watermarks,
                computed_at_ms,
                incomplete,
            } => {
                append_line(
                    &mut output,
                    &locale.format(
                        Key::PortfolioWatermark,
                        &["portfolio.list", &page.meta.as_of_seq.to_string()],
                    ),
                );
                for (&partition, watermark) in watermarks {
                    append_line(
                        &mut output,
                        &locale.format(
                            Key::PortfolioWatermark,
                            &[&display_ref(partition), &watermark.to_string()],
                        ),
                    );
                }
                let computed =
                    computed_at_ms.map_or_else(|| locale.text(Key::Unknown), |ms| ms.to_string());
                append_line(
                    &mut output,
                    &locale.format(Key::PortfolioComputed, &[&computed]),
                );
                for gap in incomplete {
                    append_line(
                        &mut output,
                        &locale.format(
                            Key::ReadGap,
                            &[&format!(
                                "{} · {}",
                                display_ref(gap.partition),
                                gap.code.as_str()
                            )],
                        ),
                    );
                }
                for relation in &page.items {
                    append_line(
                        &mut output,
                        &locale.format(
                            Key::PortfolioRelation,
                            &[
                                &display_ref(&relation.source_work_uid),
                                &display_ref(&relation.target_work_uid),
                                &display_ref(&relation.relation),
                            ],
                        ),
                    );
                }
                if incomplete.is_empty() && page.items.is_empty() && page.meta.next_cursor.is_none()
                {
                    append_line(&mut output, &locale.text(Key::Empty));
                }
                append_line(
                    &mut output,
                    &locale.format(Key::PortfolioPin, &[&PORTFOLIO_DEFERRED.render(locale)]),
                );
            }
        }
        output
    }
}
