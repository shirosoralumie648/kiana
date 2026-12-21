//! Shared, searchable help overlay for the Agent and Work terminals.
use super::{Editor, matches_key, style::*};
use std::cell::Cell;

struct Item {
    group: &'static str,
    key: &'static str,
    description: &'static str,
    agent: bool,
    work: bool,
}

const ITEMS: &[Item] = &[
    Item {
        group: "通用",
        key: "/help · ?",
        description: "打开帮助；? 在输入为空时",
        agent: true,
        work: true,
    },
    Item {
        group: "通用",
        key: "Ctrl+Tab · F12 · Ctrl+6",
        description: "切换 Agent / Work 标签；/agent、/work 也可切换",
        agent: true,
        work: true,
    },
    Item {
        group: "通用",
        key: "Ctrl+P · Alt+K",
        description: "打开命令菜单",
        agent: true,
        work: true,
    },
    Item {
        group: "通用",
        key: "鼠标 · 滚轮 · Ctrl+\\",
        description: "点击选择、滚动；切换终端选字",
        agent: true,
        work: true,
    },
    Item {
        group: "对话",
        key: "Enter · Ctrl+J",
        description: "发送消息；Ctrl+J 换行",
        agent: true,
        work: true,
    },
    Item {
        group: "对话",
        key: "Ctrl+R · Ctrl+S",
        description: "输入历史；暂存或恢复草稿",
        agent: true,
        work: true,
    },
    Item {
        group: "对话",
        key: "Ctrl+Z · Alt+Z",
        description: "撤销、重做；Ctrl+W 剪切上个词，Ctrl+Y 粘回",
        agent: true,
        work: true,
    },
    Item {
        group: "对话",
        key: "Ctrl+U · Ctrl+K",
        description: "清除光标左侧或右侧的内容",
        agent: true,
        work: true,
    },
    Item {
        group: "对话",
        key: "Tab · Enter",
        description: "接受 @ 文件建议",
        agent: true,
        work: false,
    },
    Item {
        group: "对话",
        key: "Tab",
        description: "无补全且空闲时切换 Ultra Code",
        agent: true,
        work: false,
    },
    Item {
        group: "运行中",
        key: "Enter · Tab",
        description: "追加到本轮；Tab 排队到下一轮",
        agent: true,
        work: true,
    },
    Item {
        group: "运行中",
        key: "Esc · Ctrl+Q",
        description: "停止本轮；暂停或恢复队列",
        agent: true,
        work: true,
    },
    Item {
        group: "运行中",
        key: "Ctrl+O · Ctrl+↑↓",
        description: "展开工具详情；浏览工具输出",
        agent: true,
        work: true,
    },
    Item {
        group: "权限",
        key: "Shift+Tab",
        description: "切换权限档位",
        agent: true,
        work: true,
    },
    Item {
        group: "权限",
        key: "/permissions",
        description: "查看或设置权限和沙箱",
        agent: true,
        work: true,
    },
    Item {
        group: "会话",
        key: "Ctrl+G",
        description: "打开对话列表",
        agent: true,
        work: true,
    },
    Item {
        group: "会话",
        key: "Ctrl+C",
        description: "清空输入；空输入时连按两次退出",
        agent: true,
        work: true,
    },
    Item {
        group: "会话",
        key: "/new · /resume",
        description: "新建或恢复会话",
        agent: true,
        work: false,
    },
    Item {
        group: "本标签",
        key: "Ctrl+T",
        description: "打开项目文件浏览器",
        agent: true,
        work: false,
    },
    Item {
        group: "本标签",
        key: "粘贴",
        description: "标记内保留换行，大段折叠。← 后 Enter 展开，退格整段删除",
        agent: true,
        work: true,
    },
    Item {
        group: "本标签",
        key: "Ctrl+V",
        description: "粘贴截图或图片路径，按 Y 附上、N 保留文字",
        agent: true,
        work: false,
    },
    Item {
        group: "本标签",
        key: "/copy",
        description: "复制最近一次回复",
        agent: true,
        work: false,
    },
    Item {
        group: "本标签",
        key: "/model · /ultra",
        description: "选择模型、调整思考强度或启动 Ultra",
        agent: true,
        work: false,
    },
    Item {
        group: "本标签",
        key: "Ctrl+X · Alt+1/2/3",
        description: "轮换或直达管家、进行中、团队；F 键保留",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/next · F9",
        description: "定位优先事项，先看需要你的工作",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "Ctrl+F · PgUp/PgDn",
        description: "列表查找；翻阅对话、文档或预览",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "Home · End",
        description: "跳到列表或文档的开头与末尾",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "@成员名 · @团队/成员",
        description: "选择或补全收件人；只发名字进入单聊",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/work agenda · /work personal",
        description: "日程、跟进和个人话题；/work profile 查看偏好",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/model · /runtime · /cost",
        description: "模型、渠道和会话用量；/settings 更改设置",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "F7 P/M · /pmp skills",
        description: "按交付组队、手动分工、查看管理技能",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/owners · /refine · /adopt",
        description: "查看分工与阻塞、补充要求、采用建议",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/new · /design",
        description: "设计新团队或当前团队的流程",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "F5 A/T/K",
        description: "委派任务、成员带教、补充成员资料",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "F4 R/N/E/D",
        description: "运行、新建、编辑或设计流程",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "F4 Enter S",
        description: "选择工作包，邀请 Sub-PM 分工",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "步骤 N/E/X/U",
        description: "添加、修改、移除步骤或恢复触发器",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "F2 Enter · /tasks",
        description: "查看工单或团队任务",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/approvals",
        description: "查看待处理项目审批",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/dispatch",
        description: "重开派工卡；开始、修改要求或只出计划",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "工单 V/A/R/X",
        description: "查看回执、收下、返工或重试、标为已读",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "步骤 S/I · 验收 Y/E/B",
        description: "查看简报或交付；确认、编辑通过或退回",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "任务 R/P/X · F3 C",
        description: "重试、暂停或停止；转交交付稿",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "F6 · F6 A/E/Y/V",
        description: "项目与连接：定位工单、核对接单和答复",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "kiana work link 别名",
        description: "项目与连接：在现场目录登记项目",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "--project-dir 目录",
        description: "项目与连接：启动时授权项目目录",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/work portfolio · /work incoming",
        description: "项目与连接：项目进展及跨设备消息",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/web · /web stop",
        description: "项目与连接：打开或关闭本机网页及邀请",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "/quit",
        description: "退出工作台，暂停定时和新步骤",
        agent: false,
        work: true,
    },
    Item {
        group: "本标签",
        key: "kiana work --classic",
        description: "单独打开个人 PM 会话视图",
        agent: false,
        work: true,
    },
];

