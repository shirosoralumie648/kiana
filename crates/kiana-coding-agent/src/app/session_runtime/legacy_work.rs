//! Apply the legacy Work owner check before the SDK can recover any records.
use super::*;
use crate::sessions_cli::legacy_work::{LEGACY_CONFLICT, ambiguous_owners};
use kiana_session::continuity::ContinuityOptions;

pub(super) fn prepare_continuity(
    captures: &CreateRuntimeCaptures,
    agent_dir: &str,
    settings: &SettingsManager,
    manager: &SessionManager,
) -> Option<ContinuityOptions> {
    let continuity_default = if captures.parsed.ephemeral
        || captures.parsed.no_session
        || captures.parsed.remote.is_some()
    {
        None
    } else {
        default_interactive_continuity(
            captures.app_mode,
            captures.parsed.serve
                || captures.parsed.application == Some(crate::cli::args::Application::Work),
            captures.parsed.help,
            captures.parsed.list_models.is_some(),
            Path::new(agent_dir),
        )
    };
    let Some(file) = manager.get_session_file() else {
        return continuity_default;
    };
    let configured = settings.get_settings().raw("continuity");
    let effective = if configured.is_some() {
        ContinuityOptions::from_settings(configured.as_ref())
    } else {
        ContinuityOptions::from_env().or_else(|| continuity_default.clone())
    };
    let Some(options) = effective
        .map(ContinuityOptions::with_env_overrides)
        .filter(|o| o.work)
    else {
        return continuity_default;
    };
    let header = manager.get_header_json();
    let custom = crate::app::resolve_session_dir(captures.parsed.session_dir.as_deref(), settings);
    let dirs = std::iter::once(Path::new(manager.get_session_dir()))
        .chain(custom.as_deref().map(Path::new));
    let warning = match ambiguous_owners(
        Path::new(agent_dir),
        dirs,
        [(manager.get_session_id(), &header, Some(Path::new(file)))],
    ) {
        Ok(ambiguous) if ambiguous.is_empty() => return continuity_default,
        Ok(_) => LEGACY_CONFLICT,
        Err(_) => "Cannot verify legacy Work ownership. Work is disabled for this session.",
    };
    // A session override also suppresses the SDK's environment fallback. Keep
    // unrelated continuity features and the user's persisted settings intact.
    settings.push_session_layer(serde_json::json!({
        "continuity": {
            "dir": options.state_dir,
            "execution": options.execution,
            "checkpoints": options.checkpoints,
            "background": options.background,
            "work": false,
            "acceptance": false
        }
    }));
    captures
        .output
        .write_line_stderr(&format!("Warning: {warning}"));
    None
}
