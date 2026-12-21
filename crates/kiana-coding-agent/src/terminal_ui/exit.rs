//! The exit transcript contains conversation text only. Prompts, reasoning,
//! local notices, tool output, attachments and unsent drafts stay private.
use kiana_session::AgentSession;
use std::path::Path;

pub(crate) fn output<'a>(
    session: &AgentSession,
    work: Option<&str>,
    messages: impl Iterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut out = String::new();
    let enabled = session
        .settings_manager()
        .get_settings()
        .ui
        .and_then(|ui| ui.exit_transcript)
        .unwrap_or_default();
    if enabled {
        for (who, body) in messages {
            if !body.trim().is_empty() {
                out.push_str(who);
                out.push_str(" · ");
                out.push_str(&super::clean(body));
                out.push('\n');
            }
        }
    }
    if let Some(command) = work {
        out.push_str(&format!("继续这次会话：{command}\n"));
    } else if let Some(path) = session.session_file().filter(|p| Path::new(p).is_file()) {
        let multiple = Path::new(&path)
            .parent()
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .is_some_and(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
                    .take(2)
                    .count()
                    > 1
            });
        let id = session.session_id();
        if multiple && !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            out.push_str(&format!("继续这次会话：kiana --session {id}\n"));
        } else {
            out.push_str("继续这次会话：kiana -c\n");
        }
    } else if session.session_file().is_none() {
        out.push_str("临时会话未保存。\n");
    }
    out
}
