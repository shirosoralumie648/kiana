//! A launch-scoped local editor. Runtime diagnostics never contain private
//! facts. Reading facts requires a separate request, and changing them
//! requires the displayed desk revision as well as the local file version.
use super::*;
use kiana_session::personal_home::{AgendaEdit, ReportStyle};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    Agenda {
        revision: u64,
        version: u32,
        change: AgendaEdit,
    },
    Preferences {
        revision: u64,
        version: u64,
        report: ReportStyle,
        inbox: u8,
    },
    Remember {
        revision: u64,
        version: u64,
        topic: String,
        text: String,
        days: Option<u16>,
    },
    Forget {
        revision: u64,
        version: u64,
        topic: String,
    },
}

impl Edit {
    fn revision(&self) -> u64 {
        match self {
            Self::Agenda { revision, .. }
            | Self::Preferences { revision, .. }
            | Self::Remember { revision, .. }
            | Self::Forget { revision, .. } => *revision,
        }
    }
}

impl Desk {
    pub(super) fn settings(&self) -> Response<ServerBody> {
        let Ok(Some(profile)) = self.session.personal_pm_identity() else {
            return text_response(StatusCode::CONFLICT, "desk unavailable");
        };
        if !self.session.on_pm_home()
            || self
                .editor
                .as_ref()
                .is_some_and(|owner| *owner != profile.profile_id)
        {
            return text_response(StatusCode::CONFLICT, "refresh desk");
        }
        json_status(
            StatusCode::OK,
            &json!({
                "runtime":kiana_session::readonly_commands::runtime_snapshot(&self.session),
                "preferences":profile.preferences,
                "revision":self.conversation.borrow().revision(),
                "editable":self.editor.is_some(),
            }),
        )
    }

    pub(super) fn memory(&self) -> Response<ServerBody> {
        let Some(owner) = &self.editor else {
            return text_response(StatusCode::NOT_FOUND, "editor disabled");
        };
        match self.session.desk_memory(owner) {
            Ok(value) => json_status(StatusCode::OK, &value),
            Err(_) => text_response(StatusCode::CONFLICT, "memory unavailable"),
        }
    }

    pub(super) fn agenda(&self) -> Response<ServerBody> {
        let Some(owner) = &self.editor else {
            return text_response(StatusCode::NOT_FOUND, "editor disabled");
        };
        match self.session.desk_agenda(owner) {
            Ok(value) => json_status(StatusCode::OK, &value),
            Err(_) => text_response(StatusCode::CONFLICT, "agenda unavailable"),
        }
    }

    pub(super) fn edit_settings(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Some(owner) = &self.editor else {
            return text_response(StatusCode::NOT_FOUND, "editor disabled");
        };
        let Ok(edit) = serde_json::from_slice::<Edit>(bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "invalid settings");
        };
        let mut chat = self.conversation.borrow_mut();
        if !chat.idle_at(edit.revision())
            || self.session.is_streaming()
            || self.session.is_compacting()
            || self.shutdown.is_cancelled()
        {
            return text_response(StatusCode::CONFLICT, "refresh desk");
        }
        let result = match edit {
            Edit::Agenda {
                version, change, ..
            } => self.session.edit_desk_agenda(owner, version, change),
            Edit::Preferences {
                version,
                report,
                inbox,
                ..
            } => self
                .session
                .edit_desk_preferences(owner, version, report, inbox),
            Edit::Remember {
                version,
                topic,
                text,
                days,
                ..
            } => self
                .session
                .edit_desk_memory(owner, version, &topic, Some((&text, days))),
            Edit::Forget { version, topic, .. } => {
                self.session.edit_desk_memory(owner, version, &topic, None)
            }
        };
        if result.is_err() {
            return text_response(StatusCode::CONFLICT, "check input and refresh settings");
        }
        chat.client_changed();
        json_status(StatusCode::OK, &json!({"revision":chat.revision()}))
    }
}
