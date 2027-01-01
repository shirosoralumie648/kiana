//! Only the host can attach exclusions taken from a complete, redacted user quote.
use super::*;
use crate::work_d0::control::protection::TEST_FILES;

const NEGATIVE: &[&str] = &[
    "不要", "别", "禁止", "不得", "不可", "不能", "不许", "不准", "勿", "切勿", "严禁", "do not ",
    "don't ", "never ",
];

const TEST_OBJECTS: &[&str] = &["任何测试文件", "测试文件", "测试代码", "测试用例"];
const EDIT_VERBS: &[&str] = &["改动", "改", "修改", "更改", "动", "碰"];

fn after_negative(text: &str) -> Option<&str> {
    let start = text.trim_start_matches('请').trim_start();
    let start = start.strip_prefix("please ").unwrap_or(start);
    if ["别名", "别的", "别人", "别处"]
        .iter()
        .any(|p| start.starts_with(p))
    {
        return None;
    }
    NEGATIVE
        .iter()
        .find_map(|p| start.strip_prefix(p))
        .map(str::trim)
}

fn object_first(text: &str) -> Option<&str> {
    TEST_OBJECTS
        .iter()
        .find_map(|object| after_negative(text.strip_prefix(object)?))
}

fn negative(text: &str) -> bool {
    after_negative(&text.to_ascii_lowercase()).is_some() || object_first(text).is_some()
}

// If an instruction is embedded without a clear boundary, carry the whole
// clause for human review. Do not guess its subject or promote a quotation.
fn embedded_negative(sentence: &str) -> bool {
    let lower = sentence.to_ascii_lowercase();
    NEGATIVE.iter().any(|marker| {
        lower.match_indices(*marker).any(|(index, _)| {
            let before = &lower[..index];
            let after = &lower[index..];
            if before.ends_with(['“', '‘', '"', '\'', '`'])
                || (*marker == "别" && before.ends_with(['特', '分', '识', '差', '区']))
            {
                return false;
            }
            negative(after)
        })
    })
}

fn exclusions(text: &str) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    // Preserve periods in paths and retain the user's terminal punctuation.
    for sentence in text
        .split(['。', '；', ';', '，', ',', '\n', '!', '！'])
        .flat_map(|part| part.split_inclusive(". "))
    {
        let sentence = sentence.trim();
        let exclusion = if negative(sentence) {
            sentence
        } else if let Some(tail) = [
            "但是", "但", "并且", "且", "并", "同时", "也", "千万", "一定", "绝对", "另外", " ",
        ]
        .iter()
        .flat_map(|join| sentence.match_indices(*join))
        .map(|(position, join)| sentence[position + join.len()..].trim())
        .filter(|tail| negative(tail))
        .max_by_key(|tail| tail.len())
        {
            tail
        } else if embedded_negative(sentence) {
            sentence
        } else {
            continue;
        };
        if !items.iter().any(|item| item == exclusion) {
            items.push(exclusion.to_owned());
        }
    }
    items
}

fn check(text: &str) -> &str {
    let lower = text.trim_end_matches('.').to_ascii_lowercase();
    let test_rule = after_negative(&lower).is_some_and(|rule| {
        EDIT_VERBS.iter().any(|verb| {
            rule.strip_prefix(verb)
                .is_some_and(|object| TEST_OBJECTS.contains(&object.trim()))
        }) || matches!(
            rule,
            "modify test files" | "change test files" | "change tests"
        )
    });
    if test_rule || object_first(&lower).is_some_and(|verb| EDIT_VERBS.contains(&verb)) {
        TEST_FILES
    } else {
        text
    }
}

impl Proposal {
    pub(crate) fn attach_quote(&mut self, quote: Quote) -> Result<()> {
        if quote.excerpt.is_none() {
            for delivery in std::iter::once(&mut self.delivery)
                .chain(self.parallel.iter_mut().map(|peer| &mut peer.delivery))
            {
                delivery.user_exclusions = Some(exclusions(&quote.text));
                if !delivery.valid() {
                    return Err("用户禁止事项过长或超过八条，请拆分派工。".into());
                }
            }
        }
        self.origin.push(quote);
        Ok(())
    }
}

impl Delivery {
    pub(in crate::personal_home::portfolio) fn sources_match(
        &self,
        origin: &[Quote],
        version: u32,
    ) -> bool {
        let Some(items) = &self.user_exclusions else {
            return true;
        };
        if version < SCOPE_VERSION
            || origin.is_empty()
            || origin.iter().any(|q| q.excerpt.is_some())
        {
            return false;
        }
        let mut expected = Vec::new();
        for quote in origin {
            for item in exclusions(&quote.text) {
                if !expected.contains(&item) {
                    expected.push(item);
                }
            }
        }
        &expected == items
    }

