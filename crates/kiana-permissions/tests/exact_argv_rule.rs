//! 「总是允许这条精确命令」规则（`argv` 精确匹配）的端到端行为。
//!
//! 覆盖 G0 要求的边界：
//! - 同一 argv（`python3 script.py`）命中 Allow；不同参数（`python3 other.py`）不命中；
//! - 可以覆盖内联解释器脚本这一类分析不完整；变量展开等动态内容仍需询问；
//! - `network`、`is_dangerous` 与不可信 shell 永远不能被任何 Allow 规则覆盖；
//! - settings 持久化格式可回滚：旧解析器丢弃 `argv` 规则（fail-closed），不会把它
//!   误读成前缀规则；旧格式规则的解析与回写行为保持不变。

use kiana_permissions::{
    PermissionEngine, PermissionFlags, PermissionMode, PermissionPolicy, PermissionRequest,
    PermissionRule, RuleDecision,
};
use serde_json::json;

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_string()).collect()
}

fn engine_with(rule: PermissionRule) -> PermissionEngine {
    let engine = PermissionEngine::new(PermissionPolicy::new(
        PermissionMode::Default,
        std::env::temp_dir(),
    ));
    engine.add_rules([rule]);
    engine
}

fn bash(command: &str) -> PermissionRequest {
    PermissionRequest::from_tool_call("bash", &json!({"command": command}), std::env::temp_dir())
}

#[test]
fn exact_argv_allows_only_the_same_argument_sequence() {
    let engine = engine_with(PermissionRule::exact_argv(
        argv(&["python3", "-c", "print(1)"]),
        RuleDecision::Allow,
    ));

    let same = bash("python3 -c 'print(1)'");
    assert!(same.simple_command, "无 shell 运算符的命令是单一简单命令");
    assert!(
        same.analysis_incomplete,
        "解释器脚本的读写范围无法静态确定，会标记为分析不完整——只有明确的内联代码例外"
    );
    assert!(
        engine.evaluate(&same).is_allow(),
        "同一 argv 必须命中精确规则: {:?}",
        engine.evaluate(&same)
    );

    // 引号只是 shell 词法，归一化后的 argv 相同。
    assert!(
        engine.evaluate(&bash("python3 -c \"print(1)\"")).is_allow(),
        "引用写法归一化后 argv 相同，应命中"
    );

    // 同一个可执行文件、不同参数：不是前缀匹配，必须继续询问。
    assert!(
        engine.evaluate(&bash("python3 other.py")).is_ask(),
        "不同参数不能被精确 argv 规则放行"
    );
    assert!(
        engine
            .evaluate(&bash("python3 script.py --verbose"))
            .is_ask(),
        "更长的参数序列不是前缀匹配"
    );
    assert!(
        engine.evaluate(&bash("./python3 script.py")).is_ask(),
        "可执行文件不同（相对路径）不算同一 argv"
    );

    // 复合命令不能借用其中一段的批准。
    assert!(
        engine
            .evaluate(&bash("python3 script.py && echo done"))
            .is_ask(),
        "复合命令整体不是单一简单命令，不能被精确规则放行"
    );
}

#[test]
fn exact_argv_rule_does_not_override_dynamic_expansion() {
    let request = bash("python3 $SCRIPT");
    assert!(request.analysis_incomplete, "变量展开必须标记为分析不完整");
    assert!(request.simple_command, "无运算符的命令仍是单一简单命令");

    let loose = engine_with(PermissionRule::command(
        argv(&["python3"]),
        RuleDecision::Allow,
    ));
    assert!(
        loose.evaluate(&request).is_ask(),
        "普通后缀/前缀 Allow 规则不能覆盖 analysis_incomplete"
    );

    let exact = engine_with(PermissionRule::exact_argv(
        argv(&["python3", "$SCRIPT"]),
        RuleDecision::Allow,
    ));
    assert!(
        exact.evaluate(&request).is_ask(),
        "变量展开后的代码可能改变，不能靠字面 argv 永久授权: {:?}",
        exact.evaluate(&request)
    );
}

#[test]
fn approved_exact_argv_rule_keeps_the_same_override_boundaries() {
    let approved = |argv_words: &[&str]| PermissionRule::Approved {
        rule: Box::new(PermissionRule::exact_argv(
            argv(argv_words),
            RuleDecision::Allow,
        )),
        builtin: true,
    };

    // 审批标记不能改变动态展开的边界：仍然必须询问。
    let engine = engine_with(approved(&["python3", "$SCRIPT"]));
    assert!(
        engine.evaluate(&bash("python3 $SCRIPT")).is_ask(),
        "Approved 包装的精确 argv 规则也不能覆盖变量展开"
    );

    // 但网络/危险命令/不可信 shell 仍然不可覆盖。
    let engine = engine_with(approved(&["curl", "https://example.com"]));
    assert!(engine.evaluate(&bash("curl https://example.com")).is_ask());
    let engine = engine_with(approved(&["rm", "-rf", "/"]));
    assert!(engine.evaluate(&bash("rm -rf /")).is_deny());
}

