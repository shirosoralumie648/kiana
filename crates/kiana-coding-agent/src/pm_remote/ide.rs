//! The IDE launches a fresh CLI per action. Check the target in the process
//! that owns the resolved profile or connected client, before doing any work.
use super::{CloudError, Output, PmClient};
use kiana_session::subagent::result::sha256_hex;
use std::path::Path;

fn local(root: &Path) -> Result<String, CloudError> {
    let profile =
        kiana_session::personal_home::load(root).map_err(|_| CloudError::IdentityChanged)?;
    local_binding(
        root,
        profile.as_ref().map(|value| value.profile_id.as_str()),
    )
}

fn local_binding(root: &Path, profile_id: Option<&str>) -> Result<String, CloudError> {
    let root = std::path::absolute(root).map_err(|_| CloudError::IdentityChanged)?;
    let identity = kiana_json::stringify_native(&serde_json::json!([
        root.to_str().ok_or(CloudError::IdentityChanged)?,
        profile_id
    ]));
    Ok(format!("local:{}", sha256_hex(identity.as_bytes())))
}

async fn target(location: &str) -> Result<String, CloudError> {
    if location == "local" {
        let (agent, custom) = crate::work_cli::portfolio::profile(Default::default());
        return local(&kiana_session::workspace_home::root(
            &agent,
            custom.as_deref(),
        ));
    }
    PmClient::connect(location).await?.current_desk_binding()
}

pub(super) async fn inspect(destination: Result<String, CloudError>, output: &Output) -> i32 {
    if let Ok(location) = destination
        && let Ok(binding) = target(&location).await
    {
        output.write_line_stdout(&binding);
        return 0;
    }
    output.write_line_stderr("无法核对管家，请检查个人设置和登录状态。");
    2
}

fn expected() -> Option<std::ffi::OsString> {
    std::env::var_os("KIANA_IDE_WORK_TARGET")
}

pub(crate) fn check_local(root: &Path) -> Result<(), CloudError> {
    if let Some(binding) = expected()
        && binding.to_str() != Some(local(root)?.as_str())
    {
        return Err(CloudError::IdentityChanged);
    }
    Ok(())
}

pub(super) fn check_remote(client: &PmClient) -> Result<(), CloudError> {
    if let Some(binding) = expected()
        && binding.to_str() != Some(client.current_desk_binding()?.as_str())
    {
        return Err(CloudError::IdentityChanged);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_binding_changes_on_profile_creation_and_directory_switch() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let before = local(root).unwrap();
        let created = local_binding(root, Some("profile")).unwrap();
        assert_ne!(before, created);
        assert_ne!(created, local_binding(root, Some("replacement")).unwrap());
        assert_ne!(
            created,
            local_binding(&root.join("other"), Some("profile")).unwrap()
        );
    }
}
