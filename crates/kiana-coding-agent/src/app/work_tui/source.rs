//! Source-grounded writing rows for the Work terminal: the extracted points,
//! their selection state, paragraph links and the exact source slice they open.
use super::*;

fn stance_label(stance: &str) -> &'static str {
    match stance {
        "refutes" => "反对",
        "supports" => "支持",
        _ => "要点",
    }
}

fn source_list(p: &Value) -> String {
    let list: Vec<String> = p["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let source = s["source"].as_str().unwrap_or_default();
            let start = s["start"].as_u64().unwrap_or(0);
            let end = s["end"].as_u64().unwrap_or(0);
            let version: String = s["version"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(8)
                .collect();
            format!("{source} {start}..{end} @{version}")
        })
        .collect();
    if list.is_empty() {
        "无来源".into()
    } else {
        list.join("；")
    }
}

fn source_point_item(p: &Value) -> Item {
    let id = p["id"].as_str().unwrap_or_default();
    let chosen = p["chosen"].as_bool().unwrap_or(false);
    let pending = p["pending"].as_bool().unwrap_or(false);
    let stance = stance_label(p["stance"].as_str().unwrap_or_default());
    let (title, detail) = if chosen {
        let text = p["text"].as_str().unwrap_or_default();
        let quote = p["quote"].as_str().unwrap_or_default();
        (
            format!("已选 {id} · {text}"),
            format!("「{quote}」 {}", source_list(p)),
        )
    } else {
        (
            format!("未选 {id} · {stance}"),
            "空格 勾选 · 勾选后 e 改写".to_owned(),
        )
    };
    let tag = if pending {
        format!("{stance} · 待核")
    } else {
        stance.to_owned()
    };
    Item::new(format!("source:point:{id}"), title, detail, tag)
}

fn source_link_item(k: usize, link: &Value) -> Item {
    let a = link["paragraph"][0].as_u64().unwrap_or(0);
    let b = link["paragraph"][1].as_u64().unwrap_or(0);
    let point = link["point"].as_str().unwrap_or_default();
    let source = link["source"].as_str().unwrap_or_default();
    let start = link["start"].as_u64().unwrap_or(0);
    let end = link["end"].as_u64().unwrap_or(0);
    let stale = link["stale"].as_bool().unwrap_or(false);
    let verified = link["verified"].as_bool().unwrap_or(false);
    let tag = if stale {
        "待重核"
    } else if verified {
        "可定位"
    } else {
        "未核实"
    };
    Item::new(
        format!("source:link:{k}"),
        format!("段落 {a}–{b} · 要点 {point} → {source}"),
        format!("{source} {start}..{end} · 回车看原文该版本切片"),
        tag,
    )
}

impl Ui {
    fn source_view(&self, run: &str) -> Option<Value> {
        let view = self.board.view();
        view["runs"]
            .as_array()?
            .iter()
            .find(|r| r["id"].as_str() == Some(run))?
            .get("sourceWriting")
            .cloned()
    }

    fn source_text(&self, run: &str, source: &str) -> Option<String> {
        let r = self.board.run(run).ok()?;
        if source == "@reference" {
            return r.source.as_ref().map(|s| s.text.clone());
        }
        if let Some(rest) = source.strip_prefix("knowledge:") {
            let (role, name) = rest.split_once(':')?;
            let role = r.roles.iter().find(|p| p.id == role)?;
            return role
                .knowledge
                .iter()
                .find(|k| k.name == name)
                .map(|k| k.text.clone());
        }
        let i = r.flow.steps.iter().position(|s| s.id == source)?;
        r.stages[i].output().map(|d| d.content().to_owned())
    }

