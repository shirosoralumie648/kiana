use super::*;

impl Ui {
    /// 先派发扩展快捷键，未命中再走内置按键处理。
    pub(super) async fn page_key(&mut self, k: &str) -> Result<()> {
        if self
            .extension_keys
            .dispatch(&self.session, k)
            .await
            .is_some()
        {
            return Ok(());
        }
        self.page_key_default(k).await
    }

    pub(super) fn choose_team(&mut self, id: String) {
        self.team = id;
        self.back.clear();
        self.root(Page::Flows);
    }
    pub(super) fn root(&mut self, p: Page) {
        self.back.clear();
        self.set(p, String::new());
    }
    pub(super) fn go(&mut self, p: Page) {
        if self.page == Page::Dispatch {
            self.set(p, String::new());
            return;
        }
        if self.back.len() >= 12 {
            self.back.remove(0);
        }
        self.back.push((self.page.clone(), self.selected.clone()));
        self.set(p, String::new());
    }
    pub(super) fn set(&mut self, page: Page, key: String) {
        self.brief_prompt = Default::default();
        self.suspended_controls = None;
        self.search = None;
        if self.page == Page::Home && page != Page::Home {
            self.queue.pause();
        }
        self.card_painted = false;
        if self.page == Page::Dispatch && page != Page::Dispatch {
            self.card = None;
        }
        self.reader.leave();
        self.page = page;
        self.chat_size = None;
        self.selected = key;
        self.offset = 0;
        self.max_offset = usize::MAX;
        self.form = None;
        self.cmd = None;
        self.pick = 0;
        self.shortcut = None;
        self.find = None;
        self.handoff.details = false;
        self.sync_selection();
    }

    // Several keys can arrive between frames. Clamp each step to the
    // last measured viewport so a key past the end never swallows the
    // next key in the opposite direction.
    pub(super) fn measure_scroll(&mut self, total: usize, height: usize) {
        self.max_offset = total.saturating_sub(height);
        self.offset = self.offset.min(self.max_offset);
    }
    pub(super) fn previous(&mut self) {
        let controls = self.suspended_controls.take();
        if let Some((p, key)) = self.back.pop() {
            self.set(p, key);
        } else {
            self.root(Page::Home);
        }
        self.controls = controls;
    }
    pub(super) fn sync_selection(&mut self) {
        let list = self.visible_items();
        if !list.iter().any(|item| item.key == self.selected) {
            self.selected = list.first().map(|i| i.key.clone()).unwrap_or_default();
        }
    }
    pub(super) fn begin_pointer_action(&mut self) {
        self.quit_confirmation = None;
        self.message.clear();
    }
}
