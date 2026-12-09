use std::path::Path;

use super::{VirtualOperation, is_dynamic, is_null_device};
use crate::request::resolve_path;

#[derive(Clone, Copy)]
enum PathEffect {
    Read,
    Write,
    List,
}

pub(super) fn path_operations(
    program: &str,
    arguments: &[String],
    cwd: &Path,
) -> Option<Vec<VirtualOperation>> {
    use PathEffect::{List, Read, Write};
    let (default_effect, max_positional) = match program {
        "get-childitem" | "gci" | "ls" | "dir" => (List, usize::MAX),
        "get-content" | "gc" | "cat" | "type" | "get-item" | "gi" | "test-path"
        | "resolve-path" | "rvpa" | "select-string" | "sls" => (Read, usize::MAX),
        "set-content" | "sc" | "add-content" | "ac" | "clear-content" | "clc" | "out-file"
        | "new-item" | "ni" => (Write, 1),
        "remove-item" | "ri" | "rm" | "rmdir" | "rd" | "del" | "erase" => (Write, usize::MAX),
        "invoke-webrequest" | "invoke-restmethod" | "iwr" | "irm" => (Write, 0),
        _ => return None,
    };
    let mut paths = Vec::new();
    let mut arguments = arguments.iter();
    let mut positional = 0;
    while let Some(argument) = arguments.next() {
        let (flag, value) = argument
            .split_once(':')
            .map_or((argument.as_str(), None), |(flag, value)| {
                (flag, Some(value))
            });
        if flag.starts_with('-') {
            let flag = flag.to_ascii_lowercase();
            let effect = match flag.as_str() {
                "-outfile" => Write,
                "-infile" => Read,
                flag if max_positional > 0 && is_path_parameter(flag) => default_effect,
                flag if parameter_takes_value(flag) && value.is_none() => {
                    arguments.next();
                    continue;
                }
                _ => continue,
            };
            if let Some(path) = value.or_else(|| arguments.next().map(String::as_str)) {
                add_path_operation(cwd, effect, path, &mut paths);
            }
        } else if positional < max_positional {
            positional += 1;
            add_path_operation(cwd, default_effect, argument, &mut paths);
        }
    }
    if matches!(default_effect, List) && paths.is_empty() {
        paths.push(VirtualOperation::ListDirectory {
            path: cwd.to_owned(),
        });
    }
    Some(paths)
}

fn is_path_parameter(flag: &str) -> bool {
    flag.len() >= 2
        && ["-path", "-literalpath", "-filepath"]
            .iter()
            .any(|parameter| parameter.starts_with(flag))
}

fn parameter_takes_value(flag: &str) -> bool {
    matches!(
        flag,
        "-filter"
            | "-include"
            | "-exclude"
            | "-value"
            | "-encoding"
            | "-delimiter"
            | "-readcount"
            | "-totalcount"
            | "-head"
            | "-first"
            | "-tail"
            | "-last"
            | "-depth"
            | "-inputobject"
            | "-pattern"
            | "-width"
            | "-itemtype"
            | "-name"
            | "-credential"
            | "-erroraction"
            | "-warningaction"
            | "-informationaction"
            | "-errorvariable"
            | "-warningvariable"
            | "-informationvariable"
            | "-outvariable"
            | "-outbuffer"
            | "-pipelinevariable"
    )
}

fn add_path_operation(
    cwd: &Path,
    effect: PathEffect,
    operand: &str,
    operations: &mut Vec<VirtualOperation>,
) {
    if operand.is_empty() || is_dynamic(operand) || is_null_device(operand) {
        return;
    }
    let path = resolve_path(cwd, operand);
    operations.push(match effect {
        PathEffect::Read => VirtualOperation::ReadFile { path },
        PathEffect::Write => VirtualOperation::WriteFile { path },
        PathEffect::List => VirtualOperation::ListDirectory { path },
    });
}
