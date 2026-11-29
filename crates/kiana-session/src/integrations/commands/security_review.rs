//! 安全审查 rubric 与默认比较基线。

use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::integrations::git::{GitError, GitRunner};
use crate::integrations::review::prompt::ReviewScope;

pub const RUBRIC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../kiana-resources/src/prompts/security_review.md"
));

pub(super) async fn default_scope(
    runner: &dyn GitRunner,
    cwd: &Path,
    cancel: &CancellationToken,
) -> Result<(ReviewScope, Option<&'static str>), GitError> {
    let output = runner
        .run(
            cwd,
            &["rev-parse", "--verify", "--quiet", "origin/HEAD^{commit}"],
            128,
            cancel,
        )
        .await?;
    if output.exit_code == Some(1) {
        Ok((
            ReviewScope::Uncommitted,
            Some("origin/HEAD is unavailable; falling back to uncommitted changes."),
        ))
    } else {
        output.checked()?;
        Ok((ReviewScope::Base("origin/HEAD".to_owned()), None))
    }
}
