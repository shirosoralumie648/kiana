use super::*;
use crate::domain::nonce;

const CHALLENGE_TTL: u64 = 30 * 60_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewAddress {
    address: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddressId {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verification {
    token: String,
}

pub(super) async fn send_verification(
    req: &mut Request,
    env: &Env,
    db: &D1Database,
    account: &str,
    origin: &str,
) -> Api {
    let client = mail::client(env).ok_or(Fault(503, "mail_not_configured"))?;
    rate(db, &format!("notice/verify/{}", digest(account)), 5).await?;
    let token = nonce();
    let digest = digest(&token);
    let at = now();
    let address: Option<Value> = if req.path().ends_with("/resend") {
        let input: AddressId = body(req, 128).await?;
        if !valid_address_id(&input.id) {
            return Err(INVALID);
        }
        one(
            db,
            "UPDATE notice_emails SET challenge_digest=?3,challenge_at=?4
             WHERE account_id=?1 AND id=?2 AND blocked_at IS NULL AND verified_at IS NULL
                AND coalesce(challenge_at,0)<=?5 RETURNING id,address",
            &[
                account.into(),
                input.id.into(),
                digest.into(),
                ms(at),
                ms(at.saturating_sub(60_000)),
            ],
        )
        .await?
    } else {
        let input: NewAddress = body(req, 384).await?;
        let address = normalize(&input.address)?;
        let id = uuid::Uuid::new_v4().to_string();
        one(db,"INSERT INTO notice_emails(account_id,id,address,created_at,challenge_digest,challenge_at)
             SELECT ?1,?2,?3,?4,?5,?4 WHERE (SELECT count(*) FROM notice_emails WHERE account_id=?1)<10
             AND NOT EXISTS(SELECT 1 FROM notice_email_suppression WHERE account_id=?1 AND address_hash=?6)
             ON CONFLICT(account_id,address) DO NOTHING RETURNING id,address",
             &[account.into(),id.into(),address.as_str().into(),ms(at),digest.into(),crate::domain::digest(&address).into()]).await?
    };
    let address = address.ok_or(Fault(409, "email_unavailable"))?;
    let id = address["id"].as_str().ok_or(INVALID)?;
    let to = address["address"].as_str().ok_or(INVALID)?;
    let language = mail::language(db, account).await?;
    let link = format!("{origin}/notices#verify={token}");
    let msg_id = format!("verify_{}", crate::domain::digest(&token));
    let delivery = client
        .send(to, &msg_id, language, "verify", &link, id)
        .await;
    let sent = matches!(delivery, mail::ResultKind::Accepted);
    Ok(json(json!({"id":id,"sent":sent}))?.with_status(if sent { 202 } else { 503 }))
}

pub(super) async fn verify(req: &mut Request, db: &D1Database, account: &str) -> Api {
    let input: Verification = body(req, 128).await?;
    if input.token.len() != 43
        || !input
            .token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    {
        return Err(INVALID);
    }
    let at = now();
    let changed: Option<Value> = one(
        db,
        "UPDATE notice_emails SET verified_at=?3,
        challenge_digest=NULL,challenge_at=NULL WHERE account_id=?1 AND challenge_digest=?2
        AND blocked_at IS NULL AND verified_at IS NULL AND challenge_at>=?4 RETURNING id",
        &[
            account.into(),
            digest(&input.token).into(),
            ms(at),
            ms(at.saturating_sub(CHALLENGE_TTL)),
        ],
    )
    .await?;
    changed.ok_or(EXPIRED)?;
    Ok(Response::empty()?.with_status(204))
}

pub(super) async fn edit(req: &mut Request, db: &D1Database, account: &str) -> Api {
    let input: AddressId = body(req, 128).await?;
    if !valid_address_id(&input.id) {
        return Err(INVALID);
    }
    let args = [account.into(), input.id.into()];
    if req.method() == Method::Delete {
        let record: Option<Value> = one(
            db,
            "DELETE FROM notice_emails WHERE account_id=?1 AND id=?2 RETURNING id",
            &args,
        )
        .await?;
        record.ok_or(NOT_FOUND)?;
    } else {
        // Selecting an unverified or blocked address must leave the old choice intact.
        let selected = one::<Value>(
            db,
            "SELECT id FROM notice_emails WHERE account_id=?1 AND id=?2
            AND blocked_at IS NULL AND verified_at IS NOT NULL",
            &args,
        )
        .await?;
        selected.ok_or(NOT_FOUND)?;
        db.batch(vec![
            stmt(
                db,
                "UPDATE notice_emails SET billing=0 WHERE account_id=?1 AND billing=1
                AND EXISTS(SELECT 1 FROM notice_emails WHERE account_id=?1 AND id=?2
                           AND blocked_at IS NULL AND verified_at IS NOT NULL)",
                &args,
            )?,
            stmt(
                db,
                "UPDATE notice_emails SET billing=1 WHERE account_id=?1 AND id=?2
                AND blocked_at IS NULL AND verified_at IS NOT NULL",
                &args,
            )?,
        ])
        .await?;
    }
    Ok(Response::empty()?.with_status(204))
}

pub(super) fn valid_address_id(id: &str) -> bool {
    valid_id(id)
}

fn normalize(raw: &str) -> Api<String> {
    if raw.len() > 254 || !raw.is_ascii() || raw.contains(['\r', '\n']) {
        return Err(INVALID);
    }
    let (local, domain) = raw.split_once('@').ok_or(INVALID)?;
    if local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
        || !local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~.".contains(&b))
        || !domain.contains('.')
        || !domain.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(INVALID);
    }
    Ok(format!("{local}@{}", domain.to_ascii_lowercase()))
}