    pub(super) fn source_items(&self, run: &str) -> Vec<Item> {
        let Some(v) = self.source_view(run) else {
            return vec![];
        };
        let mut items = vec![];
        let n = v["points"].as_array().map_or(0, |a| a.len());
        let confirmed = v["confirmed"].as_bool().unwrap_or(false);
        let invalid = v["invalid"].as_bool().unwrap_or(false);
        let state = if v["extracting"].as_bool().unwrap_or(false) {
            "提取中"
        } else if invalid {
            "声明无效"
        } else if !v["extracted"].as_bool().unwrap_or(false) {
            "待提取"
        } else if confirmed {
            "已确认"
        } else {
            "待确认"
        };
        let mut detail = format!(
            "步骤 {} · 待核 {} 个。勾选、改写后确认，才会开始起草。",
            v["step"].as_str().unwrap_or_default(),
            v["pending"].as_u64().unwrap_or(0)
        );
        if invalid {
            detail.push_str(" 声明无效：缺少 team-source-points 或解析失败，旧链接已作废。");
        }
        items.push(Item::new(
            "source:status",
            format!("资料写作要点 · {n} 个"),
            detail,
            state,
        ));
        for p in v["points"].as_array().into_iter().flatten() {
            items.push(source_point_item(p));
        }
        for p in v["userPoints"].as_array().into_iter().flatten() {
            let id = p["id"].as_str().unwrap_or_default();
            let text = p["text"].as_str().unwrap_or_default();
            let chosen = p["chosen"].as_bool().unwrap_or(false);
            items.push(Item::new(
                format!("source:user:{id}"),
                format!("{} {id} · {text}", if chosen { "已选" } else { "未选" }),
                "空格 勾选 · e 改写 · x 删除 · 无出处 · 与引文要点分开",
                if chosen { "已选" } else { "无出处" },
            ));
        }
        items.push(Item::new(
            "source:add",
            "＋ 新增无出处观点",
            "自己补充的观点不带引文，单独存放。",
            "新增",
        ));
        let cov = &v["coverage"];
        let chosen = cov["chosen"].as_array().map_or(0, |a| a.len());
        let written = cov["written"].as_array().map_or(0, |a| a.len());
        let unwritten: Vec<&str> = cov["unwritten"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        items.push(Item::new(
            "source:confirm",
            "确认要点，放行起草",
            format!("已选 {chosen} · 已写 {written} · 未写 {}", unwritten.len()),
            if confirmed { "已确认" } else { "待确认" },
        ));
        for (k, link) in v["links"].as_array().into_iter().flatten().enumerate() {
            items.push(source_link_item(k, link));
        }
        if !unwritten.is_empty() {
            items.push(Item::new(
                "source:unwritten",
                format!("已勾选但正文未写：{}", unwritten.join("、")),
                "反向覆盖 · 勾选了却没被成稿引用",
                "未写",
            ));
        }
        for pair in v["opposed"].as_array().into_iter().flatten() {
            let a = pair[0].as_str().unwrap_or_default();
            let b = pair[1].as_str().unwrap_or_default();
            items.push(Item::new(
                "source:opposed",
                format!("对立观点并排：{a} ↔ {b}"),
                "相反立场不合并，并列展示",
                "对立",
            ));
        }
        if v["stale"].as_bool().unwrap_or(false) {
            items.push(Item::new(
                "source:recheck",
                "按当前资料重新核对段落链接",
                "资料版本变了，旧链接只标待重核，不按相似句自动换绑。",
                "待重核",
            ));
        }
        items
    }

    pub(super) fn source_action(&mut self, k: &str, id: &str) -> Result<()> {
        let Page::Run(run) = self.page.clone() else {
            return Ok(());
        };
        let Some(v) = self.source_view(&run) else {
            return Ok(());
        };
        let step = v["step"].as_str().unwrap_or_default().to_owned();
        let what = id.strip_prefix("source:").unwrap_or_default();
        match what {
            "confirm" if k == "open" => {
                self.apply(Action::SourceConfirm { run, step })?;
                self.message = "已确认资料要点。".into();
            }
            "recheck" if k == "open" => {
                self.apply(Action::SourceRecheck { run, step })?;
                self.message = "已按当前资料版本重新核对。".into();
            }
            "add" if k == "open" => {
                self.form = Some(Form::source_text(&run, &step, None, ""));
            }
            _ => {
                if let Some(point) = what.strip_prefix("point:") {
                    self.source_point_action(k, &run, &step, point)?;
                } else if let Some(point) = what.strip_prefix("user:") {
                    self.source_user_action(k, &run, &step, point)?;
                } else if let Some(idx) = what.strip_prefix("link:") {
                    if k == "open" {
                        self.source_link(&run, idx)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn source_point_action(&mut self, k: &str, run: &str, step: &str, point: &str) -> Result<()> {
        let Some(v) = self.source_view(run) else {
            return Ok(());
        };
        let row = v["points"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"].as_str() == Some(point))
            .cloned();
        let chosen = row
            .as_ref()
            .and_then(|p| p["chosen"].as_bool())
            .unwrap_or(false);
        match k {
            " " | "space" | "c" => {
                self.apply(Action::SourceChoose {
                    run: run.to_owned(),
                    step: step.to_owned(),
                    point: point.to_owned(),
                    chosen: !chosen,
                })?;
            }
            "e" => {
                if !chosen {
                    self.message = "请先空格勾选该要点，再按 e 改写。".into();
                    return Ok(());
                }
                let text = row
                    .as_ref()
                    .and_then(|p| p["text"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                self.form = Some(Form::source_text(run, step, Some(point), &text));
            }
            "x" => {
                self.apply(Action::SourceDelete {
                    run: run.to_owned(),
                    step: step.to_owned(),
                    point: point.to_owned(),
                })?;
            }
            _ => {}
        }
        Ok(())
    }

    fn source_user_action(&mut self, k: &str, run: &str, step: &str, point: &str) -> Result<()> {
        let Some(v) = self.source_view(run) else {
            return Ok(());
        };
        let row = v["userPoints"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"].as_str() == Some(point))
            .cloned();
        let chosen = row
            .as_ref()
            .and_then(|p| p["chosen"].as_bool())
            .unwrap_or(false);
        match k {
            " " | "space" | "c" => {
                self.apply(Action::SourceChoose {
                    run: run.to_owned(),
                    step: step.to_owned(),
                    point: point.to_owned(),
                    chosen: !chosen,
                })?;
            }
            "e" => {
                let text = row
                    .as_ref()
                    .and_then(|p| p["text"].as_str())
                    .unwrap_or_default()
                    .to_owned();
                self.form = Some(Form::source_text(run, step, Some(point), &text));
            }
            "x" => {
                self.apply(Action::SourceDelete {
                    run: run.to_owned(),
                    step: step.to_owned(),
                    point: point.to_owned(),
                })?;
            }
            _ => {}
        }
        Ok(())
    }

    fn source_link(&mut self, run: &str, idx: &str) -> Result<()> {
        let Some(v) = self.source_view(run) else {
            return Ok(());
        };
        let idx: usize = idx.parse().unwrap_or(usize::MAX);
        let Some(link) = v["links"].as_array().and_then(|a| a.get(idx)).cloned() else {
            return Ok(());
        };
        let source = link["source"].as_str().unwrap_or_default();
        let point = link["point"].as_str().unwrap_or_default();
        let start = link["start"].as_u64().unwrap_or(0) as usize;
        let end = link["end"].as_u64().unwrap_or(0) as usize;
        let a = link["paragraph"][0].as_u64().unwrap_or(0) as usize;
        let b = link["paragraph"][1].as_u64().unwrap_or(0) as usize;
        let version = link["version"].as_str().unwrap_or_default();
        let stale = link["stale"].as_bool().unwrap_or(false);
        let (slice, paragraph) = if stale {
            (
                "（待重核，不显示当前版本的切片）".to_owned(),
                "（待重核）".to_owned(),
            )
        } else {
            let slice = self
                .source_text(run, source)
                .and_then(|t| t.get(start..end).map(str::to_owned))
                .unwrap_or_default();
            let step = v["step"].as_str().unwrap_or_default();
            let body = self
                .board
                .run(run)
                .ok()
                .and_then(|r| {
                    let i = r.flow.steps.iter().position(|s| s.id == step)?;
                    r.stages[i].output().map(|d| d.content().to_owned())
                })
                .unwrap_or_default();
            (slice, body.get(a..b).unwrap_or_default().to_owned())
        };
        let text_of = v["points"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"].as_str() == Some(point))
            .and_then(|p| p["text"].as_str())
            .unwrap_or_default()
            .to_owned();
        let mut text = format!(
            "要点 {point} · {text_of}\n\n原文切片 · {source} · {start}..{end} · 版本 {version}\n\n{slice}\n\n所在段落\n{paragraph}\n\n可定位只表示引文在对应版本的字节范围内精确存在，不代表它支持整段结论。"
        );
        if stale {
            text.push_str("\n\n待重核：当前资料版本已变，旧链接不会自动换绑。");
        }
        self.go(Page::Document(
            format!("资料原文 · {source} · {start}..{end}"),
            text,
        ));
        Ok(())
    }
}
