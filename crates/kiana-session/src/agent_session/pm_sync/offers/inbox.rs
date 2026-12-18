//! Browser review of a bounded account page. An approval names an exact
//! remote request and either a destination binding or a minimal local status.
//! No text, project paths or replacement decisions are accepted from the form.

use super::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const STALE: &str = "跨设备提议或项目已变化，请重新核对。";

enum Action {
    Receive {
        offer: Offer,
        view: portfolio::DeskView,
    },
    Report(Value),
}

struct Review {
    key: String,
    source: String,
    id: String,
    action: Action,
}

/// Single-use review held on the originating local server. Do not expose
/// the account fingerprint, session ID or binding to a web client.
pub struct DeviceInbox {
    session: String,
    profile: [u8; 32],
    issued: Instant,
    rows: Vec<Value>,
    reviews: Vec<Review>,
}

impl DeviceInbox {
    pub fn rows(&self) -> &[Value] {
        &self.rows
    }

    pub fn permits(&self, key: &str, report: bool) -> bool {
        self.issued.elapsed() <= Duration::from_secs(120)
            && self.reviews.iter().any(|review| {
                key == review.key && report == matches!(review.action, Action::Report(_))
            })
    }

    fn push(&mut self, book: &portfolio::OfferBook, source: String, id: String, offer: Offer) {
        let received = book.received(&id);
        let mut row = json!({
            "source":source, "id":id,"project":offer.project,"objective":offer.objective,
            "checks":offer.checks,"received":received,
        });
        let action = if received {
            book.status(&id)
                .filter(|v| v["project"] == offer.project)
                .map(|status| {
                    row["report"] = status.clone();
                    Action::Report(status)
                })
        } else {
            book.target(&offer.project)
                .map(|view| Action::Receive { offer, view })
        };
        if let Some(action) = action {
            let key = Uuid::new_v4().simple().to_string();
            row["key"] = key.clone().into();
            self.reviews.push(Review {
                key,
                source,
                id,
                action,
            });
        }
        self.rows.push(row);
    }
}

impl AgentSession {
    fn inbox_owner(&self) -> Result<(std::path::PathBuf, Account), String> {
        if !self.on_pm_home() || self.is_streaming() || self.is_compacting() {
            return Err(STALE.into());
        }
        let root = self.core.with_session(portfolio::desk_root).ok_or(STALE)?;
        let account = Account::load(&self.core)
            .ok()
            .filter(|a| a.desk)
            .ok_or(STALE)?;
        Ok((root, account))
    }

    pub async fn device_inbox(&self) -> Result<DeviceInbox, String> {
        let (root, account) = self.inbox_owner()?;
        let session = self.session_id();
        let sources = account.read_sources().await.map_err(|_| STALE)?;
        if !account.still_authorized(&self.core) || self.session_id() != session {
            return Err(STALE.into());
        }
        let book = portfolio::OfferBook::load(&root)?;
        let mut inbox = DeviceInbox {
            session,
            profile: account.profile,
            issued: Instant::now(),
            rows: Vec::new(),
            reviews: Vec::new(),
        };
        let mut seen = std::collections::HashSet::new();
        for (source, entry) in sources.into_iter().rev().filter(|(_, e)| !e.local) {
            let Some(raw) = entry.text.strip_prefix(PREFIX) else {
                continue;
            };
            let Ok(offer) = serde_json::from_str::<Offer>(raw) else {
                continue;
            };
            let id = selector(&entry.text);
            if offer.target == account.device && offer.validate().is_ok() && seen.insert(id.clone())
            {
                inbox.push(&book, source, id, offer);
            }
        }
        Ok(inbox)
    }

    /// Consume the entire page and re-read the account before allowing
    /// either operation. Reporting never sends a goal or worker output.
    pub async fn confirm_device_offer(
        &self,
        inbox: DeviceInbox,
        key: &str,
        report: bool,
    ) -> Result<String, String> {
        let (root, account) = self.inbox_owner()?;
        if !inbox.permits(key, report)
            || self.session_id() != inbox.session
            || account.profile != inbox.profile
        {
            return Err(STALE.into());
        }
        let review = inbox
            .reviews
            .into_iter()
            .find(|r| r.key == key)
            .ok_or(STALE)?;
        let found =
            account
                .read_sources()
                .await
                .map_err(|_| STALE)?
                .iter()
                .any(|(source, entry)| {
                    !entry.local && *source == review.source && selector(&entry.text) == review.id
                });
        if !found
            || !account.still_authorized(&self.core)
            || self.session_id() != inbox.session
            || inbox.issued.elapsed() > Duration::from_secs(120)
        {
            return Err(STALE.into());
        }
        match review.action {
            Action::Receive { offer, view } => portfolio::queue(
                &root,
                &offer.project,
                &offer.objective,
                offer.checks,
                Some(&review.id),
                Vec::new(),
                Some(&view),
            ),
            Action::Report(status) => {
                let book = portfolio::OfferBook::load(&root)?;
                if !book.received(&review.id) || book.status(&review.id).as_ref() != Some(&status) {
                    return Err(STALE.into());
                }
                let note = format!(
                    "{}{}",
                    outbox::STATUS_PREFIX,
                    kiana_json::stringify_native(&status)
                );
                account
                    .share_note(&note)
                    .await
                    .map_err(|_| "发送结果未确认。")?;
                Ok(review.id)
            }
        }
    }
}
