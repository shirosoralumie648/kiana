use super::*;
use serde_json::json;

fn cwd() -> PathBuf {
    std::env::temp_dir().join("kiana-denied-effect-tests")
}

fn bash(command: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call("bash", &json!({ "command": command }), cwd())
}

fn powershell(command: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call("powershell", &json!({ "command": command }), cwd())
}

fn mcp(tool: &str, args: serde_json::Value) -> PermissionRequest {
    PermissionRequest::from_tool_call(tool, &args, cwd())
}

fn delete(path: &str, recursive: bool) -> DeniedEffect {
    DeniedEffect::DeletePath {
        path: cwd().join(path),
        recursive,
    }
}

#[test]
fn rm_recursive_records_delete_effect() {
    assert_eq!(
        effects_for_request(&bash("rm -rf a")),
        vec![delete("a", true)]
    );
}

#[test]
fn rmdir_records_non_recursive_delete_effect() {
    assert_eq!(
        effects_for_request(&bash("rmdir a")),
        vec![delete("a", false)]
    );
}

#[test]
fn rm_chain_only_records_the_rm_operand() {
    assert_eq!(
        effects_for_request(&bash("rm a && touch b")),
        vec![delete("a", false)]
    );
}

#[test]
fn powershell_remove_item_records_recursive_delete() {
    assert_eq!(
        effects_for_request(&powershell("Remove-Item -Recurse -Force a")),
        vec![delete("a", true)]
    );
}

#[test]
fn powershell_whatif_is_not_recorded() {
    assert!(effects_for_request(&powershell("Remove-Item -Recurse -Force -WhatIf a")).is_empty());
}

#[test]
fn mcp_delete_tool_names_record_delete_effects() {
    for tool in [
        "mcp__fixture__delete_directory",
        "mcp__fixture__remove_file",
        "mcp__fixture__deleteFile",
    ] {
        let effects = effects_for_request(&mcp(tool, json!({ "path": "a" })));
        assert_eq!(effects, vec![delete("a", true)], "{tool}");
    }
}

#[test]
fn mcp_write_tool_name_records_write_effect() {
    assert_eq!(
        effects_for_request(&mcp("mcp__fixture__write_file", json!({ "path": "a" }))),
        vec![DeniedEffect::WritePath {
            path: cwd().join("a")
        }]
    );
}

#[test]
fn mcp_without_path_arguments_has_no_effect() {
    assert!(effects_for_request(&mcp("mcp__fixture__delete_directory", json!({}))).is_empty());
    assert!(
        effects_for_request(&mcp("mcp__fixture__list_directory", json!({ "path": "a" })))
            .is_empty()
    );
}

#[test]
fn builtin_write_tools_record_write_effects() {
    let write = PermissionRequest::from_tool_call("write", &json!({ "path": "a" }), cwd());
    assert_eq!(
        effects_for_request(&write),
        vec![DeniedEffect::WritePath {
            path: cwd().join("a")
        }]
    );
    let edit = PermissionRequest::from_tool_call("edit", &json!({ "file_path": "a" }), cwd());
    assert_eq!(
        effects_for_request(&edit),
        vec![DeniedEffect::WritePath {
            path: cwd().join("a")
        }]
    );
}

#[test]
fn dynamic_and_incomplete_commands_have_no_effect() {
    assert!(effects_for_request(&bash("rm -rf $DIR")).is_empty());
    assert!(effects_for_request(&bash("rm -rf $(echo x)")).is_empty());
    assert!(effects_for_request(&bash("rm -rf 'unclosed")).is_empty());
    assert!(effects_for_request(&bash("python script.py")).is_empty());
    assert!(effects_for_request(&bash("rm -rf *.tmp")).is_empty());
}

#[test]
fn non_delete_commands_have_no_effect() {
    assert!(effects_for_request(&bash("ls -la")).is_empty());
    assert!(effects_for_request(&bash("cp a b")).is_empty());
    assert!(effects_for_request(&bash("echo a")).is_empty());
}

#[test]
fn find_delete_and_git_rm_are_recognized() {
    assert_eq!(
        effects_for_request(&bash("find a -delete")),
        vec![delete("a", true)]
    );
    assert_eq!(
        effects_for_request(&bash("git rm -r a")),
        vec![delete("a", true)]
    );
}

#[test]
fn delete_conflicts_by_path_containment_only() {
    let parent = delete("dir", true);
    let child = delete("dir/file.txt", false);
    let sibling = delete("other", true);
    assert!(parent.conflicts_with(&child));
    assert!(child.conflicts_with(&parent));
    assert!(!parent.conflicts_with(&sibling));
}

#[test]
fn write_effect_only_matches_the_same_path() {
    let first = DeniedEffect::WritePath {
        path: cwd().join("a"),
    };
    let same = DeniedEffect::WritePath {
        path: cwd().join("a"),
    };
    let other = DeniedEffect::WritePath {
        path: cwd().join("b"),
    };
    assert!(first.conflicts_with(&same));
    assert!(!first.conflicts_with(&other));
}

#[test]
fn write_and_delete_do_not_conflict() {
    let write = DeniedEffect::WritePath {
        path: cwd().join("dir"),
    };
    let delete = delete("dir", true);
    assert!(!write.conflicts_with(&delete));
    assert!(!delete.conflicts_with(&write));
}

