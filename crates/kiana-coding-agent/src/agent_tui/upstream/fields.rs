//! Model editing only copies descriptive fields. A remote catalog may supply
//! limits or capabilities, never headers, an endpoint or a credential command.
use super::*;
use kiana_ai::providers::catalog;
use kiana_config::models::remote_catalog::OfferedModel;
use serde_json::Map;

pub(super) const APIS: [(&str, &str); 4] = [
    ("openai-completions", "OpenAI 兼容"),
    ("openai-responses", "OpenAI Responses"),
    ("anthropic-messages", "Anthropic"),
    ("google-generative-ai", "Gemini"),
];
const LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const NAMES: [&str; 7] = [
    "协议",
    "上下文长度",
    "最大输出",
    "支持推理",
    "推理档位",
    "接收图片",
    "价格",
];
const FIELDS: [&str; 7] = [
    "api",
    "contextWindow",
    "maxTokens",
    "reasoning",
    "thinkingLevelMap",
    "input",
    "cost",
];

pub(super) fn next_api(current: &str, forward: bool) -> &'static str {
    let index = APIS.iter().position(|p| p.0 == current).unwrap_or_default();
    APIS[menu::cycle(index, APIS.len(), forward)].0
}

fn map_levels(names: &[&str]) -> Result<Value, String> {
    if names.is_empty() || names.iter().any(|name| !LEVELS.contains(name)) {
        return Err(format!("请用逗号分隔档位，可选 {}", LEVELS.join(", ")));
    }
    let mut map = Map::new();
    for key in LEVELS {
        map.insert(
            key.into(),
            if names.contains(&key) {
                json!(key)
            } else {
                Value::Null
            },
        );
    }
    Ok(Value::Object(map))
}

fn price(s: &str) -> Result<Value, String> {
    let amounts: Vec<_> = s
        .split([',', '，', ' '])
        .filter(|v| !v.is_empty())
        .map(|v| v.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0))
        .collect::<Option<_>>()
        .ok_or("请输入非负数")?;
    if !matches!(amounts.len(), 2 | 4) {
        return Err("按每百万 token 的美元价输入 输入,输出 或 输入,输出,缓存读,缓存写".into());
    }
    Ok(
        json!({"input":amounts[0], "output":amounts[1], "cacheRead":amounts.get(2).copied().unwrap_or_default(), "cacheWrite":amounts.get(3).copied().unwrap_or_default()}),
    )
}

pub(super) struct Row {
    pub value: Value,
    pub selected: bool,
    chat: bool,
    origin: [&'static str; 7],
}

impl Row {
    pub fn existing(value: &Value, api: &str) -> Self {
        let mut row = Self {
            value: value.clone(),
            selected: true,
            chat: true,
            origin: ["你改的"; 7],
        };
        for (n, field) in FIELDS.iter().enumerate() {
            if value[*field].is_null() {
                row.origin[n] = "未知";
            }
        }
        if value["api"].is_null() {
            row.put(0, json!(api), "渠道设置");
        }
        row
    }

    pub fn offered(offer: OfferedModel, api: &str, previous: Option<&Value>, new: bool) -> Self {
        let mut row = Self {
            value: json!({"id":offer.id}),
            selected: previous.is_some() || new && offer.chat,
            chat: offer.chat,
            origin: ["未知"; 7],
        };
        // Exact ID match only. The seed never creates a row or supplies a route.
        let seed = catalog::provider_ids()
            .iter()
            .filter_map(|p| catalog::get_model(p, &offer.id))
            .find(|v| v["api"] == api);
        if let Some(seed) = seed {
            for (i, field) in FIELDS.iter().enumerate().skip(1) {
                row.put(i, seed[*field].clone(), "参考值");
            }
        }
        let d = offer.declared;
        row.put(0, json!(api), "渠道设置");
        if let Some(name) = d.api.filter(|a| APIS.iter().any(|p| p.0 == a)) {
            row.put(0, json!(name), "上游返回");
        }
        row.put(1, json!(d.context_window), "上游返回");
        row.put(2, json!(d.max_tokens), "上游返回");
        row.put(3, json!(d.reasoning), "上游返回");
        if let Some(levels) = d.thinking_levels {
            let levels = json!(levels);
            let names: Vec<_> = levels
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if let Ok(map) = map_levels(&names) {
                row.put(4, map, "上游返回");
            }
        }
        if let Some(images) = d.image_input {
            row.put(5, modalities(images), "上游返回");
        }
        if let Some(tools) = d.tools {
            row.value["compat"] = json!({"supportsTools":tools});
        }
        row.put(6, json!(offer.cost), "上游返回");
        if let Some(old) = previous {
            for (name, v) in old.as_object().into_iter().flatten() {
                if let Some(i) = FIELDS.iter().position(|key| key == name) {
                    row.put(i, v.clone(), "你改的");
                } else {
                    row.value[name] = v.clone();
                }
            }
        }
        row
    }

