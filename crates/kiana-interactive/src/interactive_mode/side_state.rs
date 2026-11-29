/// Editor state to restore when returning to the main conversation.
pub(crate) struct SideUiState {
    pub(super) parent_session_id: String,
    pub(super) parent_draft: String,
}
