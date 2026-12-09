//! Writes server diagnostics to stderr using the configured log format.

use std::fmt;

/// Write one CLI diagnostic to stderr, keeping stdout exclusive to protocol output.
pub(crate) fn stderr_line(message: fmt::Arguments<'_>) {
    eprintln!("{message}");
}
