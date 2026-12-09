//! Failures reported while building or executing a compaction request.

use std::fmt;

use crate::compaction::pipeline::PipelineError;
use crate::compaction::ptl::CONTEXT_TOO_LONG;

/// Compaction failure with diagnostic details retained for callers.
///
/// Display text explains the failure and gives the user a recovery action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionError {
    /// The model reported a failure while generating the summary.
    SummarizationFailed {
        label: String,
        message: Option<String>,
    },
    /// The summary input still overflowed after reducing the request window.
    ContextOverflow { label: String, message: String },
    /// The model reached its output limit before finishing the summary.
    TokenCap { label: String },
    /// A structured summary lost the clear source language of the user turns.
    SummaryLanguageChanged { label: String },
    /// The model returned a tool call in place of a summary.
    ToolCallAttempted { label: String },
    /// The first conversation entry to retain lacks a usable ID.
    FirstKeptEntryMissing,
    /// The conversation could not be safely split for compaction.
    UnsafeHistory(PipelineError),
    /// The summary request could not obtain a routing session ID.
    SessionIdUnavailable(String),
    /// The provider stream failed before returning a response.
    StreamFailed { message: String },
}

impl fmt::Display for CompactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (reason, next, label) = match self {
            Self::SummarizationFailed { label, .. } => (
                "The model could not finish the summary.",
                "Try /compact again or use /model to switch models.",
                Some(label),
            ),
            Self::ContextOverflow { .. } => {
                return write!(
                    f,
                    "Your conversation history is unchanged. {CONTEXT_TOO_LONG}"
                );
            }
            Self::TokenCap { label } => (
                "The summary was too long for the model to finish.",
                "Try /compact keep only the current task and constraints, or switch models with /model.",
                Some(label),
            ),
            Self::SummaryLanguageChanged { label } => (
                "The model summary lost the conversation's source language.",
                "Try /compact again or use /model to switch models.",
                Some(label),
            ),
            Self::ToolCallAttempted { label } => (
                "The model tried to use a tool while writing the summary.",
                "Try /compact again.",
                Some(label),
            ),
            Self::FirstKeptEntryMissing => (
                "Kiana could not locate the message needed to resume this conversation.",
                "Run /export to save a copy, then /new to continue in a new conversation.",
                None,
            ),
            Self::UnsafeHistory(error) => return fmt::Display::fmt(error, f),
            Self::SessionIdUnavailable(_) => (
                "Kiana could not start a request for the summary.",
                "Try again or run /new to continue in a new conversation.",
                None,
            ),
            Self::StreamFailed { .. } => (
                "The request to the summary model failed.",
                "Try again or use /model to switch models.",
                None,
            ),
        };
        let next = if label.is_some_and(|label| label == "Branch summarization") {
            "Run /tree again and choose No summary to switch branches."
        } else {
            next
        };
        write!(f, "Your conversation history is unchanged. {reason} {next}")
    }
}

impl std::error::Error for CompactionError {}