    pub(in crate::personal_home::portfolio) fn frozen(&self) -> Vec<&str> {
        let Some(items) = &self.user_exclusions else {
            return self.out_of_scope.iter().map(String::as_str).collect();
        };
        let mut result = Vec::new();
        for rule in items.iter().map(|item| check(item)).chain(
            self.out_of_scope
                .iter()
                .map(|item| item.trim())
                .filter(|text| text.starts_with("protect-file:") || *text == TEST_FILES),
        ) {
            if !result.contains(&rule) {
                result.push(rule);
            }
        }
        result
    }

    pub(in crate::personal_home::portfolio) fn add_exclusions(
        &mut self,
        quote: &Quote,
    ) -> Result<()> {
        if let Some(items) = &mut self.user_exclusions {
            for item in exclusions(&quote.text) {
                if !items.contains(&item) {
                    items.push(item);
                }
            }
            if !self.valid() {
                return Err("用户禁止事项过长或超过八条，请拆分派工。".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn do_not_promote_paraphrases_or_accept_an_incomplete_scope() {
        let raw = json!({"project":"demo", "objective":"修好 inventory.py", "deliverable":"代码",
            "out_of_scope":["禁止提交代码"], "acceptanceCriteria":["file:inventory.py exists"]});
        let mut proposal = Proposal::parse(raw.clone(), "修好代码").unwrap();
        proposal
            .attach_quote(capture(1, "entry", "修好代码", "").unwrap())
            .unwrap();
        assert!(proposal.delivery.frozen().is_empty());
        assert!(
            proposal
                .delivery
                .prompt("修好代码")
                .contains("禁止提交代码")
        );
        let mut incomplete = Proposal::parse(raw.clone(), "修好代码").unwrap();
        let mut quote = capture(1, "entry", "修好代码", "").unwrap();
        quote.excerpt = Some("截取部分".into());
        incomplete.attach_quote(quote).unwrap();
        assert_eq!(incomplete.delivery.frozen(), ["禁止提交代码"]);
        let mut forged = raw;
        forged["userExclusions"] = json!(["别改代码"]);
        assert!(Proposal::parse(forged, "修好代码").is_err());
    }

    #[test]
    fn preserve_later_sentences_and_redact_repeated_user_instructions() {
        for (message, expected) in [
            (
                "Fix demo. Do not change test files.",
                "Do not change test files.",
            ),
            ("请修好 demo 不要改测试文件", "不要改测试文件"),
            ("请修好 demo\n不要改测试文件", "不要改测试文件"),
            (
                "修好 demo. Please do not change test files.",
                "Please do not change test files.",
            ),
        ] {
            let mut proposal = Proposal::parse(
                json!({
                    "project":"demo", "objective":"Fix demo", "deliverable":"patch",
                    "out_of_scope":[expected, "不要复制 token=sk-xyz123"],
                    "acceptanceCriteria":["file:demo.py exists"]
                }),
                message,
            )
            .unwrap();
            proposal
                .attach_quote(capture(1, "entry", message, "").unwrap())
                .unwrap();
            assert_eq!(
                proposal
                    .delivery
                    .user_exclusions
                    .as_ref()
                    .unwrap()
                    .as_slice(),
                &[expected]
            );
            assert_eq!(proposal.delivery.frozen(), [TEST_FILES]);
            let prompt = proposal.delivery.prompt("Fix demo");
            assert!(!prompt.contains("xyz123"));
            assert!(prompt.contains("[redacted]"));
        }
    }

    #[test]
    fn never_rewrite_a_redacted_protected_path() {
        let raw = json!({"project":"demo", "objective":"修好 demo", "deliverable":"代码",
            "out_of_scope":["protect-file:token=sk-xyz123"], "acceptanceCriteria":["file:demo.py exists"]});
        assert!(Proposal::parse(raw, "修好代码").is_err());
    }

    #[test]
    fn only_unambiguous_test_file_instructions_get_an_automatic_guard() {
        assert_eq!(
            exclusions("修好demo不要动测试文件"),
            ["修好demo不要动测试文件"]
        );
        assert_eq!(check("修好demo不要动测试文件"), "修好demo不要动测试文件");
        assert_eq!(
            exclusions("修完代码但别动测试文件，别加无关功能"),
            ["别动测试文件", "别加无关功能"]
        );
        assert_eq!(
            exclusions("修好程序并且不要改测试文件，另外别推送"),
            ["不要改测试文件", "别推送"]
        );
        assert_eq!(check("别动测试文件"), TEST_FILES);
        assert_eq!(check("请勿修改任何测试文件"), TEST_FILES);
        assert_eq!(check("测试文件不要改"), TEST_FILES);
        assert_eq!(
            exclusions("别名是 demo，测试文件不要改"),
            ["测试文件不要改"]
        );
        assert_eq!(
            exclusions("Please do not change test files."),
            ["Please do not change test files."]
        );
        assert_eq!(check("不要改测试文件和说明"), "不要改测试文件和说明");
        assert!(exclusions("文档里写“不要修改测试文件”").is_empty());
    }
}
