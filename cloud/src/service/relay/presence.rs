//! Bounded, ephemeral read-only checks. A lost object or socket is unknown.
use super::*;
use kiana_protocol::mesh_sync::relay::work::WorkApprovalPresence;

const PROBE_TTL_MS: u64 = 10_000;
const MAX_PROBES: usize = 256;

pub(super) use crate::presence::PresencePoll;
use crate::presence::Probe;

impl Account {
    pub(super) async fn approval_presence_start(
        &self,
        task: &str,
        request: &str,
        instance: &str,
    ) -> Option<String> {
        if !crate::domain::safe_label(task, 128)
            || !crate::domain::safe_label(request, 128)
            || !crate::domain::safe_label(instance, 128)
        {
            return None;
        }
        let route = self
            .state
            .storage()
            .get::<Route>(&format!("route/{}", digest(task)))
            .await
            .ok()??;
        if route.from != pm::PM || !route.work || route.finished || route.expires <= now() {
            return None;
        }
        let socket = self.socket(&route.to).ok()?;
        let peer = identity(&socket)?;
        if peer.connection_id.is_empty() {
            return None;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let frame = WorkMessage::ApprovalPresenceQuery {
            probe_id: id.clone(),
            request_id: request.into(),
            instance_id: instance.into(),
        }
        .frame(task)
        .ok()?;
        {
            let mut probes = self.presence.borrow_mut();
            probes.retain(|_, probe| probe.expires > now());
            if probes.len() >= MAX_PROBES {
                return None;
            }
            probes.insert(
                id.clone(),
                Probe {
                    task: task.into(),
                    request: request.into(),
                    instance: instance.into(),
                    device: route.to,
                    connection: peer.connection_id,
                    expires: now().saturating_add(PROBE_TTL_MS).min(route.expires),
                    result: None,
                },
            );
        }
        if send(&socket, &frame).is_err() {
            self.presence.borrow_mut().remove(&id);
            return None;
        }
        Some(id)
    }

    pub(super) fn approval_presence_poll(
        &self,
        id: &str,
        task: &str,
        request: &str,
        instance: &str,
    ) -> PresencePoll {
        let mut probes = self.presence.borrow_mut();
        let Some(probe) = probes.get(id) else {
            return PresencePoll::Unknown;
        };
        if probe.task != task || probe.request != request || probe.instance != instance {
            return PresencePoll::Unknown;
        }
        let connected = self
            .socket(&probe.device)
            .ok()
            .and_then(|ws| identity(&ws))
            .is_some_and(|peer| peer.connection_id == probe.connection);
        let result = probe.poll(now(), connected);
        if result != PresencePoll::Waiting {
            probes.remove(id);
        }
        result
    }

    pub(super) fn approval_presence_reply(
        &self,
        peer: &Identity,
        task: &str,
        id: &str,
        request: &str,
        instance: &str,
        presence: WorkApprovalPresence,
    ) {
        if let Some(probe) = self.presence.borrow_mut().get_mut(id) {
            probe.receive(
                now(),
                (task, request, instance, &peer.device, &peer.connection_id),
                presence,
            );
        }
    }
}
