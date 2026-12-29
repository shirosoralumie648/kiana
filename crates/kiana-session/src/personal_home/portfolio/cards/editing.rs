//! Editing a reviewed draft preserves stable item identities.
use super::*;

pub(super) fn persist(
    state: &mut Portfolio,
    prior: &BTreeSet<String>,
    id: &str,
    objective: &str,
    objective_item: opinions::Item,
    check_items: Vec<opinions::Item>,
    opinions: Vec<opinions::Opinion>,
) -> Result<()> {
    if prior.contains(id) {
        return if opinions.is_empty() {
            Ok(())
        } else {
            Err("已有相同工单，请先查看原工单，意见没有保存。".into())
        };
    }
    let ticket = state.tickets.iter_mut().find(|t| t.id == id).ok_or(STALE)?;
    if !opinions::valid(
        Some(&objective_item),
        objective,
        &check_items,
        &opinions,
        &ticket.acceptance_criteria,
    ) {
        return Err("意见或条目已失效，请重新核对。".into());
    }
    ticket.objective_item = Some(objective_item);
    ticket.check_items = check_items;
    ticket.opinions = opinions;
    state.version = state.version.max(opinions::VERSION);
    Ok(())
}

impl DispatchCard {
    pub fn edit_objective(
        &mut self,
        id: &str,
        text: &str,
    ) -> std::result::Result<(), CardEditError> {
        self.editable()?;
        let text = text.trim();
        if self.objective_item.id != id {
            return Err("目标已失效。".into());
        }
        if self.opinions.len() >= 64 {
            return Err("意见过多，请重新派工。".into());
        }
        validate_brief(text, &self.checks)?;
        let before = self.objective.clone();
        if before != text {
            self.opinion_capacity(before.len() + text.len())?;
            self.objective = text.into();
            self.objective_item.text = text.into();
            self.opinions.push(opinions::Opinion {
                id: uuid::Uuid::new_v4().to_string(),
                item_id: id.into(),
                before,
                after: Some(text.into()),
                note: String::new(),
            });
            self.update_checks();
        }
        Ok(())
    }

    pub fn note_objective(
        &mut self,
        id: &str,
        text: &str,
    ) -> std::result::Result<(), CardEditError> {
        self.editable()?;
        if self.objective_item.id != id {
            return Err("目标已失效。".into());
        }
        let text = text.trim();
        if !valid_text(text, 2048) || self.opinions.len() >= 64 {
            return Err("请填写有效的意见。".into());
        }
        self.opinion_capacity(self.objective.len() * 2 + text.len())?;
        self.opinions.push(opinions::Opinion {
            id: uuid::Uuid::new_v4().to_string(),
            item_id: id.into(),
            before: self.objective.clone(),
            after: Some(self.objective.clone()),
            note: text.into(),
        });
        Ok(())
    }
    fn editable(&self) -> Result<()> {
        if self.draft.is_none()
            || self.ticket.is_some()
            || self.parent.is_some()
            || !self.parallel.is_empty()
        {
            return Err("只能修改尚未确认的单项目派工卡。".into());
        }
        Ok(())
    }

    fn opinion_capacity(&self, extra: usize) -> Result<()> {
        let used: usize = self
            .opinions
            .iter()
            .map(|o| o.before.len() + o.after.as_ref().map_or(0, String::len) + o.note.len())
            .sum();
        if used + extra > 16384 {
            return Err("意见总长度已满，请重新整理后派工。".into());
        }
        Ok(())
    }

    fn update_checks(&mut self) {
        self.checks = self
            .check_items
            .iter()
            .map(|item| item.text.clone())
            .collect();
        self.coverage = coverage::preview(
            &self.objective,
            &self.origin,
            &self.checks,
            self.charter.as_ref(),
            self.delivery.as_ref(),
        );
    }

