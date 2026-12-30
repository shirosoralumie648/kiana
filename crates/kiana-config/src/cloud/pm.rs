//! Personal PM destination. Only the personal configuration selects a
//! remote desk. No checkout, model or relay frame may redirect the user.
use super::*;
use sha2::{Digest, Sha256};

pub fn location() -> Result<String, CloudError> {
    location_at(&get_agent_dir().join("settings.json"))
}

fn location_at(path: &Path) -> Result<String, CloudError> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok("local".into()),
        Err(_) => return Err(CloudError::SettingsRead),
    };
    let settings: Value = serde_json::from_slice(&bytes).map_err(|_| CloudError::SettingsRead)?;
    let location = &settings["pm"]["location"];
    match location.as_str() {
        None if location.is_null() => Ok("local".into()),
        Some(value @ ("local" | "cloud")) => Ok(value.into()),
        Some(url) => validate_origin(url).map_err(|_| CloudError::InvalidPmLocation),
        None => Err(CloudError::CheckPmLocation),
    }
}

pub fn challenge(body: Option<&str>) -> String {
    let mut hash = Sha256::new();
    hash.update(if body.is_some() {
        "POST /api/pm\n"
    } else {
        "GET /api/pm\n"
    });
    hash.update(body.unwrap_or_default());
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for b in hash.finalize() {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn client() -> Result<Client, CloudError> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(CloudError::PmClientBuild)
}

pub struct PmClient {
    origin: String,
    receiver: Option<String>,
    device_id: String,
    account_id: String,
    enrollment: String,
    client: Client,
}
impl PmClient {
    pub async fn connect(location: &str) -> Result<Self, CloudError> {
        let session = signed_in()?;
        Self::connect_with_session(location, &session).await
    }

    async fn connect_with_session(
        location: &str,
        session: &DeviceSession,
    ) -> Result<Self, CloudError> {
        let client = client()?;
        let (origin, receiver) = if location == "cloud" {
            (session.origin.clone(), None)
        } else {
            let origin = validate_origin(location).map_err(|_| CloudError::InvalidLocation)?;
            let view = account_request(client.get(format!("{origin}/api/pm/identity"))).await?;
            let id = view["deviceId"]
                .as_str()
                .filter(|id| valid_uuid(id))
                .ok_or(CloudError::NoPersonalPm)?;
            (origin, Some(id.to_string()))
        };
        Ok(Self {
            origin,
            receiver,
            client,
            device_id: session.device_id.clone(),
            account_id: session.account_id.clone(),
            enrollment: session.origin.clone(),
        })
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Compare clients across short-lived IDE commands without exporting an
    /// account, endpoint or credential. A new receiver at the same URL is a new desk.
    pub fn current_desk_binding(&self) -> Result<String, CloudError> {
        let destination = location()?;
        let selected = if self.receiver.is_some() {
            self.origin.as_str()
        } else {
            "cloud"
        };
        if destination != selected {
            return Err(CloudError::IdentityChanged);
        }
        self.check_session(&signed_in()?)?;
        Ok(self.desk_binding())
    }

    fn desk_binding(&self) -> String {
        let identity = json!([
            self.enrollment,
            self.account_id,
            self.device_id,
            self.origin,
            self.receiver
        ]);
        hex::encode(Sha256::digest(
            kiana_json::stringify_native(&identity).as_bytes(),
        ))
    }

    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub async fn request(&self, data: Option<&Value>) -> Result<Value, CloudError> {
        let session = signed_in()?;
        self.request_with(&session, data, false).await
    }

    /// Request the versioned, read-only account PM history view.
    pub async fn history(&self) -> Result<Value, CloudError> {
        let session = signed_in()?;
        self.request_with(&session, None, true).await
    }

    fn check_session(&self, session: &DeviceSession) -> Result<(), CloudError> {
        if session.device_id != self.device_id
            || session.account_id != self.account_id
            || session.origin != self.enrollment
        {
            return Err(CloudError::IdentityChanged);
        }
        Ok(())
    }

    async fn request_with(
        &self,
        session: &DeviceSession,
        data: Option<&Value>,
        history: bool,
    ) -> Result<Value, CloudError> {
        self.check_session(session)?;
        let method = if data.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let body = data.map(kiana_json::stringify_native);
        let mut req = if let Some(target) = &self.receiver {
            // A self-hosted PM receives a one-time proof scoped to its own
            // device and this exact body. Never forward the device token.
            let auth = json!({"deviceId":target,"challenge":challenge(body.as_deref())});
            let result = account_request(
                session
                    .request(Method::POST, "/api/pm/grant")?
                    .header("Content-Type", "application/json")
                    .body(kiana_json::stringify_native(&auth)),
            )
            .await?;
            let proof = result["grant"]
                .as_str()
                .filter(|s| s.len() == 43)
                .ok_or(CloudError::GrantFailed)?;
            self.client
                .request(method, format!("{}/api/pm", self.origin))
                .header("X-Kiana-PM-Grant", proof)
        } else {
            session.request(method, "/api/pm")?
        };
        if history {
            req = req.header("X-Kiana-Pm-History-Version", "1");
        }
        if let Some(body) = body {
            req = req.header("Content-Type", "application/json").body(body);
        }
        account_request(req).await
    }
}

fn signed_in() -> Result<DeviceSession, CloudError> {
    signed_in_at(&session_path(), now_ms())
}

fn signed_in_at(path: &Path, now: u64) -> Result<DeviceSession, CloudError> {
    if is_offline_mode_enabled() {
        return Err(CloudError::Offline);
    }
    load_from(path, now)?.ok_or(CloudError::NotSignedIn)
}

impl DeviceSession {
    /// A self-hosted PM uses the same hosted allowance as the cloud PM.
    pub async fn pm_infer(&self, payload: &Value) -> Result<Value, CloudError> {
        account_request(
            self.request(Method::POST, "/v1/chat/completions")?
                .header("Content-Type", "application/json")
                .body(kiana_json::stringify_native(payload)),
        )
        .await
    }

    pub async fn redeem_pm_proof(&self, grant: &str, body: Option<&str>) -> Result<(), CloudError> {
        let proof = json!({"grant":grant,"challenge":challenge(body)});
        let result = account_request(
            self.request(Method::POST, "/api/pm/redeem")?
                .header("Content-Type", "application/json")
                .body(kiana_json::stringify_native(&proof)),
        )
        .await?;
        if result["authorized"] != true {
            return Err(CloudError::GrantFailed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