pub(crate) struct Help {
    work: bool,
    query: Editor,
    offset: Cell<usize>,
    capacity: Cell<usize>,
}

impl Help {
    pub(crate) fn new(work: bool) -> Self {
        Self {
            work,
            query: Editor::default(),
            offset: Cell::new(0),
            capacity: Cell::new(1),
        }
    }

    fn max_offset(&self) -> usize {
        self.lines()
            .len()
            .saturating_sub(self.capacity.get().max(1))
    }

    pub(crate) fn scroll_up(&mut self) {
        self.offset
            .set(self.offset.get().saturating_sub(1).min(self.max_offset()));
    }

    pub(crate) fn scroll_down(&mut self) {
        self.offset
            .set(self.offset.get().saturating_add(1).min(self.max_offset()));
    }

    pub(crate) fn wheel(&mut self, gesture: super::mouse::Gesture) {
        match gesture {
            super::mouse::Gesture::Up => self.scroll_up(),
            super::mouse::Gesture::Down => self.scroll_down(),
            super::mouse::Gesture::Click => {}
        }
    }

    /// Returns true when the overlay should close.
    pub(crate) fn key(&mut self, key: &str) -> bool {
        if matches_key(key, "escape") || matches_key(key, "ctrl+c") {
            return true;
        }
        let page = self.capacity.get().max(1);
        if matches_key(key, "up") {
            self.scroll_up();
        } else if matches_key(key, "down") {
            self.scroll_down();
        } else if matches_key(key, "home") {
            self.offset.set(0);
        } else if matches_key(key, "end") {
            self.offset.set(self.max_offset());
        } else if matches_key(key, "pageUp") {
            self.offset.set(self.offset.get().saturating_sub(page));
        } else if matches_key(key, "pageDown") {
            self.offset.set(
                self.offset
                    .get()
                    .saturating_add(page)
                    .min(self.max_offset()),
            );
        } else {
            self.query.key(key);
            self.offset.set(0);
        }
        false
    }

