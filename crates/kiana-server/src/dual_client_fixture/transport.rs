//! Manages the in-memory daemon transport for the two-client fixture.

use super::*;

impl DualClientFixture {
    /// 在当前 LocalSet 上启动真实回环服务。
    pub async fn start(workspace: &Path, rounds: u32) -> io::Result<Self> {
        Self::start_with_listener(
            workspace,
            rounds,
            Some(TcpListener::bind("127.0.0.1:0").await?),
        )
        .await
    }

    /// Creates a fixture that exposes the daemon without binding a socket.
    #[doc(hidden)]
    pub async fn start_in_memory(workspace: &Path, rounds: u32) -> io::Result<Self> {
        Self::start_with_listener(workspace, rounds, None).await
    }

    /// Borrows the fixture daemon when started without a listener.
    #[doc(hidden)]
    pub fn injected_server(&self) -> Option<&DaemonServer> {
        self.injected.as_ref()
    }

    pub(super) fn serve_fixture(
        listener: Option<TcpListener>,
        session: AgentSession,
        cases: Vec<Value>,
    ) -> io::Result<Self> {
        let address = listener
            .as_ref()
            .map(TcpListener::local_addr)
            .transpose()?
            .unwrap_or_else(|| ([127, 0, 0, 1], 30000).into());
        let daemon = DaemonServer::new(EventFeed::new(), DaemonConfig::default())
            .with_live_control(
                DaemonControlOptions {
                    serve_control: true,
                    ..Default::default()
                },
                Arc::new(SystemClock),
                LiveAdapter::new(session.clone()),
            );
        let data = json!({
            "endpoint": format!("http://{address}/rpc"),
            "tokens": {
                "tui": daemon.register_local_client(ClientPurpose::Tui),
                "desktop": daemon.register_local_client(ClientPurpose::Desktop),
            },
            "release_focus_between_rounds": true,
            "rounds": cases,
        });
        let (server, injected) = match listener {
            Some(listener) => (Some(tokio::spawn(daemon.serve(listener))), None),
            None => (None, Some(daemon)),
        };
        Ok(Self {
            data,
            server,
            injected,
            session,
        })
    }

    /// Aborts and joins the serving task when the fixture started a listener.
    pub async fn stop(mut self) -> io::Result<()> {
        let Some(server) = &mut self.server else {
            return Ok(());
        };
        server.abort();
        match server.await {
            Err(error) if error.is_cancelled() => Ok(()),
            result => result?,
        }
    }
}
