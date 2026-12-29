//! 按任务推荐模型：省钱 / 均衡 / 最好三档。
//!
//! 纯逻辑模块：不读配置、不访问网络、没有状态。调用方把当前任务和每个候选模型的
//! 已知事实传进来，这里只做确定性的筛选、排序和中文理由。规则是启发式的，
//! 不保证成功率或费用最优。

use kiana_ai::types::{Model, ModelType};
use std::cmp::Ordering;

/// `/model` 顶部三档选择的固定顺序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelTier {
    Cheap,
    Balanced,
    Best,
}

impl ModelTier {
    pub const ALL: [ModelTier; 3] = [ModelTier::Cheap, ModelTier::Balanced, ModelTier::Best];

    pub fn label(self) -> &'static str {
        match self {
            ModelTier::Cheap => "省钱",
            ModelTier::Balanced => "均衡",
            ModelTier::Best => "最好",
        }
    }
}

/// 当前任务的已知信息，由调用方从会话里取。
#[derive(Debug, Clone, Copy, Default)]
pub struct TaskContext<'a> {
    /// 最后一条用户消息的文本。
    pub prompt: &'a str,
    /// 最后一条用户消息里的图片数量。
    pub image_count: usize,
    /// 会话消息条数。
    pub message_count: usize,
    /// 是否处于长任务（例如进行中的 /goal）。
    pub long_task: bool,
}

/// 调用方查到的模型事实。`Model` 里没有的字段由调用方补。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModelFacts {
    /// 能否输入图片。
    pub image_input: bool,
    /// 能否调用工具。`None` 是目录没写，不等于不支持。
    pub tools: Option<bool>,
    /// 价格是否已知。未知价格不能当成免费。
    pub price_known: bool,
}

/// 一条推荐：选中的模型、档位和中文理由。
#[derive(Debug, Clone, PartialEq)]
pub struct Recommendation {
    pub model: Model,
    pub tier: ModelTier,
    pub reason: String,
}

/// 长任务认为「够长」的上下文窗口：64K token。
const LONG_CONTEXT_TOKENS: u64 = 64_000;
/// 消息条数超过这个数就当作长任务。
const LONG_TASK_MESSAGES: usize = 20;

const IMAGE_HINTS: &[&str] = &[
    "截图",
    "图片",
    "看图",
    "看屏幕",
    "屏幕",
    "screenshot",
    "image",
    "photo",
];
const CODE_HINTS: &[&str] = &[
    "代码",
    "改文件",
    "修复",
    "重构",
    "实现",
    "写文件",
    "跑测试",
    "测试",
    "编译",
    "函数",
    "报错",
    "bug",
    "refactor",
    "implement",
    "fix",
    "test",
    "build",
    "code",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Needs {
    image: bool,
    tools: bool,
    long_context: bool,
}

fn task_needs(task: &TaskContext<'_>) -> Needs {
    let text = task.prompt.to_lowercase();
    let image = task.image_count > 0 || IMAGE_HINTS.iter().any(|hint| text.contains(hint));
    let coding = CODE_HINTS.iter().any(|hint| text.contains(hint));
    let long = task.long_task || task.message_count > LONG_TASK_MESSAGES;
    Needs {
        image,
        tools: coding || long,
        long_context: coding || long,
    }
}

fn is_chat(model: &Model) -> bool {
    matches!(model.model_type, None | Some(ModelType::Chat))
}

fn eligible(facts: &ModelFacts, needs: &Needs) -> bool {
    if needs.image && !facts.image_input {
        return false;
    }
    if needs.tools && facts.tools == Some(false) {
        return false;
    }
    true
}

fn price_sum(model: &Model) -> f64 {
    model.cost.input + model.cost.output
}

fn price_known_rank(facts: &ModelFacts) -> u8 {
    if facts.price_known { 0 } else { 1 }
}

fn tools_rank(facts: &ModelFacts) -> u8 {
    match facts.tools {
        Some(true) => 0,
        None => 1,
        Some(false) => 2,
    }
}

/// 长任务优先 context_window ≥ 64K 的候选；没有候选满足时放宽，不返回空。
fn shortlist<'a>(
    candidates: Vec<(&'a Model, ModelFacts)>,
    needs: &Needs,
) -> Vec<(&'a Model, ModelFacts)> {
    if !needs.long_context {
        return candidates;
    }
    let long: Vec<_> = candidates
        .iter()
        .copied()
        .filter(|(model, _)| model.context_window.unwrap_or(0) >= LONG_CONTEXT_TOKENS)
        .collect();
    if long.is_empty() { candidates } else { long }
}

/// 三档推荐。`facts` 由调用方从模型运行时里查（图片输入、工具、价格是否已知）。
pub fn recommend(
    models: &[Model],
    facts: impl Fn(&Model) -> ModelFacts,
    tier: ModelTier,
    task: &TaskContext<'_>,
) -> Option<Recommendation> {
    let needs = task_needs(task);
    let candidates: Vec<(&Model, ModelFacts)> = models
        .iter()
        .filter(|model| is_chat(model))
        .map(|model| (model, facts(model)))
        .filter(|(_, facts)| eligible(facts, &needs))
        .collect();
    let candidates = shortlist(candidates, &needs);
    if candidates.is_empty() {
        return None;
    }
    let chosen = match tier {
        ModelTier::Cheap => cheapest(&candidates, &needs),
        ModelTier::Balanced => balanced(&candidates),
        ModelTier::Best => strongest(&candidates, &needs),
    }?;
    Some(Recommendation {
        model: chosen.0.clone(),
        tier,
        reason: reason_for(tier, &needs, chosen.0, &chosen.1, candidates.len()),
    })
}

/// 省钱：满足条件里价格最低。需要工具时 `tools == Some(true)` 排在 `None` 前。
fn cheapest<'a>(
    candidates: &[(&'a Model, ModelFacts)],
    needs: &Needs,
) -> Option<(&'a Model, ModelFacts)> {
    candidates.iter().copied().min_by(|(a, af), (b, bf)| {
        let mut order = Ordering::Equal;
        if needs.tools {
            order = tools_rank(af).cmp(&tools_rank(bf));
        }
        order
            .then_with(|| price_known_rank(af).cmp(&price_known_rank(bf)))
            .then_with(|| price_sum(a).total_cmp(&price_sum(b)))
            .then_with(|| a.provider.cmp(&b.provider))
            .then_with(|| a.id.cmp(&b.id))
    })
}

/// 均衡：按价格排序取中位（偶数个候选取靠前的中位）。不按工具能力再筛，和另外两档一致。
fn balanced<'a>(candidates: &[(&'a Model, ModelFacts)]) -> Option<(&'a Model, ModelFacts)> {
    let mut pool = candidates.to_vec();
    pool.sort_by(|(a, af), (b, bf)| {
        price_known_rank(af)
            .cmp(&price_known_rank(bf))
            .then_with(|| price_sum(a).total_cmp(&price_sum(b)))
            .then_with(|| a.provider.cmp(&b.provider))
            .then_with(|| a.id.cmp(&b.id))
    });
    pool.get((pool.len() - 1) / 2).copied()
}

