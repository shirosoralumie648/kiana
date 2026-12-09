use super::{
    Arc, McpClient, McpServerConnection, McpTransportError, stderr_tail, take_registered_stdio,
};

impl McpServerConnection {
    /// `connectOnce` 里 `try { ... }` 的部分：调用传输工厂并在失败时抓取 stderr 尾部。
    pub(super) async fn setup_client(
        &self,
        client: &Arc<McpClient>,
    ) -> Result<(), McpTransportError> {
        // 工厂每轮尝试调用一次；stdio 传输若来自本模块的注册表，在此 take 出来。
        let create = self.inner.create_transport.clone();
        let entry = self.entry.clone();
        let cwd = self.inner.cwd.clone();
        let auth = self.inner.auth_provider.clone();
        let (transport, stdio) = tokio::task::spawn_blocking(move || {
            let transport = create(&entry, &cwd, auth);
            let stdio = take_registered_stdio(&transport);
            (transport, stdio)
        })
        .await
        .map_err(|error| {
            McpTransportError::new(format!("Cannot prepare MCP transport: {error}"))
        })?;
        let result = self
            .setup_connected_client(client, &transport, stdio.as_ref())
            .await;
        if result.is_err()
            && let Some(stdio) = &stdio
        {
            // TS 在 catch 里对任何失败（initialize、tools/list、setup 检查）都抓 stderr 尾部。
            self.set_stderr_tail(stderr_tail(&stdio.stderr()));
        }
        result
    }
}