    fn put(&mut self, i: usize, v: Value, origin: &'static str) {
        if !v.is_null() {
            self.value[FIELDS[i]] = v;
            self.origin[i] = origin;
        }
    }

    pub fn id(&self) -> &str {
        self.value["id"].as_str().unwrap_or("")
    }
    pub fn needs_context(&self) -> bool {
        self.value["contextWindow"].as_u64().is_none_or(|n| n == 0)
    }
    pub fn choice(&self, index: usize) -> Choice {
        let mark = if self.selected { "[x]" } else { "[ ]" };
        let mut hint = if self.chat {
            String::new()
        } else {
            "非对话  ".to_owned()
        };
        hint.push_str(&if self.needs_context() {
            "上下文待确认".into()
        } else {
            format!("{} · {}", self.display(1), self.origin[1])
        });
        Choice::new(index.to_string(), &format!("{mark} {}", self.id()), &hint)
    }

    pub fn display(&self, i: usize) -> String {
        let v = &self.value[FIELDS[i]];
        if v.is_null() {
            return String::new();
        }
        match i {
            0 => v.as_str().unwrap_or_default().into(),
            1 | 2 => v.to_string(),
            3 => yes(v.as_bool().unwrap_or_default()).into(),
            4 => LEVELS
                .into_iter()
                .filter(|name| v.get(*name).is_some_and(|n| !n.is_null()))
                .collect::<Vec<_>>()
                .join(","),
            5 => yes(v.as_array().is_some_and(|a| a.iter().any(|v| v == "image"))).into(),
            _ => ["input", "output", "cacheRead", "cacheWrite"]
                .map(|s| v[s].as_f64().unwrap_or_default().to_string())
                .join(","),
        }
    }

    pub fn fields(&self) -> Vec<Choice> {
        NAMES
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let value = self.display(i);
                Choice::new(
                    i.to_string(),
                    name,
                    &format!("{}  {}", self.origin[i], value),
                )
            })
            .collect()
    }

    pub fn toggle(&mut self, i: usize, forward: bool) -> bool {
        let value = match i {
            0 => json!(next_api(&self.display(0), forward)),
            3 => json!(self.value["reasoning"] != true),
            5 => modalities(self.display(5) != "是"),
            _ => return false,
        };
        self.put(i, value, "你改的");
        true
    }

    pub fn edit(&mut self, i: usize, text: &str) -> Result<(), String> {
        let v = match i {
            1 | 2 => json!(
                text.parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("请输入正整数 token 数")?
            ),
            4 => map_levels(
                &text
                    .split([',', '，', ' '])
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>(),
            )?,
            6 => price(text)?,
            _ => return Err("请选择要编辑的字段。".into()),
        };
        if i == 4 {
            if let Some(map) = self.value.get_mut("compat").and_then(Value::as_object_mut) {
                map.remove("thinkingSupportedLevels");
            }
            self.put(3, json!(text != "off"), "你改的");
        }
        self.put(i, v, "你改的");
        Ok(())
    }
}

fn yes(v: bool) -> &'static str {
    if v { "是" } else { "否" }
}
fn modalities(images: bool) -> Value {
    if images {
        json!(["text", "image"])
    } else {
        json!(["text"])
    }
}
