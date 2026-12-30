//! Pure correlation rules for short-lived approval presence checks.
use kiana_protocol::mesh_sync::relay::work::WorkApprovalPresence;

pub(crate) struct Probe {
    pub(crate) task: String,
    pub(crate) request: String,
    pub(crate) instance: String,
    pub(crate) device: String,
    pub(crate) connection: String,
    pub(crate) expires: u64,
    pub(crate) result: Option<WorkApprovalPresence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresencePoll {
    Waiting,
    Pending,
    NotPending,
    Unknown,
}

impl Probe {
    pub(crate) fn poll(&self, now: u64, connected: bool) -> PresencePoll {
        if !connected || self.expires <= now {
            return PresencePoll::Unknown;
        }
        match self.result {
            None => PresencePoll::Waiting,
            Some(WorkApprovalPresence::Pending) => PresencePoll::Pending,
            Some(WorkApprovalPresence::NotPending) => PresencePoll::NotPending,
            Some(WorkApprovalPresence::Unknown) => PresencePoll::Unknown,
        }
    }

    pub(crate) fn receive(
        &mut self,
        now: u64,
        identity: (&str, &str, &str, &str, &str),
        presence: WorkApprovalPresence,
    ) {
        let (task, request, instance, device, connection) = identity;
        if self.expires > now
            && self.result.is_none()
            && self.task == task
            && self.request == request
            && self.instance == instance
            && self.device == device
            && self.connection == connection
        {
            self.result = Some(presence);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(request: &str) -> Probe {
        Probe {
            task: "task".into(),
            request: request.into(),
            instance: "v1".into(),
            device: "device".into(),
            connection: "socket-1".into(),
            expires: 100,
            result: None,
        }
    }

    #[test]
    fn only_exact_query_and_original_connection_accept_a_reply() {
        let mut first = probe("a");
        for (task, request, instance, device, connection) in [
            ("other", "a", "v1", "device", "socket-1"),
            ("task", "b", "v1", "device", "socket-1"),
            ("task", "a", "v2", "device", "socket-1"),
            ("task", "a", "v1", "other", "socket-1"),
            ("task", "a", "v1", "device", "socket-2"),
        ] {
            first.receive(
                10,
                (task, request, instance, device, connection),
                WorkApprovalPresence::Pending,
            );
            assert_eq!(first.poll(10, true), PresencePoll::Waiting);
        }
        first.receive(
            10,
            ("task", "a", "v1", "device", "socket-1"),
            WorkApprovalPresence::Pending,
        );
        assert_eq!(first.poll(10, true), PresencePoll::Pending);
        assert_eq!(first.poll(10, false), PresencePoll::Unknown);
    }

    #[test]
    fn late_or_reordered_replies_cannot_revive_or_replace_an_answer() {
        let mut first = probe("a");
        let mut second = probe("b");
        second.receive(
            20,
            ("task", "b", "v1", "device", "socket-1"),
            WorkApprovalPresence::NotPending,
        );
        first.receive(
            21,
            ("task", "a", "v1", "device", "socket-1"),
            WorkApprovalPresence::Unknown,
        );
        first.receive(
            22,
            ("task", "a", "v1", "device", "socket-1"),
            WorkApprovalPresence::Pending,
        );
        assert_eq!(first.poll(22, true), PresencePoll::Unknown);
        assert_eq!(second.poll(22, true), PresencePoll::NotPending);
        let mut expired = probe("a");
        expired.receive(
            100,
            ("task", "a", "v1", "device", "socket-1"),
            WorkApprovalPresence::Pending,
        );
        assert_eq!(expired.poll(100, true), PresencePoll::Unknown);
        assert!(expired.result.is_none());
        assert_eq!(probe("a").poll(99, true), PresencePoll::Waiting);
        assert_eq!(probe("a").poll(100, true), PresencePoll::Unknown);
    }
}
