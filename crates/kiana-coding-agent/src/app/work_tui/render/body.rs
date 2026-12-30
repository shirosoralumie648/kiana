use super::*;

impl Ui {
    pub(super) fn progress_shortcuts(&self, shortcuts: &mut Vec<Shortcut<'static>>) {
        if self.page == Page::Progress
            && !self.selected.is_empty()
            && self.selected != "progress/completed-toggle"
        {
            let english = self.locale == crate::terminal_ui::locale::Locale::English;
            shortcuts.insert(
                1,
                Shortcut::new(
                    if english { "Space" } else { "空格" },
                    if english { "Preview" } else { "预览" }.into(),
                ),
            );
            if self.progress_question().is_some() || self.progress_running().is_some() {
                shortcuts.insert(
                    1,
                    Shortcut::new("R", if english { "Reply" } else { "答复" }.into()),
                );
            }
        }
    }

    pub(super) fn page_body(&mut self, w: usize, h: usize, hits: &mut Hits<Target>) -> Vec<String> {
        let t = self.theme;
        let mut lines = vec![];
        let list = self.visible_items();
        hits.wheel(
            0,
            0,
            w,
            h,
            if list.is_empty() {
                Target::Scroll
            } else {
                Target::ScrollList
            },
        );
        let count = if list.is_empty() {
            String::new()
        } else {
            let n = list
                .iter()
                .position(|item| item.key == self.selected)
                .unwrap_or(0)
                + 1;
            format!("{n} / {}", list.len())
        };
        let title = t.ink(Strong, &clip(&self.page_title(), w));
        lines.push(pair(&title, &t.ink(Hint, &count), w));
        if h >= 9 {
            lines.push(String::new())
        }
        let cap = h.saturating_sub(lines.len());
        match &self.page {
            Page::Browser => {
                let mut body = wrap(
                    "用本机浏览器打开下方链接。持有人可读取你的对话、查看资料、修改团队并发起任务。请勿分享。",
                    w,
                );
                if let Some(host) = &self.browser {
                    body.push(String::new());
                    body.extend(wrap(&host.url, w));
                    body.push(String::new());
                    body.extend(wrap("按 C 复制。Esc 隐藏链接，网页继续运行。输入 /web 可再次查看。按 X 关闭网页并撤销本次邀请。",w));
                } else {
                    body.push("网页已关闭。".into());
                }
                self.measure_scroll(body.len(), cap);
                lines.extend(viewport(&body, self.offset, cap).iter().cloned())
            }
            Page::Document(..)
            | Page::Site(_)
            | Page::Dispatch
            | Page::Ticket(_)
            | Page::ProgressPreview(_) => {
                let body = match &self.page {
                    Page::Document(_, text) => wrap(text, w),
                    Page::ProgressPreview(key) => self
                        .progress_visible_items()
                        .iter()
                        .find(|item| item.key == *key)
                        .map(|item| self.preview(item, w))
                        .unwrap_or_else(|| wrap("任务已变化，请返回列表。", w)),
                    Page::Dispatch => {
                        // A title or a clipped action alone is not a review.
                        // Make room for the project and first policy/warning.
                        self.card_painted = cap >= 4 && w >= visible_width("Enter 开始   Esc 放弃");
                        if !self.card_painted {
                            wrap("请放大终端核对派工卡。Esc 放弃。", w)
                        } else if let Some(crate::app::work_tui::dispatch::Review::Running(
                            review,
                        )) = &self.card
                        {
                            let body = dispatch::running_lines(t, review, w);
                            self.card_painted = !body.is_empty() && body.len() <= cap;
                            if self.card_painted {
                                body
                            } else {
                                wrap("请放大终端核对完整留言。Esc 放弃。", w)
                            }
                        } else {
                            dispatch::card_lines(t, self.card.as_ref(), w)
                        }
                    }
                    Page::Ticket(id) => self
                        .ticket(id)
                        .map(|row| {
                            wrap(
                                &handoff::card(row, self.handoff_extra(id), self.handoff.details),
                                w,
                            )
                        })
                        .unwrap_or_else(|| wrap("工单已变化，请返回列表。", w)),
                    Page::Site(review) => review_lines(t, review, w),
                    _ => unreachable!("document page"),
                };
                self.measure_scroll(body.len(), cap);
                if cap > 0 && body.len() > cap {
                    let read =
                        format!("{}–{} / {}", self.offset + 1, self.offset + cap, body.len());
                    lines[0] = pair(&title, &t.ink(Hint, &read), w);
                }
                lines.extend(viewport(&body, self.offset, cap).iter().cloned());
            }
            _ if list.is_empty() => lines.extend(self.empty_list(w, cap)),
            _ => {
                let mut body = Hits::new(w, cap);
                let rows = self.list_body(w, cap, &list, &mut body);
                hits.place(0, lines.len(), body);
                lines.extend(rows);
            }
        }
        lines
    }
    pub(super) fn form_body(
        &self,
        f: &Form,
        w: usize,
        h: usize,
        hits: &mut Hits<Target>,
    ) -> Vec<String> {
        let t = self.theme;
        if f.usage_reviewing() {
            return wrap(&f.usage_review_text(), w)
                .into_iter()
                .skip(self.offset)
                .take(h)
                .map(|line| t.ink(Text, &line))
                .collect();
        }
        hits.wheel(0, 0, w, h, Target::ScrollForm);
        let mut rows = vec![pair(
            &t.ink(Strong, &clip(&f.title, w.saturating_sub(10))),
            &t.ink(Mint, &format!("{} / {}", f.at + 1, f.fields.len())),
            w,
        )];
        let guide = wrap(&f.help, w);
        let cap = (h / 3).clamp(1, 5);
        let field_row = rows.len() + usize::from(h > 6) + guide.len() + usize::from(h > 5);
        if !f.agenda_fits(
            guide.len() <= cap
                && field_row < h
                && w >= 24
                && guide.iter().all(|line| visible_width(line) <= w),
        ) {
            return vec![t.ink(Hint, &clip("请放大窗口核对完整安排", w))];
        }
        if h > 6 {
            rows.push(String::new())
        }
        rows.extend(guide.into_iter().take(cap).map(|s| t.ink(Hint, &s)));
        if h > 5 {
            rows.push(String::new())
        }
        let h = h.saturating_sub(rows.len()).max(1);
        let from = window(f.at, f.fields.len(), h);
        let label = (w / 3).clamp(6, 14);
        for (i, field) in f.fields.iter().enumerate().skip(from).take(h) {
            hits.row(0, rows.len(), w, Target::Field(i));
            let active = i == f.at;
            let value = field.label();
            let prefix = if active {
                "›"
            } else if value.is_empty() {
                "·"
            } else {
                " "
            };
            let name = fill(&clip(&field.name, label), label);
            let value = if value.is_empty() {
                "—".to_owned()
            } else {
                clip(&value, w.saturating_sub(label + 6))
            };
            let text = format!(
                " {} {}  {}",
                t.ink(Mint, prefix),
                t.ink(if active { Mint } else { Hint }, &name),
                t.ink(if active { Strong } else { Text }, &value)
            );
            rows.push(if active {
                t.paper(Selected, &fill(&text, w))
            } else {
                text
            });
        }
        let field = &f.fields[f.at];
        if h >= f.fields.len() + 4 && !field.choices.is_empty() {
            rows.push(String::new());
            hits.row(2, rows.len(), 1, Target::Key("\x1b[D"));
            hits.row(4, rows.len(), 1, Target::Key("\x1b[C"));
            rows.push(t.ink(Hint, "  ← → 选择"));
            let at = field
                .choices
                .iter()
                .position(|c| c.0 == field.input.text)
                .unwrap_or(0);
            let room = h - f.fields.len() - 2;
            hits.wheel(0, rows.len(), w, room, Target::ScrollOptions);
            for (i, (_, choice)) in field
                .choices
                .iter()
                .enumerate()
                .skip(window(at, field.choices.len(), room))
                .take(room)
            {
                hits.row(0, rows.len(), w, Target::Option(i));
                let mark = if at == i { "●" } else { "○" };
                let value = format!("  {mark}  {}", clip(choice, w.saturating_sub(5)));
                rows.push(t.ink(if at == i { Mint } else { Hint }, &value))
            }
        }
        rows
    }

