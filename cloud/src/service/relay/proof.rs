//! One short-lived, single-request proof for a self-hosted PM. The desktop
//! credential stays pinned to the account service. The proof is useful only
//! to the named receiving device on the same account for this exact body.
use super::*;
use crate::domain::nonce;

#[derive(Serialize, Deserialize)]
struct Grant {
    device: String,
    challenge: String,
    expires: u64,
}

impl Account {
    pub(super) async fn proof(&self, mut req: Request, account: &str) -> Api {
        let value: serde_json::Value = serde_json::from_str(&req.text().await?)?;
        let challenge = value["challenge"]
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(INVALID)?;
        let storage = self.state.storage();
        let _guard = self.pm_lock.lock().await;
        if req.path() == "/pm/grant" {
            let device = value["deviceId"]
                .as_str()
                .filter(|s| valid_id(s))
                .ok_or(INVALID)?;
            let db = self.env.d1("DB")?;
            if !crate::service::devices::rows(&db, account)
                .await?
                .iter()
                .any(|d| d.id == device)
            {
                return Err(DENIED);
            }
            let token = nonce();
            storage
                .put(
                    &format!("pm-grant/{}", digest(&token)),
                    &Grant {
                        device: device.into(),
                        challenge: challenge.into(),
                        expires: now() + 30_000,
                    },
                )
                .await?;
            self.schedule().await?;
            return json(json!({"grant":token}));
        }
        let device = req.headers().get("X-Kiana-Device")?.ok_or(DENIED)?;
        let token = value["grant"]
            .as_str()
            .filter(|s| s.len() == 43)
            .ok_or(INVALID)?;
        let key = format!("pm-grant/{}", digest(token));
        let grant = storage.get::<Grant>(&key).await?.ok_or(EXPIRED)?;
        if grant.device != device || grant.challenge != challenge || grant.expires <= now() {
            return Err(DENIED);
        }
        if !storage.delete(&key).await? {
            return Err(EXPIRED);
        }
        json(json!({"authorized":true}))
    }

    pub(super) async fn expire_proofs(&self) -> worker::Result<bool> {
        let store = self.state.storage();
        let grants = store
            .list_with_options(worker::ListOptions::new().prefix("pm-grant/"))
            .await?;
        let mut active = false;
        for key in grants
            .keys()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_string())
        {
            if let Some(grant) = store.get::<Grant>(&key).await? {
                if grant.expires <= now() {
                    store.delete(&key).await?;
                } else {
                    active = true;
                }
            }
        }
        Ok(active)
    }
}
