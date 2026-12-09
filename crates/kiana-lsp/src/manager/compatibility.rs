//! Adapts legacy language-server accessors to the managed client lifecycle.

use std::path::Path;
use std::rc::Rc;

use tokio_util::sync::CancellationToken;

use crate::{LspClient, LspError};

use super::LspServerManager;

impl LspServerManager {
    /// Returns a client through the existing single-threaded API.
    ///
    /// Use [Self::client_for_file_shared] to share a client across threads.
    pub async fn client_for_file(
        &self,
        path: &Path,
        cancellation: &CancellationToken,
    ) -> Result<Rc<LspClient>, LspError> {
        let client = self.client_for_file_shared(path, cancellation).await?;
        Ok(Rc::new(client.as_ref().clone()))
    }
}