    fn empty_list(&self, w: usize, h: usize) -> Vec<String> {
        let t = self.theme;
        if self.find.is_some() {
            return vec![t.ink(Hint, "没有匹配项。Esc 返回完整列表。")];
        }
        let empty = match self.page {
            Page::Owners(_) => "目前没有未完成的团队分工。按 F4 选择流程，或按 F7 再按 P 组队。",
            Page::Progress => "native.work.progress_empty",
            Page::Tasks if self.filter > 0 => "这个筛选下暂无任务。按 F 切换。",
            Page::Tasks => "还没有任务。按 F7 选模板，F4 运行流程，或在 F5 选成员按 A 委派。",
            Page::Files => "当前团队还没有交付。文字稿和已验收的项目回执将按版本排列在这里。",
            Page::Projects => {
                "暂无项目派工。在项目目录执行 kiana work link 项目别名，再回到这里给管家安排任务。"
            }
            _ if self.team.is_empty() => {
                "还没有团队。按 F7 从模板开始，或者按 Ctrl+N 描述你需要的团队。"
            }
            _ => "暂无流程。按 N 手动创建，或按 D 让助理设计。",
        };

        let localized = empty
            .starts_with("native.")
            .then(|| self.locale.text(empty));
        let empty = localized.as_deref().unwrap_or(empty);
        let mut rows = Vec::new();
        if h >= 9 {
            rows.push(String::new())
        }
        rows.push(format!(
            " {}  {}",
            t.mark(),
            t.ink(
                Strong,
                match self.page {
                    Page::Progress => "工单和团队任务会显示在这里",
                    Page::Tasks => "任务会显示在这里",
                    Page::Files => "产物按交付版本归档",
                    Page::Projects => "连接第一个项目",
                    Page::Owners(_) => "分工已清空",
                    _ if self.team.is_empty() => "创建第一个团队",
                    _ => "创建工作流程",
                }
            )
        ));
        if h > 4 {
            rows.push(String::new())
        }
        rows.extend(
            wrap(empty, w.saturating_sub(4).min(68))
                .into_iter()
                .map(|s| format!("    {}", t.ink(Text, &s))),
        );
        rows
    }

