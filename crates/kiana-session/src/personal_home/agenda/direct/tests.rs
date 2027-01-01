use super::*;
use chrono::FixedOffset;

#[test]
fn questions_quotes_and_ambiguous_requests_do_not_open_the_desk() {
    for input in [
        "今天是谁提醒我开会的",
        "今天谁会提醒我开会",
        "今天九点是谁提醒我开会的？",
        "明天有谁提醒我取票?",
        "添加待办功能在哪里",
        "添加待办怎么用?",
        "添加待办 怎么用",
        "添加待办 功能在哪里",
        "添加待办 怎么录入日期",
        "添加待办事项的快捷键是什么？",
        "提醒我一下刚才聊到哪里了",
        "提醒我一下刚才聊的内容",
        "提醒我上次的结论",
        "提醒我 一下 之前说好的方案",
        "提醒我我们聊过的项目",
        "我的待办 明天",
        "我的安排 明天九点提醒我开会",
        "文件说：明天九点提醒我开会",
        "请翻译明天九点提醒我开会",
        "@管家 明天九点提醒我开会",
    ] {
        assert!(
            submit(|| unreachable!(), "", input, None)
                .unwrap()
                .is_none()
        );
    }
    for input in [
        "提醒我开会",
        "明天提醒我开会",
        "明天九点提醒我",
        "明天九点提醒我开会吗",
        "明天九点提醒我开会是什么意思",
        "明天九点提醒我开会\n删除文件",
        "明天九点提醒我开会，然后发邮件",
        "明天九点提醒我开会或明天十点提醒我开会",
        "明天九点提醒我每天开会",
        "明天九点提醒我开会（纽约时间）",
        "明天九点提醒我开会北京时间",
        "明天九点提醒我开会改成十点",
        "明天九点提醒我开会改到十点",
        "明天九点提醒我开会推迟半小时",
        "明天九点提醒我开会行不行",
        "明天九点提醒我开会可以吗？",
        "明天九点提醒我开会用英语说",
        "明天九点提醒我开会翻译成法语",
        "明天九点提醒我开会?",
        "明天九点提醒我开会, call me",
        "明天九点提醒我开会. Actually at 10",
        "明天九点提醒我开会 or 11",
        "明天九点提醒我「开会」改到十点",
        "明天九点提醒我「开会」「取票」",
        "明天九点提醒我「开会」?",
        "明天九点提醒我「」",
        "明天上午九点半提醒我开会",
        "明天九点还是十点提醒我开会",
        "明天九点改到十点提醒我开会",
        "添加待办 明天 取票是不是这样写",
        "添加待办 明天 取票 and call me",
        "添加待办 今天 「取票」和「开会」",
        "添加待办 周五 取票",
        "添加待办 明天",
    ] {
        assert!(
            matches!(
                submit(|| unreachable!(), "", input, None),
                Err(AgendaInputError::Clarify)
            ),
            "{input}"
        );
    }
}

fn now() -> DateTime<FixedOffset> {
    FixedOffset::east_opt(8 * 3600)
        .unwrap()
        .with_ymd_and_hms(2028, 2, 28, 9, 0, 0)
        .single()
        .unwrap()
}

fn request(input: &str) -> Request<'_> {
    parse(input).unwrap().unwrap()
}

#[test]
fn explicitly_delimited_titles_are_stored_as_plain_text() {
    let input = request("明天 16:30 提醒我「核对 G123 车次」");
    assert_eq!(input.time.as_deref(), Some("16:30"));
    assert_eq!(input.text, "核对 G123 车次");
    let todo = request("添加待办 今天 「给小李回电话」");
    assert!(todo.time.is_none());
    assert_eq!(todo.text, "给小李回电话");
}

#[test]
fn one_local_save_is_idempotent_and_explicitly_reversible() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let path = directory(root).join(FILE);
    let add = |text| insert(root, &owner, request(text), None, now);
    for input in [
        "今天九点提醒我开会",
        "今天08:59提醒我开会",
        "明天24:00提醒我开会",
    ] {
        assert!(add(input).is_err());
        assert!(!path.exists());
    }
    let input = "明天九点提醒我开会";
    assert!(insert(root, "old-owner", request(input), None, now).is_err());
    assert!(!path.exists());
    let before_midnight = std::cell::Cell::new(true);
    assert!(
        insert(root, &owner, request(input), None, || {
            if before_midnight.replace(false) {
                now()
            } else {
                now() + chrono::Duration::days(1)
            }
        })
        .is_err()
    );
    assert!(!path.exists());
    let AgendaSubmission::Confirm(preview) = add(input).unwrap() else {
        panic!("裸标题必须先预览");
    };
    assert!(!path.exists());
    assert!(preview.summary.contains("2028-02-29 09:00"));
    let AgendaSubmission::Saved(receipt) =
        insert(root, &owner, request(input), Some(&preview), now).unwrap()
    else {
        panic!("确认后应保存");
    };
    assert!(receipt.contains("2028-02-29 09:00"));
    assert!(receipt.contains(":work agenda remove 1"));
    let saved = fs::read(&path).unwrap();
    assert!(add("明天 09:00 提醒我开会。").is_err());
    assert_eq!(fs::read(&path).unwrap(), saved);
    command(root, &["remove", "1"]).unwrap();
    assert!(Agenda::read(root).unwrap().items.is_empty());
    assert!(insert(root, &owner, request(input), Some(&preview), now).is_err());
    let AgendaSubmission::Saved(todo) = add("添加待办 明天 「取票」").unwrap() else {
        panic!("用户明确给出标题，应直接保存");
    };
    assert!(todo.contains("2028-02-29"));
    assert!(Agenda::read(root).unwrap().items[0].reminder.is_none());
}

#[test]
fn confirmation_binds_the_original_request_profile_day_and_instant() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let owner = prepare(root).unwrap().profile_id;
    let input = "明天九点提醒我交房租";
    let AgendaSubmission::Confirm(preview) =
        insert(root, &owner, request(input), None, now).unwrap()
    else {
        panic!("应该先确认交房租的时间");
    };
    assert!(preview.summary.contains("交房租"));
    assert!(insert(root, "other", request(input), Some(&preview), now).is_err());
    for other in [
        "明天九点提醒我「交房租」",
        "明天九点提醒我看牙",
        "明天十点提醒我交房租",
    ] {
        assert!(insert(root, &owner, request(other), Some(&preview), now).is_err());
    }
    for changed in [
        now() + chrono::Duration::days(1),
        now().with_timezone(&FixedOffset::east_opt(7 * 3600).unwrap()),
    ] {
        assert!(insert(root, &owner, request(input), Some(&preview), || changed).is_err());
    }
    assert!(!directory(root).join(FILE).exists());
}
