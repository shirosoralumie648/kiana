//! Personal PM destination. Only the personal configuration selects a
//! remote desk. No checkout, model or relay frame may redirect the user.
use super::*;
use sha2::{Digest, Sha256};

pub fn location() -> Result<String, String> {
    let path = get_agent_dir().join("settings.json");
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok("local".into()),
        Err(_) => return Err("无法读取个人设置。".into()),
    };
    let settings: Value = serde_json::from_slice(&bytes).map_err(|_| "无法读取个人设置。")?;
    let location = &settings["pm"]["location"];
    match location.as_str() {
        None if location.is_null() => Ok("local".into()),
        Some("local" | "cloud") => Ok(location.as_str().unwrap().into()),
        Some(url) => validate_origin(url)
            .map_err(|_| "pm.location 只接受 local、cloud、HTTPS 服务地址或本机回环地址。".into()),
        None => Err("请检查 pm.location。".into()),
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

fn client() -> Result<Client, String> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| "无法创建 PM 连接。".into())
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
    pub async fn connect(location: &str) -> Result<Self, String> {
        let session = signed_in()?;
        let client = client()?;
        let (origin, receiver) = if location == "cloud" {
            (session.origin.clone(), None)
        } else {
            let origin = validate_origin(location).map_err(|_| "无效的 PM 服务地址。")?;
            let view = account_request(client.get(format!("{origin}/api/pm/identity"))).await?;
            let id = view["deviceId"]
                .as_str()
                .filter(|id| valid_uuid(id))
                .ok_or("该地址没有可用的个人 PM。")?;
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

    pub async fn request(&self, data: Option<&Value>) -> Result<Value, String> {
        let session = signed_in()?;
        if session.device_id != self.device_id
            || session.account_id != self.account_id
            || session.origin != self.enrollment
        {
            return Err("登录身份已变更，请重新打开 Work。".into());
        }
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
                .ok_or("PM 访问授权失败。")?;
            self.client
                .request(method, format!("{}/api/pm", self.origin))
                .header("X-Kiana-PM-Grant", proof)
        } else {
            session.request(method, "/api/pm")?
        };
        if let Some(body) = body {
            req = req.header("Content-Type", "application/json").body(body);
        }
        account_request(req).await
    }
}

fn signed_in() -> Result<DeviceSession, String> {
    if is_offline_mode_enabled() {
        return Err("离线模式无法访问远程管家。".into());
    }
    load_device_session()?.ok_or_else(|| "请先运行 kiana login --device-code。".into())
}

impl DeviceSession {
    /// A self-hosted PM uses the same hosted allowance as the cloud PM.
    pub async fn pm_infer(&self, payload: &Value) -> Result<Value, String> {
        account_request(
            self.request(Method::POST, "/v1/chat/completions")?
                .header("Content-Type", "application/json")
                .body(kiana_json::stringify_native(payload)),
        )
        .await
    }

    pub async fn redeem_pm_proof(&self, grant: &str, body: Option<&str>) -> Result<(), String> {
        let proof = json!({"grant":grant,"challenge":challenge(body)});
        let result = account_request(
            self.request(Method::POST, "/api/pm/redeem")?
                .header("Content-Type", "application/json")
                .body(kiana_json::stringify_native(&proof)),
        )
        .await?;
        if result["authorized"] != true {
            return Err("访问授权无效。".into());
        }
        Ok(())
    }
}