    fn summary_rows(&self, w: usize, hits: &mut Hits<Target>) -> Vec<String> {
        let mut before = vec![];
        match &self.page {
            Page::Run(id) => {
                if let Ok(r) = self.board.run(id) {
                    before.push(clip(&r.goal, w));
                    if r.source.is_some() {
                        let x = visible_width(&r.origin) + 4;
                        if x + 10 <= w {
                            hits.row(x, before.len(), 10, Target::Key("i"));
                        }
                        before.push(
                            self.theme
                                .ink(Hint, &clip(&format!("{}    I 查看引用", r.origin), w)),
                        );
                    }
                    let n = r.stages.iter().filter(|s| s.phase == Phase::Done).count();
                    let total = r.stages.len();
                    let cells = w.saturating_sub(23).clamp(4, 22);
                    let progress = (n * cells) / total.max(1);
                    let done = self.theme.ink(Mint, &"━".repeat(progress));
                    let left = self.theme.ink(Rule, &"━".repeat(cells - progress));
                    before.push(format!(
                        "{done}{left}   {}",
                        self.theme.ink(Text, &format!("{n}/{total} 步已完成"))
                    ));
                }
            }
            Page::Flow(id) => {
                if let Ok(f) = self.team().and_then(|t| t.flow(id)) {
                    before.push(clip(&f.goal, w));
                    let label = "↑↓ 选择工作包   S 请 Sub-PM 增加同级分工";
                    hits.shortcuts(0, before.len(), label, pointer::shortcut);
                    before.push(self.theme.ink(Hint, label));
                }
            }
            Page::People if let Ok(t) = self.team() => {
                before.push(self.theme.ink(Hint, &clip(&t.brief, w)))
            }
            Page::Projects => {
                let note = match self.local.projects() {
                    Some(p) => format!("可核对接单  {p}  ·  确认后使用项目自己的模型和权限"),
                    None => "只读 · 在已登记目录运行 kiana work --project-dir . 可核对接单".into(),
                };
                before.push(self.theme.ink(Hint, &clip(&note, w)));
            }
            Page::Owners(_) => before.push(
                self.theme
                    .ink(Hint, "先看待验收和失败项。影响项只计直接等待的下一步。"),
            ),
            _ => {}
        }

        before
    }

