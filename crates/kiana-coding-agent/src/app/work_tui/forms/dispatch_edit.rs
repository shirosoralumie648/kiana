use super::*;

impl Form {
    pub(in crate::app::work_tui) fn dispatch_edit(card: &Value) -> Self {
        let mut items: Vec<(String, String)> = card["checkItems"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                Some((
                    item["id"].as_str()?.to_owned(),
                    item["text"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let mut destinations = vec![(String::new(), "移到最后".into())];
        destinations.extend(items.clone());
        if let (Some(id), Some(text)) = (
            card["objectiveItem"]["id"].as_str(),
            card["objectiveItem"]["text"].as_str(),
        ) {
            items.insert(0, (id.to_owned(), format!("目标：{text}")));
        }
        Self::new(
            "逐项修改或批注",
            "方向键选择条目和操作；移动时选择放在哪条之前。Esc 取消。",
            vec![
                Field::choices("条目", "", items),
                Field::choices(
                    "操作",
                    "edit",
                    vec![
                        ("add".into(), "新增验收条件".into()),
                        ("edit".into(), "修改".into()),
                        ("note".into(), "批注".into()),
                        ("delete".into(), "删除".into()),
                        ("move".into(), "移动".into()),
                    ],
                ),
                Field::text("修改内容或批注", ""),
                Field::choices("移动到此条之前", "", destinations),
            ],
            Edit::DispatchEdit,
            None,
        )
    }

    pub(super) fn submit_dispatch_edit(&self, ui: &mut Ui) -> Result<()> {
        let mut kind = self.get(1);
        let objective = ui.card.as_ref().is_some_and(|review| {
            review.view()["card"]["objectiveItem"]["id"].as_str() == Some(self.get(0).as_str())
        });
        if objective && kind != "add" {
            if kind != "edit" && kind != "note" {
                return Err("目标不能删除或移动。".into());
            }
            kind.push_str("_objective");
        }
        let text = if kind == "move" {
            self.get(3)
        } else {
            self.get(2)
        };
        let Some(dispatch::Review::Dispatch(review, _)) = ui.card.as_mut() else {
            return Err("派工卡已关闭。".into());
        };
        ui.client
            .edit_dispatch(
                ui.local.executor.as_deref(),
                review,
                &kind,
                &self.get(0),
                &text,
            )
            .map_err(|e| e.to_string())?;
        ui.form = None;
        ui.card_painted = false;
        Ok(())
    }
}
