//! Apply the provider refresh timeout without cancelling credential storage.
use super::{
    AbortReason, AbortScope, AuthError, DEFAULT_OAUTH_REFRESH_TIMEOUT_MS, OAuthAuth,
    OAuthCredential,
};
use std::time::Duration;

pub(super) async fn with_timeout(
    oauth: &dyn OAuthAuth,
    current: &OAuthCredential,
) -> Result<OAuthCredential, AuthError> {
    // 独立超时 scope（`AbortSignal.timeout`）：只交给 `oauth.refresh`；存储锁不参与
    // 这个超时，因此持久化不会被 15s 打断。
    let timeout = AbortScope::new();
    let timeout_for_timer = timeout.clone();
    let timer = async move {
        crate::timers::sleep(Duration::from_millis(DEFAULT_OAUTH_REFRESH_TIMEOUT_MS)).await;
        timeout_for_timer.abort_with(AbortReason {
            name: "TimeoutError".into(),
            message: "The operation was aborted due to timeout".into(),
        });
    };
    // Notify the refresh on timeout and keep waiting for its cleanup. A
    // completed refresh drops the timer before the storage transaction.
    let refresh = oauth.refresh(current, &timeout);
    tokio::pin!(refresh);
    tokio::select! {
        value = &mut refresh => value,
        _ = timer => refresh.await,
    }
}
