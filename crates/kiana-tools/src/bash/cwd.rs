use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_core::shell::ShellCwdState;
use kiana_ext_api::types::ExtensionToolContextApi;

use super::ShellExecute;
use crate::path_utils::resolve_to_cwd;
use crate::read::effective_cwd;

/// `execute` 选定的运行目录与会话 cwd 状态。
pub(super) struct ShellCwdPlan {
    pub(super) cwd: String,
    pub(super) active: Option<Arc<ShellCwdState>>,
    pub(super) reset_notice: Option<PathBuf>,
    pub(super) previous: Option<PathBuf>,
}

/// 按 `follow_context_cwd`、持久 cwd 与一次性 `workdir` 决定本次运行目录。
pub(super) fn resolve(
    shell: &ShellExecute,
    ctx: &Arc<dyn ExtensionToolContextApi>,
    workdir: Option<&str>,
) -> ShellCwdPlan {
    let base_cwd = if shell.follow_context_cwd {
        effective_cwd(ctx, &shell.cwd)
    } else {
        shell.cwd.clone()
    };
    // 接受会话静态 cwd 与 runner 传入的当前会话 cwd。子代理的独立 cwd 继续按
    // 上下文执行，跳过会话 cwd 的写回和采集收尾。带 workdir 的调用不读写持久
    // cwd，只按项目根解析本次目录。
    let active = if workdir.is_some() {
        None
    } else {
        shell
            .shell_cwd
            .as_ref()
            .filter(|state| {
                !shell
                    .shell_cwd_is_scoped
                    .is_some_and(|is_scoped| is_scoped())
                    && (base_cwd == shell.cwd
                        || base_cwd == state.current().to_string_lossy().as_ref())
            })
            .cloned()
    };
    let mut reset_notice = None;
    let mut previous = None;
    let cwd = match &active {
        Some(state) => {
            // 目录可能已被上一条命令或外部进程删除。
            let (cwd, was_reset) = state.current_or_reset(&shell.workspace_roots);
            reset_notice = was_reset.then(|| cwd.clone());
            previous = Some(cwd.clone());
            cwd.to_string_lossy().into_owned()
        }
        None => match workdir {
            Some(workdir) => resolve_to_cwd(workdir, &shell.cwd)
                .to_string_lossy()
                .into_owned(),
            None => base_cwd,
        },
    };
    ShellCwdPlan {
        cwd,
        active,
        reset_notice,
        previous,
    }
}

/// 判断两个目录是否指向同一位置；任一侧无法 canonicalize 时退回词法比较。
pub(super) fn same_directory(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}
