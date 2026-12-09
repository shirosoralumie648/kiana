//! Byte-stable messages exposed by the existing RPC and print interfaces.
//!
//! The templates are protocol data. Keep their wording and line endings stable
//! for clients matching the legacy runtime's error and warning output.

use crate::logging::stderr_line;

pub(crate) enum NullishReceiver {
    Null,
    Undefined,
}

pub(crate) fn property_access_error(receiver: NullishReceiver, property: &str) -> String {
    let receiver = match receiver {
        NullishReceiver::Null => "null",
        NullishReceiver::Undefined => "undefined",
    };
    format!(
        include_str!("legacy_output/property_access.txt"),
        receiver, property
    )
}

pub(crate) fn write_timeout_warning(name: &str, message: &str, include_hint: bool) {
    let hint = if include_hint {
        "\n(Use `node --trace-warnings ...` to show where the warning was created)"
    } else {
        ""
    };
    stderr_line(format_args!(
        include_str!("legacy_output/timeout_warning.txt"),
        std::process::id(),
        name,
        message,
        hint
    ));
}
