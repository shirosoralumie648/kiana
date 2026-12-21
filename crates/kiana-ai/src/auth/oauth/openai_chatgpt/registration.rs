//! Keep non-token account registrations separate from the credential store.
//! A logout forgets the session but retains the host and issued client ID.
use super::{
    AuthError, AuthInteraction, AuthPrompt, AuthPromptRequest, LoginOptions, callback, identity,
};
use crate::auth::types::AuthSelectOption;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Registration {
    pub client_id: String,
    pub subject: String,
    pub email: Option<String>,
    host: String,
}

fn failed() -> AuthError {
    AuthError::new("Cannot read or save the ChatGPT registration in this profile")
}

fn file(path: &Path) -> Result<Option<Vec<u8>>, AuthError> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() <= 8192 => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        _ => return Err(failed()),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| failed())?
        .take(8193)
        .read_to_end(&mut bytes)
        .map_err(|_| failed())?;
    if bytes.len() > 8192 {
        return Err(failed());
    }
    Ok(Some(bytes))
}

// Install immutable records without races between two login windows. Readers
// see either the previous complete file or the newly completed temporary file.
fn install(path: &Path, bytes: &[u8]) -> Result<Vec<u8>, AuthError> {
    let tmp = path.with_file_name(format!(".{}.tmp", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut out = options.open(&tmp).map_err(|_| failed())?;
    let result = (|| {
        out.write_all(bytes).map_err(|_| failed())?;
        out.sync_all().map_err(|_| failed())?;
        drop(out);
        match fs::hard_link(&tmp, path) {
            Ok(()) => Ok(bytes.to_vec()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                file(path)?.ok_or_else(failed)
            }
            Err(_) => Err(failed()),
        }
    })();
    let _ = fs::remove_file(tmp);
    result
}

pub(super) fn host(options: &LoginOptions) -> Result<String, AuthError> {
    let raw = if let Some(dir) = &options.registration_dir {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir).map_err(|_| failed())?;
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(failed());
        }
        let path = dir.join("host-id");
        let bytes = match file(&path)? {
            Some(bytes) => bytes,
            None => install(&path, Uuid::new_v4().to_string().as_bytes())?,
        };
        String::from_utf8(bytes).map_err(|_| failed())?
    } else {
        options.get_device_id.as_ref().ok_or_else(missing_device)?()
    };
    let id = Uuid::parse_str(&raw).map_err(|_| missing_device())?;
    if id.is_nil() || id.to_string() != raw.to_ascii_lowercase() {
        return Err(missing_device());
    }
    Ok(format!("urn:uuid:{id}"))
}

fn missing_device() -> AuthError {
    AuthError::new("Sign in with ChatGPT requires a device ID (UUID) for this installation")
}

fn filename(client: &str) -> String {
    format!(
        "account-{}.json",
        hex::encode(Sha256::digest(client.as_bytes()))
    )
}

pub(super) async fn select(
    dir: Option<&Path>,
    host: &str,
    interaction: &dyn AuthInteraction,
) -> Result<Option<Registration>, AuthError> {
    let Some(dir) = dir else { return Ok(None) };
    let mut accounts = Vec::<Registration>::new();
    for item in fs::read_dir(dir).map_err(|_| failed())? {
        let item = item.map_err(|_| failed())?;
        let name = item.file_name();
        if !name
            .to_str()
            .is_some_and(|n| n.starts_with("account-") && n.ends_with(".json"))
        {
            continue;
        }
        let bytes = file(&item.path())?.ok_or_else(failed)?;
        let record: Registration = serde_json::from_slice(&bytes).map_err(|_| failed())?;
        if !callback::issued(&record.client_id)
            || name != filename(&record.client_id).as_str()
            || record.host != host
            || record.subject.is_empty()
            || record
                .email
                .as_deref()
                .is_some_and(|s| s.chars().any(char::is_control) || s.len() > 254)
        {
            return Err(failed());
        }
        accounts.push(record);
    }
    if accounts.is_empty() {
        return Ok(None);
    }
    accounts.sort_by(|a, b| a.client_id.cmp(&b.client_id));
    let mut options = Vec::new();
    for (i, a) in accounts.iter().enumerate() {
        let id = filename(&a.client_id);
        options.push(AuthSelectOption {
            id: (i + 1).to_string(),
            label: format!(
                "{} · {}",
                a.email.as_deref().unwrap_or("ChatGPT"),
                &id[8..16]
            ),
            description: None,
        });
    }
    options.push(AuthSelectOption {
        id: "new".into(),
        label: "添加另一个 ChatGPT 账号".into(),
        description: None,
    });
    let selection = interaction
        .prompt(AuthPromptRequest::new(AuthPrompt::Select {
            message: "选择要重新授权的账号，或添加另一个账号。".into(),
            options,
        }))
        .await?;
    if selection == "new" {
        return Ok(None);
    }
    let index = selection
        .parse::<usize>()
        .ok()
        .and_then(|i| i.checked_sub(1))
        .filter(|&i| i < accounts.len())
        .ok_or_else(|| AuthError::new("Choose a saved account or new"))?;
    Ok(Some(accounts.swap_remove(index)))
}

pub(super) fn remember(
    dir: Option<&Path>,
    host: &str,
    client: &str,
    verified: &identity::Verified,
) -> Result<(), AuthError> {
    if let Some(dir) = dir {
        let record = Registration {
            client_id: client.to_owned(),
            subject: verified.subject.clone(),
            email: verified.email.clone(),
            host: host.to_owned(),
        };
        let value = serde_json::to_value(&record).map_err(|_| failed())?;
        let bytes = kiana_json::stringify_native(&value).into_bytes();
        let persisted = install(&dir.join(filename(client)), &bytes)?;
        let saved: Registration = serde_json::from_slice(&persisted).map_err(|_| failed())?;
        if saved.client_id != client || saved.subject != verified.subject || saved.host != host {
            return Err(AuthError::new(
                "ChatGPT account does not match the selected registration",
            ));
        }
    }
    Ok(())
}