    pub fn add_check(&mut self, text: &str) -> std::result::Result<(), CardEditError> {
        self.editable()?;
        let text = text.trim();
        let mut checks = self.checks.clone();
        checks.push(text.to_owned());
        validate_brief(&self.objective, &checks)?;
        if self.opinions.len() >= 64 {
            return Err("意见过多，请重新派工。".into());
        }
        self.opinion_capacity("（新增条目）".len() + text.len())?;
        let item = opinions::Item {
            id: uuid::Uuid::new_v4().to_string(),
            text: text.into(),
        };
        self.opinions.push(opinions::Opinion {
            id: uuid::Uuid::new_v4().to_string(),
            item_id: item.id.clone(),
            before: "（新增条目）".into(),
            after: Some(item.text.clone()),
            note: String::new(),
        });
        self.check_items.push(item);
        self.update_checks();
        Ok(())
    }

    pub fn edit_check(&mut self, id: &str, text: &str) -> std::result::Result<(), CardEditError> {
        self.editable()?;
        let text = text.trim();
        if !valid_text(text, 512) || self.opinions.len() >= 64 {
            return Err("请填写有效的验收条件。".into());
        }
        let index = self
            .check_items
            .iter()
            .position(|item| item.id == id)
            .ok_or("条目已失效。")?;
        let before = self.check_items[index].text.clone();
        if before != text {
            self.opinion_capacity(before.len() + text.len())?;
            let mut checks = self.checks.clone();
            checks[index] = text.to_owned();
            validate_brief(&self.objective, &checks)?;
            self.check_items[index].text = text.to_owned();
            self.opinions.push(opinions::Opinion {
                id: uuid::Uuid::new_v4().to_string(),
                item_id: id.into(),
                before,
                after: Some(text.into()),
                note: String::new(),
            });
            self.update_checks();
        }
        Ok(())
    }

    pub fn delete_check(&mut self, id: &str) -> std::result::Result<(), CardEditError> {
        self.editable()?;
        if self.opinions.len() >= 64 {
            return Err("意见过多，请重新派工。".into());
        }
        let index = self
            .check_items
            .iter()
            .position(|item| item.id == id)
            .ok_or("条目已失效。")?;
        let mut checks = self.checks.clone();
        checks.remove(index);
        validate_brief(&self.objective, &checks)?;
        self.opinion_capacity(self.check_items[index].text.len())?;
        let item = self.check_items.remove(index);
        self.opinions.push(opinions::Opinion {
            id: uuid::Uuid::new_v4().to_string(),
            item_id: item.id,
            before: item.text,
            after: None,
            note: String::new(),
        });
        self.update_checks();
        Ok(())
    }

    pub fn move_check(
        &mut self,
        id: &str,
        before: Option<&str>,
    ) -> std::result::Result<(), CardEditError> {
        self.editable()?;
        let from = self
            .check_items
            .iter()
            .position(|item| item.id == id)
            .ok_or("条目已失效。")?;
        if before == Some(id) {
            return Ok(());
        }
        if before.is_some_and(|id| !self.check_items.iter().any(|item| item.id == id)) {
            return Err("目标条目已失效。".into());
        }
        let item = self.check_items.remove(from);
        let to = before
            .and_then(|id| self.check_items.iter().position(|item| item.id == id))
            .unwrap_or(self.check_items.len());
        self.check_items.insert(to, item);
        self.update_checks();
        Ok(())
    }

    pub fn note_check(&mut self, id: &str, text: &str) -> std::result::Result<(), CardEditError> {
        self.editable()?;
        let text = text.trim();
        if !valid_text(text, 2048) || self.opinions.len() >= 64 {
            return Err("请填写有效的意见。".into());
        }
        let item = self
            .check_items
            .iter()
            .find(|item| item.id == id)
            .ok_or("条目已失效。")?;
        self.opinion_capacity(item.text.len() * 2 + text.len())?;
        self.opinions.push(opinions::Opinion {
            id: uuid::Uuid::new_v4().to_string(),
            item_id: id.into(),
            before: item.text.clone(),
            after: Some(item.text.clone()),
            note: text.into(),
        });
        Ok(())
    }
}
