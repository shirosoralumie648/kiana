//! Keyboard navigation and list actions outside the active composer.
use super::*;

impl Ui {
    pub(super) fn show_help(&mut self) {
        let help = crate::terminal_ui::help::Help::localized(true, self.locale);
        self.help = Some(if self.page == Page::Dispatch {
            help.with_context("native.dispatch.actions", self.card_hints())
        } else {
            help
        });
    }

    pub(super) fn navigate(&mut self, k: &str) -> bool {
        let is = |name| matches_key(k, name);
        for (i, page) in ROOTS.iter().enumerate() {
            if matches_key(k, &format!("f{}", i + 1)) {
                if *page == Page::Projects
                    && let Page::Ticket(id) = &self.page
                {
                    let id = id.clone();
                    self.go(Page::Projects);
                    self.selected = id;
                    return true;
                }
                if *page == Page::Projects
                    && let Page::Run(id) = &self.page
                    && let Ok((r, i)) = self.run_step(id)
                    && let Some(ticket) = r.stages[i].ticket.clone()
                {
                    self.go(Page::Projects);
                    self.selected = ticket;
                    return true;
                }
                self.root(page.clone());
                return true;
            }
        }
        if is("f8")
            || (self.page == Page::Dispatch
                && (k == "?" || kiana_tui::keys::decode_printable_key(k).as_deref() == Some("?")))
        {
            self.show_help();
            return true;
        }
        false
    }

    pub(super) async fn list_key(&mut self, k: &str) -> Result<()> {
        let is = |name| matches_key(k, name);
        if is("up") || is("down") || is("home") || is("end") {
            let list = self.items();
            if list.is_empty() {
                self.offset = if is("home") {
                    0
                } else if is("end") {
                    self.max_offset
                } else if is("down") {
                    self.offset.saturating_add(1).min(self.max_offset)
                } else {
                    self.offset.saturating_sub(1)
                };
                return Ok(());
            }
            let n = list.len();
            let old = list
                .iter()
                .position(|i| i.key == self.selected)
                .unwrap_or_default();
            let pos = if is("home") {
                0
            } else if is("end") {
                n - 1
            } else if is("up") {
                (old + n - 1) % n
            } else {
                (old + 1) % n
            };
            self.offset = 0;
            self.max_offset = usize::MAX;
            self.selected = list[pos].key.clone();
            return Ok(());
        }
        if is("left") {
            self.previous();
            return Ok(());
        }
        let key = if is("enter") || is("right") {
            "open".into()
        } else {
            kiana_tui::keys::decode_printable_key(k)
                .unwrap_or_else(|| k.to_owned())
                .to_ascii_lowercase()
        };
        self.action(&key).await
    }
}
