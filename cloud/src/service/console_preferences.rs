//! Account appearance and onboarding visibility. Browser sessions only.
use serde::Deserialize;
use serde_json::{Value, json};
use wasm_bindgen::JsValue;
use worker::{D1Database, Request};

use super::auth::Principal;
use super::db::{one, run};
use super::http::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Update {
    theme: Option<String>,
    language: Option<String>,
    setup_hidden: Option<bool>,
}

pub(super) async fn route(
    req: &mut Request,
    db: &D1Database,
    user: &Principal,
    origin: &str,
) -> Api {
    user.browser()?;
    if req
        .headers()
        .get("Origin")?
        .is_some_and(|value| value != origin)
        || req
            .headers()
            .get("Sec-Fetch-Site")?
            .is_some_and(|value| value == "cross-site")
        || req
            .headers()
            .get("X-Kiana-Account")?
            .is_some_and(|account| account != user.account_id)
    {
        return Err(DENIED);
    }
    if req.method() == worker::Method::Put {
        if !is_same_origin(req, origin)? {
            return Err(DENIED);
        }
        let edit = body::<Update>(req, 512).await?;
        if edit
            .theme
            .as_deref()
            .is_some_and(|theme| !matches!(theme, "system" | "light" | "dark"))
            || edit
                .language
                .as_deref()
                .is_some_and(|lang| !matches!(lang, "zh-CN" | "en"))
            || (edit.theme.is_none() && edit.language.is_none() && edit.setup_hidden.is_none())
        {
            return Err(INVALID);
        }
        let theme = edit.theme.map_or(JsValue::NULL, Into::into);
        let language = edit.language.map_or(JsValue::NULL, Into::into);
        let hidden = edit
            .setup_hidden
            .map_or(JsValue::NULL, |hidden| i32::from(hidden).into());
        run(
            db,
            "INSERT INTO console_preferences(account_id,theme,language,setup_hidden)
             VALUES (?1,?2,?3,coalesce(?4,0)) ON CONFLICT(account_id) DO UPDATE SET
             theme=coalesce(?2,theme),language=coalesce(?3,language),setup_hidden=coalesce(?4,setup_hidden)",
            &[user.account_id.as_str().into(), theme, language, hidden],
        )
        .await?;
    }
    let settings: Option<Value> = one(
        db,
        "SELECT theme,language,setup_hidden AS setupHidden FROM console_preferences WHERE account_id=?",
        &[user.account_id.as_str().into()],
    )
    .await?;
    json(settings.unwrap_or_else(|| json!({"theme":null,"language":null,"setupHidden":0})))
}