#[test]
fn exact_argv_rule_may_override_inline_interpreter_script_blocking() {
    let request = bash("python3 -c 'print(1)'");
    assert!(request.simple_command, "内联脚本没有 shell 运算符");
    assert!(
        request.analysis_incomplete,
        "内联解释器脚本无法静态确定写入范围，会标记为分析不完整"
    );

    let loose = engine_with(PermissionRule::command(
        argv(&["python3"]),
        RuleDecision::Allow,
    ));
    assert!(
        loose.evaluate(&request).is_ask(),
        "前缀规则不能放行内联解释器脚本"
    );

    let exact = engine_with(PermissionRule::exact_argv(
        argv(&["python3", "-c", "print(1)"]),
        RuleDecision::Allow,
    ));
    assert!(
        exact.evaluate(&request).is_allow(),
        "用户显式批准的确切内联脚本可以放行: {:?}",
        exact.evaluate(&request)
    );
}

#[test]
fn exact_argv_rule_never_overrides_network_commands() {
    let request = bash("curl https://example.com/data");
    assert!(request.network);

    let rule = PermissionRule::exact_argv(
        argv(&["curl", "https://example.com/data"]),
        RuleDecision::Allow,
    );
    assert!(!rule.matches(&request), "网络命令不能被精确 argv 规则匹配");
    assert!(
        engine_with(rule).evaluate(&request).is_ask(),
        "网络访问仍然必须询问"
    );
}

#[test]
fn exact_argv_rule_never_overrides_dangerous_commands() {
    let catastrophic = bash("rm -rf /");
    let rule = PermissionRule::exact_argv(argv(&["rm", "-rf", "/"]), RuleDecision::Allow);
    assert!(
        !rule.matches(&catastrophic),
        "灾难性命令不能被精确 argv 规则匹配"
    );
    assert!(
        engine_with(rule).evaluate(&catastrophic).is_deny(),
        "灾难性命令仍然直接拒绝"
    );

    let dangerous = bash("git push --force origin main");
    assert!(dangerous.is_dangerous());
    let rule = PermissionRule::exact_argv(
        argv(&["git", "push", "--force", "origin", "main"]),
        RuleDecision::Allow,
    );
    assert!(
        !rule.matches(&dangerous),
        "危险命令不能被精确 argv 规则匹配"
    );
    assert!(
        engine_with(rule).evaluate(&dangerous).is_ask(),
        "危险命令仍然必须询问"
    );
}

#[test]
fn exact_argv_rule_never_overrides_untrusted_shell_analysis() {
    let request = bash("python3 script.py \"unclosed");
    assert!(
        request
            .shell
            .as_ref()
            .is_some_and(|shell| !shell.is_trustworthy())
    );
    assert!(request.analysis_incomplete);

    let rule = PermissionRule::exact_argv(
        argv(&["python3", "script.py", "unclosed"]),
        RuleDecision::Allow,
    );
    assert!(
        !rule.matches(&request),
        "解析失败/未闭合引号的命令不能被精确 argv 规则匹配"
    );
    assert!(
        engine_with(rule).evaluate(&request).is_ask(),
        "不可信 shell 仍然必须询问"
    );
}

#[test]
fn exact_argv_rule_derived_from_request() {
    let request = bash("python3 -c 'print(1)'");
    let rule = PermissionRule::exact_argv_for(&request, RuleDecision::Allow)
        .expect("单一简单命令可以生成精确 argv 规则");
    assert_eq!(
        rule,
        PermissionRule::exact_argv(argv(&["python3", "-c", "print(1)"]), RuleDecision::Allow)
    );

    // 复合命令无法用一条精确 argv 规则表达，调用方必须显式处理而不能退化成前缀。
    assert!(
        PermissionRule::exact_argv_for(
            &bash("python3 script.py && echo done"),
            RuleDecision::Allow
        )
        .is_none()
    );
    // 网络/危险/不可信命令的 Allow 规则永远不会生效，不生成。
    assert!(
        PermissionRule::exact_argv_for(&bash("curl https://example.com"), RuleDecision::Allow)
            .is_none()
    );
    assert!(PermissionRule::exact_argv_for(&bash("rm -rf /"), RuleDecision::Allow).is_none());
    assert!(
        PermissionRule::exact_argv_for(&bash("python3 script.py \"unclosed"), RuleDecision::Allow)
            .is_none()
    );
}