/// 最好：能力最强。工具调用、推理、上下文窗口依次优先；同能力取价格更高者。
fn strongest<'a>(
    candidates: &[(&'a Model, ModelFacts)],
    needs: &Needs,
) -> Option<(&'a Model, ModelFacts)> {
    candidates.iter().copied().min_by(|(a, af), (b, bf)| {
        let mut order = Ordering::Equal;
        if needs.tools {
            order = tools_rank(af).cmp(&tools_rank(bf));
        }
        order
            .then_with(|| (b.reasoning == Some(true)).cmp(&(a.reasoning == Some(true))))
            .then_with(|| {
                b.context_window
                    .unwrap_or(0)
                    .cmp(&a.context_window.unwrap_or(0))
            })
            .then_with(|| price_known_rank(af).cmp(&price_known_rank(bf)))
            .then_with(|| price_sum(b).total_cmp(&price_sum(a)))
            .then_with(|| a.provider.cmp(&b.provider))
            .then_with(|| a.id.cmp(&b.id))
    })
}

fn reason_for(
    tier: ModelTier,
    needs: &Needs,
    chosen: &Model,
    facts: &ModelFacts,
    candidates: usize,
) -> String {
    let task = if needs.image {
        "任务含图片，需要支持图片输入"
    } else if needs.tools {
        "任务需要改代码或较长上下文，需要工具调用"
    } else {
        "简单问答，没有图片或工具要求"
    };
    let pick = match tier {
        ModelTier::Cheap => format!("{candidates} 个候选里价格最低"),
        ModelTier::Balanced => format!("{candidates} 个候选里价格居中"),
        ModelTier::Best => format!("{candidates} 个候选里能力最强"),
    };
    let price = if facts.price_known {
        format!(
            "输入 ${:.2} + 输出 ${:.2} / 百万 token",
            chosen.cost.input, chosen.cost.output
        )
    } else {
        "价格未知，不按免费算".to_owned()
    };
    let context = chosen.context_window.map_or_else(
        || "上下文未知".to_owned(),
        |tokens| format!("上下文 {tokens} token"),
    );
    let tools = match facts.tools {
        Some(true) => "支持工具调用",
        Some(false) => "不支持工具调用",
        None => "工具调用未标注",
    };
    format!(
        "{task}；{pick}：{}/{}（{price}，{context}，{tools}）",
        chosen.provider, chosen.id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, input: f64, output: f64) -> Model {
        let mut m = Model::default();
        m.id = id.into();
        m.provider = "p".into();
        m.cost.input = input;
        m.cost.output = output;
        m
    }

    fn facts(image_input: bool, tools: Option<bool>, price_known: bool) -> ModelFacts {
        let mut f = ModelFacts::default();
        f.image_input = image_input;
        f.tools = tools;
        f.price_known = price_known;
        f
    }

    #[test]
    fn vision_task_never_picks_cheaper_text_only_model() {
        let all = [model("cheap", 0.1, 0.1), model("vision", 1.0, 1.0)];
        let mut task = TaskContext::default();
        task.prompt = "看看这个截图";
        task.image_count = 1;
        let f = |m: &Model| facts(m.id == "vision", Some(true), true);
        let rec = recommend(&all, f, ModelTier::Cheap, &task).unwrap();
        assert_eq!(rec.model.id, "vision");
        assert!(rec.reason.contains("图片"));
        assert!(recommend(&all[..1], f, ModelTier::Cheap, &task).is_none());
    }

    #[test]
    fn simple_question_three_tiers_pick_lowest_middle_strongest() {
        let mut a = model("a", 1.0, 1.0);
        let mut b = model("b", 5.0, 5.0);
        let mut c = model("c", 10.0, 10.0);
        a.context_window = Some(32_000);
        b.context_window = Some(100_000);
        b.reasoning = Some(true);
        c.context_window = Some(200_000);
        c.reasoning = Some(true);
        let all = [a, b, c];
        let f = |_: &Model| facts(false, Some(true), true);
        let task = TaskContext::default();
        let cheap = recommend(&all, f, ModelTier::Cheap, &task).unwrap();
        let balanced = recommend(&all, f, ModelTier::Balanced, &task).unwrap();
        let best = recommend(&all, f, ModelTier::Best, &task).unwrap();
        let ids = (
            cheap.model.id.as_str(),
            balanced.model.id.as_str(),
            best.model.id.as_str(),
        );
        assert_eq!(ids, ("a", "b", "c"));
        assert!(cheap.reason.contains("价格最低") && best.reason.contains("能力最强"));
    }

    #[test]
    fn simple_question_three_tiers_agree_on_tools_false_models() {
        let all = [
            model("cheap", 1.0, 1.0),
            model("mid", 2.0, 2.0),
            model("dear", 3.0, 3.0),
        ];
        let f = |m: &Model| facts(false, Some(m.id != "mid"), true);
        let task = TaskContext::default();
        let pick = |tier| recommend(&all, f, tier, &task).unwrap().model.id;
        assert_eq!(pick(ModelTier::Cheap), "cheap");
        assert_eq!(pick(ModelTier::Balanced), "mid");
        assert_eq!(pick(ModelTier::Best), "dear");
    }

    #[test]
    fn code_task_excludes_no_tools_model_and_prefers_long_context() {
        let mut no_tools = model("no-tools", 0.1, 0.1);
        no_tools.context_window = Some(200_000);
        let mut small = model("small", 1.0, 1.0);
        small.context_window = Some(8_000);
        let mut big = model("big", 2.0, 2.0);
        big.context_window = Some(128_000);
        let all = [no_tools, small, big];
        let f = |m: &Model| {
            let tools = if m.id == "no-tools" {
                Some(false)
            } else {
                Some(true)
            };
            facts(false, tools, true)
        };
        let mut task = TaskContext::default();
        task.prompt = "帮我改代码修这个 bug";
        let rec = recommend(&all, f, ModelTier::Cheap, &task).unwrap();
        assert_eq!(rec.model.id, "big");
        assert!(rec.reason.contains("工具"));
    }

    #[test]
    fn unknown_price_is_not_free_and_sorts_last() {
        let mut unknown = model("unknown", 0.0, 0.0);
        unknown.context_window = Some(100_000);
        let known = model("known", 3.0, 3.0);
        let all = [unknown, known];
        let task = TaskContext::default();
        let f = |m: &Model| facts(false, Some(true), m.id == "known");
        let rec = recommend(&all, f, ModelTier::Cheap, &task).unwrap();
        assert_eq!(rec.model.id, "known");
        let rec = recommend(
            &all[..1],
            |_| facts(false, Some(true), false),
            ModelTier::Cheap,
            &task,
        );
        assert!(rec.unwrap().reason.contains("价格未知"));
    }

    #[test]
    fn no_candidate_returns_none() {
        let text = model("text", 1.0, 1.0);
        let mut task = TaskContext::default();
        task.prompt = "看截图";
        let f = |_: &Model| facts(false, Some(true), true);
        assert!(recommend(&[text], f, ModelTier::Best, &task).is_none());
        assert!(recommend(&[], f, ModelTier::Best, &task).is_none());
    }

    #[test]
    fn ties_are_stable_and_reason_names_model() {
        let mut a = model("same", 2.0, 2.0);
        a.provider = "b".into();
        let mut b = model("same", 2.0, 2.0);
        b.provider = "a".into();
        let task = TaskContext::default();
        let rec = recommend(
            &[a, b],
            |_| facts(false, Some(true), true),
            ModelTier::Cheap,
            &task,
        )
        .unwrap();
        assert_eq!(rec.model.provider, "a");
        assert!(rec.reason.contains("a/same") && rec.reason.contains("简单问答"));
    }
}