    fn list_body(
        &mut self,
        w: usize,
        h: usize,
        list: &[Item],
        hits: &mut Hits<Target>,
    ) -> Vec<String> {
        let t = self.theme;
        let selected = list
            .iter()
            .position(|item| item.key == self.selected)
            .unwrap_or_default();
        let mut summary = Hits::new(w, h);
        let mut rows = self.summary_rows(w, &mut summary);
        if rows.len() + 3 >= h {
            rows.clear()
        } else if !rows.is_empty() {
            if self.find.is_none() {
                hits.place(0, 0, summary)
            }
            rows.push(String::new())
        }
        let h = h.saturating_sub(rows.len());
        let split = w >= 80 && h >= 7;
        let left = if split {
            (w * 46 / 100).clamp(37, 64)
        } else {
            w
        };
        let stride = if h >= list.len() * 3 {
            3
        } else if h >= 6 {
            2
        } else {
            1
        };
        let count = (h / stride).max(1);
        let start = window(selected, list.len(), count);
        let mut entries = Vec::new();
        for (i, item) in list.iter().enumerate().skip(start).take(count) {
            hits.area(
                0,
                rows.len() + entries.len(),
                left,
                stride.min(2),
                Target::Item(item.key.clone()),
            );
            let active = selected == i;
            let prefix = if active { "›" } else { " " };
            let tag = clip(&item.tag, left / 2);
            let available = left.saturating_sub(visible_width(&tag) + 6);
            let text = t.ink(
                if active { Strong } else { Text },
                &clip(&item.title, available),
            );
            let tone = if self.page == Page::Progress {
                use progress::ListStatus::*;
                match item.progress {
                    Some(Waiting) => Peach,
                    Some(Review) => Blue,
                    Some(Working) => Mint,
                    Some(Failed) => Red,
                    Some(Done) => Text,
                    Some(Blocked | Paused | Unknown) | None => Hint,
                }
            } else if item.tag.contains("需要你")
                || item.tag.contains("需处理")
                || item.tag.contains("待你")
                || item.tag.contains("验收")
            {
                Peach
            } else if active {
                Mint
            } else {
                Hint
            };
            let a = format!(" {} {text}", t.ink(Mint, prefix));
            let b = t.ink(tone, &tag);
            let title = pair(&a, &b, left.saturating_sub(1));
            let row = |s: &str| {
                if active {
                    t.paper(Selected, &fill(s, left))
                } else {
                    s.to_owned()
                }
            };
            entries.push(row(&title));
            if stride >= 2 {
                let detail = t.ink(Hint, &clip(&item.detail, left.saturating_sub(4)));
                entries.push(row(&format!("   {detail}")));
            }
            if stride > 2 {
                entries.push(String::new())
            }
        }
        if split {
            let right = w - left - 5;
            hits.wheel(left + 2, rows.len(), w - left - 2, h, Target::Scroll);
            let preview = self.preview(&list[selected], right);
            self.measure_scroll(preview.len(), h);
            let view = viewport(&preview, self.offset, h);
            entries.resize(h, String::new());
            for (i, line) in entries.iter_mut().enumerate() {
                let detail = view.get(i).map(String::as_str).unwrap_or_default();
                *line = t.columns(line, left, detail, right);
            }
        }
        if !split {
            self.measure_scroll(0, h);
        }
        rows.extend(entries);
        rows
    }
}

fn review_lines(t: Theme, review: &projects::Preview, w: usize) -> Vec<String> {
    use projects::ReviewPart::*;
    let mut lines = vec![];
    for part in review.parts() {
        match part {
            Warning(text) => {
                for line in wrap(&text, w.saturating_sub(4)) {
                    lines.push(t.paper(
                        Sheet,
                        &fill(
                            &format!(" {} {}", t.ink(Peach, "!"), t.ink(Peach, &line)),
                            w,
                        ),
                    ));
                }
                lines.push(String::new())
            }
            Section(name, text) => {
                lines.push(String::new());
                lines.push(t.ink(Mint, name));
                for line in wrap(&text, w.saturating_sub(2)) {
                    lines.push(format!("  {}", t.ink(Text, &line)))
                }
            }
            Field(label, value) => {
                let required = label == "禁止事项";
                let tone = if required { Red } else { Blue };
                let width = if w >= 28 { 10 } else { 0 };
                let rows = wrap(&value, w.saturating_sub(width));
                if width == 0 {
                    lines.push(t.ink(tone, label))
                }
                for (i, line) in rows.into_iter().enumerate() {
                    let key = if i == 0 { label } else { "" };
                    lines.push(format!(
                        "{}{}",
                        t.ink(tone, &fill(key, width)),
                        t.ink(if required { Strong } else { Text }, &line)
                    ));
                }
            }
        }
    }
    lines
}
