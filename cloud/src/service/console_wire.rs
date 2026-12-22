//! The public browser bootstrap response. Keep the browser declaration in sync
//! with scripts/console-types.mjs, which reads the fields below.
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountStatus {
    pub account_id: String,
    pub device_id: Option<String>,
    pub expires_at: u64,
}
