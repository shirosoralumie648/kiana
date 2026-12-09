use serde_json::json;

use super::context::{Context, push_checked};
use super::{check_json_schema, collect_json_schema_errors_with_root};

#[test]
fn failed_nested_validation_retains_the_child_evaluation_frame() {
    let mut context = Context::new();
    context.add_key("outer");

    assert!(push_checked(&mut context, |child| child.add_key("passed")));
    assert!(context.keys().contains("outer"));
    assert!(!context.keys().contains("passed"));

    assert!(!push_checked(&mut context, |child| {
        child.add_key("failed");
        false
    }));
    assert!(context.keys().contains("failed"));
    assert!(!context.keys().contains("outer"));
}

#[test]
fn detached_schema_diagnostics_resolve_escaped_pointer_against_root() {
    let schema = json!({ "type": "object", "properties": {
        "payload": { "$ref": "#/$defs/child~1type" },
    }});
    let mut root = schema.clone();
    root["$defs"] = json!({ "child/type": { "type": "integer" } });
    let value = json!({ "payload": "three" });

    assert!(check_json_schema(&root, &json!({ "payload": 3 })));
    assert!(!check_json_schema(&root, &value));
    let errors = collect_json_schema_errors_with_root(&root, &schema, &value);
    assert_eq!(errors.len(), 1);
    let error = &errors[0];
    assert_eq!(error.keyword, "type");
    assert_eq!(error.instance_path, "/payload");
    assert_eq!(error.message, "must be integer");
    assert_eq!(error.params, json!({ "type": "integer" }));
}