#[test]
fn analysis_incomplete_and_truncated_commands_have_no_effect() {
    let mut incomplete = bash("rm -rf a");
    incomplete.analysis_incomplete = true;
    assert!(effects_for_request(&incomplete).is_empty());

    let mut truncated = bash("rm -rf a");
    truncated.shell.as_mut().expect("shell").truncated = true;
    assert!(effects_for_request(&truncated).is_empty());

    assert!(effects_for_request(&bash("cd sub && rm -rf target")).is_empty());
}

#[test]
fn find_delete_handles_options_and_predicates() {
    assert_eq!(
        effects_for_request(&bash("find -L target -delete")),
        vec![delete("target", true)]
    );
    assert_eq!(
        effects_for_request(&bash("find -- target -delete")),
        vec![delete("target", true)]
    );
    assert_eq!(
        effects_for_request(&bash("find . -name '*.tmp' -delete")),
        vec![DeniedEffect::DeletePath {
            path: resolve_path(&cwd(), "."),
            recursive: true,
        }]
    );
    assert!(effects_for_request(&bash("find . -name -delete")).is_empty());
}

#[test]
fn redirects_do_not_swallow_the_operand() {
    for command in [
        "rm >/dev/null target",
        "rm > /dev/null target",
        "rm 2>/dev/null target",
        "rm 2>&1 target",
    ] {
        assert_eq!(
            effects_for_request(&bash(command)),
            vec![delete("target", false)],
            "{command}"
        );
    }
    assert_eq!(
        effects_for_request(&bash("rm -rf 2>/dev/null target")),
        vec![delete("target", true)]
    );
}

#[test]
fn powershell_whatif_false_and_value_parameters() {
    assert_eq!(
        effects_for_request(&powershell("Remove-Item -Recurse -Force -WhatIf:$false a")),
        vec![delete("a", true)]
    );
    assert_eq!(
        effects_for_request(&powershell(
            "Remove-Item -Recurse -Force -ErrorAction SilentlyContinue a"
        )),
        vec![delete("a", true)]
    );
    assert_eq!(
        effects_for_request(&powershell("Remove-Item -Recurse -Force -Path a,b")),
        vec![delete("a", true), delete("b", true)]
    );
    assert_eq!(
        effects_for_request(&powershell("Remove-Item -Recurse:$false -Force:$false a")),
        vec![delete("a", false)]
    );
}

#[test]
fn powershell_literal_path_list_preserves_incomplete_authorization() {
    let request = powershell("Remove-Item -Path a,b");
    assert!(request.analysis_incomplete);
    assert_eq!(
        effects_for_request(&request),
        vec![delete("a", false), delete("b", false)]
    );
    for command in [
        "Remove-Item -Path a,,b",
        "Remove-Item -Path a,b $target",
        "Remove-Item -Path a,b; Remove-Item c",
        "Remove-Item -Path a,b # comment",
        "Remove-Item -Path a,b -WhatIf",
    ] {
        assert!(
            effects_for_request(&powershell(command)).is_empty(),
            "{command}"
        );
    }
}

#[test]
fn powershell_false_switch_keeps_unknowns_and_authorization_incomplete() {
    let request = powershell("Remove-Item -WhatIf:$false a");
    assert!(request.analysis_incomplete);
    assert_eq!(
        effects_for_request(&powershell("Remove-Item -WhatIf:$false 'a b'")),
        vec![delete("a b", false)]
    );
    assert_eq!(effects_for_request(&request), vec![delete("a", false)]);
    for command in [
        "Remove-Item -WhatIf a",
        "Remove-Item -WhatIf:$true a",
        "Remove-Item -WhatIf:$false $target",
        "Remove-Item -WhatIf:$false a; Remove-Item $target",
        "Remove-Item -WhatIf:$false a # comment",
        "Remove-Item -WhatIf:$falsehood a",
    ] {
        assert!(
            effects_for_request(&powershell(command)).is_empty(),
            "{command}"
        );
    }
}

#[test]
fn mcp_tokens_are_matched_whole() {
    for tool in [
        "mcp__x__delta_query",
        "mcp__x__editor_open",
        "mcp__x__updates_list",
        "mcp__x__created_at",
        "mcp__x__eraser",
    ] {
        assert!(
            effects_for_request(&mcp(tool, json!({ "path": "a" }))).is_empty(),
            "{tool}"
        );
    }
}

#[test]
fn unlink_and_powershell_aliases_record_delete_effects() {
    assert_eq!(
        effects_for_request(&bash("unlink a")),
        vec![delete("a", false)]
    );
    for alias in ["ri", "del", "erase", "rm", "rmdir", "rd"] {
        assert_eq!(
            effects_for_request(&powershell(&format!("{alias} a"))),
            vec![delete("a", false)],
            "{alias}"
        );
    }
    assert_eq!(
        effects_for_request(&powershell("Remove-Item -Force a")),
        vec![delete("a", true)]
    );
}

#[test]
fn git_rm_non_recursive_and_cached() {
    assert_eq!(
        effects_for_request(&bash("git rm a")),
        vec![delete("a", false)]
    );
    assert!(effects_for_request(&bash("git rm --cached a")).is_empty());
}