    fn lines(&self) -> Vec<(bool, String)> {
        let query = self.query.text.to_lowercase();
        let mut lines = Vec::new();
        let mut last_group = "";
        for item in ITEMS
            .iter()
            .filter(|item| if self.work { item.work } else { item.agent })
        {
            let searchable =
                format!("{} {} {}", item.group, item.key, item.description).to_lowercase();
            if !query
                .split_whitespace()
                .all(|part| searchable.contains(part))
            {
                continue;
            }
            if item.group != last_group {
                last_group = item.group;
                lines.push((true, format!("  {}", item.group)));
            }
            lines.push((false, format!("    {:<20} {}", item.key, item.description)));
        }
        if lines.is_empty() {
            lines.push((false, "  没有匹配项".into()));
        }
        lines
    }

    pub(crate) fn render(&self, theme: Theme, width: usize, height: usize) -> Vec<String> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let mut rows = Vec::new();
        let mut push =
            |text: &str, ink| rows.push(theme.paper(Panel, &fill(&theme.ink(ink, text), width)));
        push("  帮助  ·  输入搜索  ·  ↑↓ 滚动  ·  Esc 关闭", Strong);
        if height > 1 {
            push(
                &format!("  搜索：{}", self.query.text.replace('\n', " ")),
                Mint,
            );
        }
        let lines = self.lines();
        let capacity = height.saturating_sub(height.min(2));
        self.capacity.set(capacity);
        let offset = self
            .offset
            .get()
            .min(lines.len().saturating_sub(capacity.max(1)));
        self.offset.set(offset);
        for (heading, text) in lines.iter().skip(offset).take(capacity) {
            push(text, if *heading { Blue } else { Text });
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_tui::text::{strip_terminal_sequences, visible_width};

    #[test]
    fn help_filters_scrolls_and_closes() {
        let mut help = Help::new(false);
        help.key("模");
        help.key("型");
        let rows = help.render(Theme::Plain, 80, 24).join("\n");
        assert!(rows.contains("/model"));
        assert!(!rows.contains("Ctrl+G"));
        assert!(help.key("\x1b"));
        let mut help = Help::new(true);
        for _ in 0..50 {
            help.key("\x1b[B");
        }
        assert!(help.offset.get() > 0);
        help.key("\x1b[A");
        assert!(help.offset.get() < help.lines().len());
    }

    #[test]
    fn resize_and_wheel_clamp_to_visible_capacity() {
        let mut help = Help::new(true);
        help.render(Theme::Plain, 80, 5);
        help.key("\x1bOF");
        assert_eq!(help.offset.get(), help.lines().len() - 3);
        help.wheel(super::super::mouse::Gesture::Up);
        assert_eq!(help.offset.get(), help.lines().len() - 4);
        help.wheel(super::super::mouse::Gesture::Down);
        assert_eq!(help.offset.get(), help.lines().len() - 3);
        help.render(Theme::Plain, 80, 24);
        assert_eq!(help.offset.get(), help.lines().len().saturating_sub(22));
        help.key("\x1bOH");
        assert_eq!(help.offset.get(), 0);
        help.key("\x1b[6~");
        assert_eq!(help.offset.get(), 22.min(help.max_offset()));
        help.key("\x1b[5~");
        assert_eq!(help.offset.get(), 0);
        assert!(help.key("\x03"));
    }

    #[test]
    fn work_and_agent_specific_help_remains_searchable() {
        let mut work = Help::new(true);
        work.query = Editor::new("项目与连接");
        assert!(
            work.lines()
                .iter()
                .any(|(_, text)| text.contains("work link"))
        );
        work.query = Editor::new("kiana work --classic");
        assert!(
            work.lines()
                .iter()
                .any(|(_, text)| text.contains("--classic"))
        );
        let mut agent = Help::new(false);
        agent.query = Editor::new("/copy");
        assert!(agent.lines().iter().any(|(_, text)| text.contains("/copy")));
    }

    #[test]
    fn help_respects_viewport_and_tab_specific_entries() {
        for (width, height) in [(80, 24), (20, 5), (1, 2), (0, 5)] {
            let rows = Help::new(true).render(Theme::Plain, width, height);
            assert!(rows.len() <= height);
            assert!(rows.iter().all(|row| visible_width(row) <= width));
            assert!(
                rows.iter()
                    .all(|row| !strip_terminal_sequences(row).contains('\x1b'))
            );
        }
        assert!(
            Help::new(false)
                .lines()
                .iter()
                .any(|(_, line)| line.contains("Shift+Tab"))
        );
        assert!(
            Help::new(true)
                .lines()
                .iter()
                .any(|(_, line)| line.contains("Shift+Tab"))
        );
    }
}
