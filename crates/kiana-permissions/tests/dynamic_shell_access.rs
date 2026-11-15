//! SEC-02：动态 Shell 资源访问不能被静态 Allow 规则放行。
//!
//! 解释器检测只认**命令位置**：`git commit -m "…python…"`、`grep -rn node src/`
//! 这类参数位置的同名词，以及引号内的词，不是解释器调用。命令位置的脚本文件与
//! 内联脚本（`python3 script.py`、`node -e '…'`）仍按不可分析处理：它们让
//! `analysis_incomplete` 为真，从而让 Allow 规则（含「总是允许」）失效。

use kiana_permissions::PermissionRequest;
use serde_json::json;
use std::path::Path;

fn analysis_incomplete(command: &str) -> bool {
    PermissionRequest::from_tool_call(
        "bash",
        &json!({ "command": command }),
        Path::new("/workspace"),
    )
    .analysis_incomplete
}

#[test]
fn interpreter_names_in_argument_position_are_not_dynamic() {
    for command in [
        "git commit -m \"fix python script\"",
        "grep -rn node src/",
        "echo \"bash run.sh\"",
    ] {
        assert!(
            !analysis_incomplete(command),
            "{command} 的解释器同名词在参数位置，不应按动态展开处理"
        );
    }
}

#[test]
fn interpreter_module_and_preload_flags_are_dynamic() {
    for command in [
        "python3 -m pytest",
        "python3 -X importtime",
        "node --require ./setup.js",
        "node --import ./setup.js",
        "ruby -r ./setup.rb",
    ] {
        assert!(
            analysis_incomplete(command),
            "{command} 的选项值会加载可执行代码，必须保持 analysis_incomplete"
        );
    }
}

#[test]
fn interpreter_scripts_and_inline_code_are_still_dynamic() {
    for command in ["python3 script.py", "bash run.sh", "node -e 'x'"] {
        assert!(
            analysis_incomplete(command),
            "{command} 的脚本内容不可知，必须保持 analysis_incomplete"
        );
    }
}

#[test]
fn wrapped_interpreters_are_still_dynamic() {
    for command in ["sudo python3 x.py", "env bash x.sh", "cat f | python3 -"] {
        assert!(
            analysis_incomplete(command),
            "{command} 剥掉包装器或按管道切段后仍在命令位置执行脚本，必须保持 analysis_incomplete"
        );
    }
}
