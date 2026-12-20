//! Browsers have their own receive-only socket. Never send a task, an
//! approval, an account identifier or message content over this channel.
//! Every subsequent read and write goes through normal account auth.
use super::*;

const TAG: &str = "pm-watch";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Watch {
    session: String,
    expires: u64,
}

fn watcher(ws: &WebSocket) -> Option<Watch> {
    ws.deserialize_attachment::<Watch>().ok().flatten()
}

pub(super) fn active(ws: &WebSocket) -> bool {
    watcher(ws).is_some_and(|w| w.expires > now() && ws.as_ref().ready_state() == 1)
}

impl Account {
    pub(super) async fn watch(&self, req: Request, account: &str, expires: u64) -> Api {
        let sid = req.headers().get("X-Kiana-Watch")?.ok_or(DENIED)?;
        let existing = self.state.get_websockets_with_tag(TAG);
        if existing.len() >= 32 {
            return Err(LIMIT);
        }
        let db = self.env.d1("DB")?;
        let ok:Option<serde_json::Value>=crate::service::db::one(&db,
          "SELECT 1 AS active FROM browser_sessions WHERE account_id=? AND digest=? AND expires_at>?",
          &[account.into(),sid.as_str().into(),crate::service::db::ms(now())]).await?;
        if ok.is_none() {
            return Err(UNAUTHORIZED);
        }
        let pair = WebSocketPair::new()?;
        self.state.accept_websocket_with_tags(&pair.server, &[TAG]);
        pair.server.serialize_attachment(&Watch {
            session: sid,
            expires,
        })?;
        self.schedule().await?;
        Ok(Response::from_websocket(pair.client)?)
    }
    pub(super) fn changed(&self) {
        for socket in self.state.get_websockets_with_tag(TAG) {
            if active(&socket) {
                let _ = socket.send_with_str("refresh");
            }
        }
    }
    pub(super) async fn forget_browser(&self, mut req: Request) -> Api {
        let sid = req.text().await?;
        for ws in self.state.get_websockets_with_tag(TAG) {
            if watcher(&ws).is_some_and(|w| w.session == sid) {
                let _ = ws.close(Some(4003), Some("signed out"));
            }
        }
        Ok(Response::empty()?.with_status(204))
    }
}
