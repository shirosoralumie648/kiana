use super::*;

#[test]
fn recognizes_at_least_28_of_30_phrasings_without_false_claims() {
    let cases = [
        "记住：提交信息写英文",
        "请记住以后提交信息都用英文",
        "帮我记一下，这个项目用 pnpm 不用 npm",
        "帮我记住部署前要先跑迁移",
        "记一下，测试环境在 staging-2",
        "请记一下 release 分支不直接推",
        "记一条：代码注释用中文",
        "加个记忆，编辑器用 nvim",
        "把这个存进记忆：日志统一 JSON",
        "存到记忆里：接口前缀是 /api/v2",
        "记入记忆：数据库迁移只前进不回滚",
        "写进记忆：错误信息用英文",
        "牢记主干分支叫 dev",
        "谨记这个仓库不用 rebase",
        "别忘了我们每周三发版",
        "不要忘记预提交钩子会跑 fmt",
        "以后都先跑测试再提交",
        "以后要用 pnpm 安装依赖",
        "以后请用简体中文回复",
        "以后提交前先格式化",
        "下次要合并前先 rebase 主分支",
        "往后这个项目统一用 tokio",
        "今后默认分支叫 main",
        "统一用英文写 commit message",
        "默认用 4 空格缩进",
        "每次都要先构建再打包",
        "一律走 kiana-json 序列化",
        "以后别直接 push master",
        "别再往 main 分支推代码",
        "不要在测试里写死 sleep",
    ];
    let recognized = cases
        .iter()
        .filter(|text| classify_memory_request(text).is_some())
        .count();
    assert!(recognized >= 28, "recognized {recognized}/30");
    for text in cases {
        assert!(!claims_memory_saved(text));
    }
    assert!(
        classify_memory_request("以后都用英文回复")
            .unwrap()
            .body
            .contains("英文回复")
    );
}

#[test]
fn ignores_questions_negations_and_normal_code_talk() {
    for text in [
        "别记住这个值，只是临时变量",
        "不要记住上面的密码",
        "怎么让模型记住上下文？",
        "为什么编译器要记住变量类型？",
        "这段代码用来记住用户选择的语言，为什么放在缓存里",
        "如何记住一个闭包的状态",
        "你刚才记住了什么吗？",
        "帮我记一下这道题为什么选 B 吗？",
        "普通的代码讨论，没有下指令",
        "变量名就叫 remember_user，理解这段 Rust 代码",
    ] {
        assert!(
            classify_memory_request(text).is_none(),
            "unexpected match: {text}"
        );
    }
    assert!(claims_memory_saved("我已经记住了这条规则"));
    assert!(claims_memory_saved("好的，已记住。"));
    assert!(claims_memory_saved("我记住了，下次照做。"));
    assert!(!claims_memory_saved("这段代码用来记住上下文"));
    assert!(!claims_memory_saved("要怎样才能记住一个值"));
}

#[test]
fn blocks_keys_passwords_and_tokens_but_allows_plain_facts() {
    for secret in [
        "API key 是 sk-abcdefghijklmnop1234567890",
        "密码是 password=hunter2secret",
        "数据库 password: SuperSecret99",
        "password：我的口令abc123",
        "token = ghp_abcdefghijklmnopqrstuvwxyz123456",
        "私钥 -----BEGIN OPENSSH PRIVATE KEY-----\nabc",
    ] {
        assert!(contains_secret(secret), "should detect secret: {secret}");
    }
    for plain in [
        "提交信息写英文",
        "密码轮换每季度做一次",
        "token 预算是 2000",
        "password=<你的密码>",
    ] {
        assert!(!contains_secret(plain), "false positive: {plain}");
    }
}

/// 这些话是要模型干活。以前程序把它们当成“记住”收走，模型一个字也没收到。
#[test]
fn leaves_work_for_the_model() {
    for text in [
        "把 check.py 的报错修好，修完不要再改别的文件",
        "登录页每次都要点两下才能进，帮我查查",
        "把所有 var 一律换成 const",
        "每次都报同一个错",
        "永远卡在加载页面",
        "别再改了",
        "以后别这样了，先把 README 改回来",
        "请记录每次请求的耗时",
        "记住用户上次选的语言，重启后恢复",
        "修好登录页，记住不要动样式",
        "记住部署前要先跑迁移，然后把 README 改了",
        "第01轮请记住这个要求。核对中文回复。",
    ] {
        assert_eq!(classify_memory_request(text), None, "{text}");
    }
    let long = format!("记住：{}", "很长".repeat(MAX_BODY_CHARS));
    assert_eq!(classify_memory_request(&long), None);
}

#[test]
fn only_an_explicit_request_skips_the_model() {
    let request = |body: &str, only| {
        Some(MemoryRequest {
            body: body.into(),
            only,
        })
    };
    for (text, body) in [
        (
            "记住：提交信息写英文，标题不超过 50 字",
            "提交信息写英文，标题不超过 50 字",
        ),
        ("把这个存进记忆：日志统一 JSON", "日志统一 JSON"),
        ("存到记忆里：接口前缀是 /api/v2", "接口前缀是 /api/v2"),
        ("请记得合并前跑测试", "合并前跑测试"),
        ("请记住不要再往 main 推", "不要再往 main 推"),
    ] {
        assert_eq!(classify_memory_request(text), request(body, true), "{text}");
    }
    // 规矩连同“别再”一起存，意思不能反。
    for text in ["别再往 main 分支推代码", "以后不要用 npm", "统一用 pnpm"] {
        assert_eq!(
            classify_memory_request(text),
            request(text, false),
            "{text}"
        );
    }
}
