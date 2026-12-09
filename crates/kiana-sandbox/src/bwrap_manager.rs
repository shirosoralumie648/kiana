//! Linux managed transport integration for both manager spawn paths.

use crate::{
    NetworkPolicy, SandboxCommand, SandboxError, SandboxManager, SpawnOptions, bwrap, seccomp,
    spawn,
};

impl SandboxManager {
    pub(super) fn prepare_bubblewrap(
        &self,
        command: &mut SandboxCommand,
        options: &mut SpawnOptions,
    ) -> Result<
        (
            std::os::fd::OwnedFd,
            spawn::SpawnAttachments,
            Option<bwrap::proxy_transport::ProxyTransport>,
        ),
        SandboxError,
    > {
        use std::os::fd::AsRawFd;
        let (filter, transport, managed_network) = match self.inner.policy.network_policy() {
            NetworkPolicy::ProxyOnly {
                endpoint: std::net::SocketAddr::V4(endpoint),
                ..
            } if self.inner.managed_proxy.is_some() => {
                let (transport, network) =
                    bwrap::proxy_transport::ProxyTransport::prepare(endpoint).map_err(|error| {
                        self.unavailable_reason(&format!(
                            "could not prepare managed proxy transport: {error}"
                        ))
                    })?;
                bwrap::use_prepared_network(&mut command.args);
                bwrap::proxy_transport::set_proxy_environment(options, endpoint);
                (
                    seccomp::managed_proxy_filter()?,
                    Some(transport),
                    Some(network),
                )
            }
            _ => (
                seccomp::bwrap_filter(self.inner.policy.network_access())?,
                None,
                None,
            ),
        };
        bwrap::insert_filter_args(&mut command.args, filter.as_raw_fd());
        let attachments = spawn::SpawnAttachments {
            bwrap_filter_fd: Some(filter.as_raw_fd()),
            managed_network,
            ..Default::default()
        };
        Ok((filter, attachments, transport))
    }

    pub(super) fn activate_proxy(
        &self,
        transport: Option<bwrap::proxy_transport::ProxyTransport>,
        child: &mut tokio::process::Child,
    ) -> Option<bwrap::proxy_transport::DenialLog> {
        let transport = transport?;
        let proxy = self.inner.managed_proxy.as_ref()?;
        let pid = child.id()?;
        if let Ok(log) = transport.serve(proxy.clone(), pid, self.inner.proxy_stop.subscribe()) {
            return Some(log);
        }
        // A child may already have entered the sandbox. Preserve its exit receipt
        // and terminate it with the network still isolated and no listener.
        let _ = child.start_kill();
        None
    }
}
