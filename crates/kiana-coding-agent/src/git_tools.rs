//! 通过宿主扩展注册只读 Git 工具。

pub use kiana_session::integrations::git::tools::{
    git_tools_extension, git_tools_extension_for_cwd,
};