#[test]
fn exact_argv_rules_round_trip_and_do_not_look_like_old_formats() {
    let rule = PermissionRule::exact_argv(argv(&["python3", "script.py"]), RuleDecision::Allow)
        .with_reason("reviewed script");
    let value = rule.to_settings_value();
    assert_eq!(value["argv"], json!(["python3", "script.py"]));
    assert_eq!(value["decision"], json!("allow"));
    assert_eq!(value["reason"], json!("reviewed script"));
    for key in ["tool", "command", "path", "pattern", "exact", "wildcard"] {
        assert!(
            value.get(key).is_none(),
            "argv 规则不能带旧键 {key}，否则旧版本会把窄规则误解析成宽规则"
        );
    }

    let settings = json!({"rules": [value]});
    let engine = PermissionEngine::from_settings_and_flags(
        std::env::temp_dir(),
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("argv 规则必须启用引擎");
    assert_eq!(engine.policy().rules, vec![rule]);
}

#[test]
fn old_rule_formats_are_still_parsed_and_serialized_identically() {
    let old_rules = vec![
        json!({"tool": "read", "decision": "allow"}),
        json!({"command": ["git", "status"], "decision": "allow"}),
        json!({"command": "echo a; rm -rf ./build", "exact": true, "decision": "ask"}),
        json!({"command": "git status*", "wildcard": true, "decision": "allow"}),
        json!({"path": "/workspace", "decision": "allow", "actions": ["read"]}),
        json!({"tool": "bash", "decision": "allow", "approved": true, "origin": "builtin"}),
    ];
    let settings = json!({"mode": "default", "rules": old_rules});
    let engine = PermissionEngine::from_settings_and_flags(
        std::env::temp_dir(),
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("旧格式规则必须继续启用引擎");
    let parsed = engine.policy().rules;
    assert_eq!(
        parsed.len(),
        old_rules.len(),
        "每条旧格式规则都必须继续被识别"
    );
    let rebuilt: Vec<_> = parsed
        .iter()
        .map(PermissionRule::to_settings_value)
        .collect();
    assert_eq!(rebuilt, old_rules, "旧格式规则回写必须保持原样");
}

#[test]
fn old_exact_command_semantics_are_unchanged() {
    let settings = json!({
        "mode": "default",
        "rules": [{"command": ["git", "status", "--short"], "exact": true, "decision": "allow"}]
    });
    let engine = PermissionEngine::from_settings_and_flags(
        std::env::temp_dir(),
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("旧 exact 规则必须启用引擎");
    let rule = engine.policy().rules[0].clone();
    assert!(
        matches!(rule, PermissionRule::ExactCommand { .. }),
        "数组 + exact 仍是完整命令文本规则，而不是 argv 规则"
    );
    assert!(rule.matches(&bash("git status --short")));
    assert!(
        !rule.matches(&bash("git  status --short")),
        "旧 exact 规则按原始文本比较，不做 argv 归一化"
    );
}

#[test]
fn malformed_argv_rules_are_dropped_instead_of_widening() {
    let settings = json!({
        "mode": "default",
        "rules": [
            {"argv": [], "decision": "allow"},
            {"argv": ["python3", 3], "decision": "allow"},
            {"argv": "python3 script.py", "decision": "allow"},
            {"argv": [""], "decision": "allow"},
            {"tool": "read", "decision": "allow"}
        ]
    });
    let engine = PermissionEngine::from_settings_and_flags(
        std::env::temp_dir(),
        Some(&settings),
        &PermissionFlags::default(),
    )
    .expect("合法的旧规则仍然启用引擎");
    assert_eq!(
        engine.policy().rules.len(),
        1,
        "无法解析的 argv 规则必须丢弃（fail-closed），不能退化成前缀/工具规则"
    );
    assert!(
        engine.evaluate(&bash("python3 script.py")).is_ask(),
        "被丢弃的规则不能放行任何命令"
    );
}

#[test]
fn exact_argv_deny_and_ask_rules_narrow_without_allowing() {
    let deny = engine_with(PermissionRule::exact_argv(
        argv(&["python3", "script.py"]),
        RuleDecision::Deny,
    ));
    assert!(deny.evaluate(&bash("python3 script.py")).is_deny());
    assert!(
        deny.evaluate(&bash("python3 other.py")).is_ask(),
        "更窄的 deny 规则不影响其它参数"
    );

    let ask = engine_with(PermissionRule::exact_argv(
        argv(&["python3", "script.py"]),
        RuleDecision::Ask,
    ));
    assert!(ask.evaluate(&bash("python3 script.py")).is_ask());
}
