//! Outbound transport is opt-in and receives only fields from fixed templates.
use std::time::Duration;

use futures::future::{Either, select};
use worker::{Delay, Fetch, RequestInit, RequestRedirect};

use super::*;

pub(super) struct Mailer {
    endpoint: url::Url,
    secret: String,
}

pub(super) fn client(env: &Env) -> Option<Mailer> {
    let endpoint = url::Url::parse(&value(env, "KIANA_NOTICE_MAIL_URL")?).ok()?;
    let secret = env.secret("KIANA_NOTICE_MAIL_TOKEN").ok()?.to_string();
    let local = value(env, "PUBLIC_ORIGIN").is_none()
        && crate::domain::loopback(&endpoint)
        && endpoint.scheme() == "http";
    if !(endpoint.scheme() == "https" || local)
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
        || secret.len() < 32
        || secret.len() > 512
    {
        return None;
    }
    Some(Mailer { endpoint, secret })
}

#[derive(Clone, Copy)]
pub(super) enum ResultKind {
    Accepted,
    Temporary,
    Rejected,
}

impl Mailer {
    pub(super) async fn send(
        &self,
        address: &str,
        id: &str,
        language: &str,
        category: &str,
        link: &str,
        address_id: &str,
    ) -> ResultKind {
        let (subject, text) = template(language, category);
        let payload = kiana_json::js_object::stringify(&json!({
            "to":address,"subject":subject,"text":format!("{text}\n\n{link}"),"language":language,
            "addressId":address_id,
        }));
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_redirect(RequestRedirect::Manual)
            .with_body(Some(payload.into()));
        let request =
            Request::new_with_init(self.endpoint.as_str(), &init).and_then(|mut request| {
                let headers = request.headers_mut()?;
                headers.set("Content-Type", "application/json")?;
                headers.set("Authorization", &format!("Bearer {}", self.secret))?;
                headers.set("Idempotency-Key", id)?;
                Ok(request)
            });
        let Ok(request) = request else {
            return ResultKind::Rejected;
        };
        let fetch = Fetch::Request(request);
        match select(
            std::pin::pin!(fetch.send()),
            std::pin::pin!(Delay::from(Duration::from_secs(7))),
        )
        .await
        {
            Either::Left((Ok(response), _)) => match response.status_code() {
                200..=299 => ResultKind::Accepted,
                408 | 425 | 429 | 500..=599 => ResultKind::Temporary,
                _ => ResultKind::Rejected,
            },
            _ => ResultKind::Temporary,
        }
    }
}

fn template(language: &str, category: &str) -> (&'static str, &'static str) {
    if category == "verify" {
        return if language == "en" {
            (
                "Verify your Kiana email",
                "Open the link while signed in to the Kiana account that requested verification. This link expires in 30 minutes.",
            )
        } else {
            (
                "验证 Kiana 邮箱",
                "请登录发起验证的 Kiana 账号后打开链接，链接 30 分钟内有效。",
            )
        };
    }
    let subject = match (language, category) {
        ("en", "billing") => "Kiana usage and billing update",
        ("en", "security") => "Kiana security update",
        ("en", "action") => "Kiana item needs your attention",
        ("en", "progress") => "Kiana task update",
        ("en", _) => "Kiana product announcement",
        (_, "billing") => "Kiana 用量和账单通知",
        (_, "security") => "Kiana 安全通知",
        (_, "action") => "Kiana 待处理通知",
        (_, "progress") => "Kiana 任务进展通知",
        (_, _) => "Kiana 产品公告",
    };
    let text = if language == "en" {
        "You have updates in the Kiana notification center. Sign in to view them or change delivery preferences."
    } else {
        "Kiana 通知中心有更新。登录后可查看或调整接收方式。"
    };
    (subject, text)
}

pub(super) async fn language(db: &D1Database, account: &str) -> Api<&'static str> {
    let value = one::<Value>(
        db,
        "SELECT language FROM console_preferences WHERE account_id=?",
        &[account.into()],
    )
    .await?;
    Ok(if value.is_some_and(|item| item["language"] == "en") {
        "en"
    } else {
        "zh-CN"
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MailEvent {
    address_id: String,
    kind: String,
}

pub(in crate::service) async fn callback(req: &mut Request, env: &Env, db: &D1Database) -> Api {
    authenticate_hook(req, env, "KIANA_NOTICE_CALLBACK_TOKEN")?;
    let input: MailEvent = body(req, 256).await?;
    if !emails::valid_address_id(&input.address_id)
        || !matches!(input.kind.as_str(), "bounce" | "complaint")
    {
        return Err(INVALID);
    }
    let row = one::<Value>(
        db,
        "SELECT account_id,address FROM notice_emails WHERE id=?",
        &[input.address_id.as_str().into()],
    )
    .await?;
    if let Some(row) = row {
        let account = row["account_id"].as_str().ok_or(INVALID)?;
        let address = row["address"].as_str().ok_or(INVALID)?;
        db.batch(vec![
            stmt(
                db,
                "INSERT OR IGNORE INTO notice_email_suppression(account_id,address_hash)
                VALUES(?1,?2)",
                &[account.into(), digest(address).into()],
            )?,
            stmt(
                db,
                "UPDATE notice_emails SET blocked_at=coalesce(blocked_at,?2),
                blocked_reason=CASE WHEN blocked_reason='complaint' THEN blocked_reason ELSE ?3 END,
                challenge_digest=NULL,challenge_at=NULL,billing=0 WHERE id=?1",
                &[input.address_id.into(), ms(now()), input.kind.into()],
            )?,
        ])
        .await?;
    }
    Ok(Response::empty()?.with_status(204))
}
