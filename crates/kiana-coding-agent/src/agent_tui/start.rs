//! Opening a session into the terminal UI.

use super::*;

impl Ui {
    pub(super) async fn start(
        session: AgentSession,
        rpc: &mut Rpc,
        opts: Launch,
        can_return_to_desk: bool,
    ) -> io::Result<Self> {
        // Wait until the session RPC has installed extension UI and event handlers.
        let mut updates = Vec::new();
        let resources = rpc
            .call_observing(json!({"type":"get_commands"}), |event| updates.push(event))
            .await?;
        let mut ui = Ui::new(session, opts, can_return_to_desk);
        ui.session.prewarm_background_transport();
        ui.session.maybe_emit_recap();
        if let Some(text) = ui.session.take_pending_background_notice() {
            ui.background_notice_shown = true;
            ui.feed.note(false, text);
            ui.session.acknowledge_background_model_notice();
        }
        ui.resources = commands::resources(&resources);
        ui.show_interruption();
        ui.restore_goal();
        for update in updates {
            ui.feed.extension_update(&update);
        }
        if !ui.work
            && ui.draft.text.is_empty()
            && ui.feed.empty()
            && readonly_commands::selected_model_id(&ui.session).is_none()
            && model_catalog::available(&ui.session).is_empty()
            && !kiana_core::config::is_offline_mode_enabled()
            && !ui.session.settings_manager().load_policy().read_only
            && !ui
                .session
                .settings_manager()
                .load_policy()
                .skip_user_project_local
            && let Err(reason) = ui.add_upstream()
        {
            ui.notice = reason;
        }
        if ui.notice.is_empty() && !ui.extension_keys.notice().is_empty() {
            ui.notice = ui.extension_keys.notice().to_owned();
        }
        Ok(ui)
    }
}
