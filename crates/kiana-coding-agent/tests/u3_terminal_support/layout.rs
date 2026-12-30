//! Geometric checks for synchronized frames from the public terminal entry point.
use std::{fs, sync::LazyLock, time::Instant};

use kiana_tui::text::{strip_terminal_sequences, visible_width};
use regex::Regex;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::u3_terminal::u3_terminal_support::{MODEL, Sandbox, Terminal, frames};

const WIDTHS: [u16; 4] = [60, 80, 120, 200];
const ROWS: u16 = 30;
const TABLE: &str =
    "| 表格文件 | 改动 | 说明 |\n| --- | --- | --- |\n| main.rs | 修改 | 中文内容 e\u{301} |";
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[(\d+);1H").unwrap());

// The expected visible strings are independent of the production catalogs.
#[derive(Clone, Copy, Debug)]
enum Surface {
    Agent,
    Settings,
    Help,
    Sessions,
    Model,
    Approval,
    WorkHome,
    WorkProgress,
    WorkTeams,
}

impl Surface {
    fn label(self, language: Language) -> &'static str {
        let (zh, en) = match self {
            Self::Agent => ("描述任务或提问", "Describe a task"),
            Self::Settings => ("模型 · 默认模型", "Model · Default model"),
            Self::Help => ("帮助 · 输入搜索", "Help · Type to search"),
            Self::Sessions => ("本项目会话", "Project sessions"),
            Self::Model => ("选择模型", "Choose a model"),
            Self::Approval => ("请求运行命令", "Command approval"),
            Self::WorkHome => ("和管家聊聊", "Talk to your assistant"),
            Self::WorkProgress => ("暂无进行中的工作", "No work in progress"),
            Self::WorkTeams => ("P 按交付组队", "P Build a delivery team"),
        };
        language.choose(zh, en)
    }
}

#[derive(Clone, Copy, Debug)]
enum Language {
    Zh,
    En,
}

impl Language {
    fn choose<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }

    fn tags(self) -> [&'static str; 3] {
        match self {
            Self::Zh => ["Alt+1 管家", "Alt+2 进行中", "Alt+3 团队"],
            Self::En => ["Alt+1 Assistant", "Alt+2 In progress", "Alt+3 Teams"],
        }
    }
}

struct Frame {
    surface: Surface,
    width: u16,
    language: Language,
    rows: Vec<String>,
}

impl Frame {
    fn capture(terminal: &mut Terminal, surface: Surface, width: u16, language: Language) -> Self {
        Self::wait(terminal, surface, width, language, surface.label(language))
    }

    fn wait(
        terminal: &mut Terminal,
        surface: Surface,
        width: u16,
        language: Language,
        marker: &str,
    ) -> Self {
        Self::sized(terminal, surface, width, ROWS, language, &[marker])
    }

    fn sized(
        terminal: &mut Terminal,
        surface: Surface,
        width: u16,
        height: u16,
        language: Language,
        markers: &[&str],
    ) -> Self {
        let label = format!("{surface:?} {width} {language:?}: {markers:?}");
        let has_marker = |frame: &str| {
            let plain = strip_terminal_sequences(frame);
            markers.iter().all(|marker| plain.contains(marker))
        };
        terminal.wait_for(&label, |output| frames(output).any(has_marker));
        let output = String::from_utf8_lossy(&terminal.output);
        let source = frames(&output)
            .filter(|frame| has_marker(frame))
            .last()
            .unwrap();
        let source = source.strip_suffix("\x1b[?25h").unwrap_or(source);
        let mut rows = Vec::new();
        // A cursor move to column one can follow the last painted row. Only
        // addresses followed by an erase belong to the synchronized frame.
        let mut chunks = ADDRESS.split(source).skip(1);
        for address in ADDRESS.captures_iter(source) {
            let chunk = chunks.next().unwrap();
            let Some((_, content)) = chunk.split_once("\x1b[2K") else {
                continue;
            };
            let y = address[1].parse::<usize>().unwrap();
            assert_eq!(
                rows.len() + 1,
                y,
                "{label}: out-of-order row {y}: {content:?}"
            );
            rows.push(strip_terminal_sequences(content));
        }
        let frame = Self {
            surface,
            width,
            language,
            rows,
        };
        frame.geometry(height);
        frame
    }

    #[track_caller]
    fn check(&self, pass: bool, y: usize, message: &str) {
        assert!(
            pass,
            "{:?} {} {:?}, line {}: {message}: {:?}",
            self.surface,
            self.width,
            self.language,
            y + 1,
            self.rows.get(y)
        );
    }

    fn geometry(&self, height: u16) {
        self.check(
            self.rows.len() == usize::from(height),
            self.rows.len(),
            "wrong number of painted rows",
        );
        for (y, text) in self.rows.iter().enumerate() {
            self.check(
                visible_width(text) < usize::from(self.width),
                y,
                "overflows the right margin",
            );
            self.check(!text.contains('\u{fffd}'), y, "partial UTF-8 character");
            self.check(
                !text.chars().any(char::is_control),
                y,
                "embedded control character",
            );
        }
    }

    fn positions(&self, label: &str) -> Vec<(usize, usize)> {
        self.rows
            .iter()
            .enumerate()
            .flat_map(|(y, text)| {
                text.match_indices(label)
                    .map(move |(byte, _)| (visible_width(&text[..byte]), y))
            })
            .collect()
    }

    fn find(&self, label: &str) -> (usize, usize) {
        let positions = self.positions(label);
        self.check(
            positions.len() == 1,
            positions.first().map_or(0, |(_, y)| *y),
            &format!("expected one {label:?}, found {positions:?}"),
        );
        positions[0]
    }

    fn last_hint(&self, expected: &str) {
        let y = self
            .rows
            .iter()
            .rposition(|row| !row.trim().is_empty())
            .unwrap();
        let hint = &self.rows[y];
        self.check(
            hint.contains(expected) && !hint.contains('…'),
            y,
            &format!("missing complete hint {expected:?}"),
        );
    }

    fn click(&self, terminal: &mut Terminal, label: &str) {
        let (x, y) = self.find(label);
        click(terminal, x, y);
    }

    fn divider(&self) {
        let dividers = self
            .rows
            .iter()
            .enumerate()
            .skip(4)
            .take(5)
            .filter_map(|(y, line)| line.find('│').map(|byte| (y, visible_width(&line[..byte]))))
            .collect::<Vec<_>>();
        if self.width >= 120 {
            self.check(dividers.len() == 5, 4, "missing Work sidebar divider");
            for (y, x) in &dividers {
                self.check(
                    *x == dividers[0].1,
                    *y,
                    "sidebar divider shifted between rows",
                );
            }
        }
    }

    fn cjk_table(&self) {
        let (_, head) = self.find("表格文件");
        let (_, body) = self.find("main.rs");
        self.check(
            self.rows[body].contains("中文内容 e\u{301}"),
            body,
            "CJK table row lost a character or combining accent",
        );
        let bars = |y: usize| {
            self.rows[y]
                .match_indices('│')
                .map(|(byte, _)| visible_width(&self.rows[y][..byte]))
                .collect::<Vec<_>>()
        };
        let borders = bars(head);
        self.check(
            borders.len() == 4,
            head,
            "CJK table header needs four column boundaries",
        );
        self.check(
            borders == bars(body),
            body,
            "CJK table columns do not align with header",
        );
    }

    fn help_columns(&self) {
        let first = self.find(self.language.choose("打开帮助", "Open help"));
        let second = self.find(
            self.language
                .choose("打开命令菜单", "Open the command menu"),
        );
        self.check(
            first.0 == second.0,
            second.1,
            "help description column shifted",
        );
    }
}

fn narrow_model(provider: &str, language: Language) {
    let fixture = fixture(provider, language);
    let model_file = fixture.agent_file("models.json");
    let mut models = read_json(&model_file);
    let model = &mut models["providers"]["fixture"]["models"][0];
    model["reasoning"] = json!(true);
    model["thinkingLevelMap"] = json!({"high": "high"});
    fs::write(&model_file, kiana_json::stringify(&models)).unwrap();
    let mut process = agent_command(&fixture);
    process.args(["--thinking", "medium"]);
    let mut terminal = Terminal::spawn(process, 25, 19);
    let capture = |terminal: &mut Terminal, marker| {
        Frame::sized(terminal, Surface::Model, 25, 19, language, &[marker])
    };
    capture(
        &mut terminal,
        language.choose("描述任务", "Describe a task"),
    );
    command(&mut terminal, "/effort");
    let unselected = capture(
        &mut terminal,
        language.choose("仅本会话", "Tab · This session"),
    );
    let (right, y) = unselected.find("‹medium›");
    click(&mut terminal, right + visible_width("‹medium"), y);
    let effort = capture(&mut terminal, "‹high›");
    effort.click(
        &mut terminal,
        language.choose("设为默认", "Tab · This session"),
    );
    let selected_label = language.choose("● 设为默认", "Tab · Set as default");
    let selected = capture(&mut terminal, selected_label);
    let (_, y) = selected.find(selected_label);
    selected.check(
        !selected.rows[y].contains('…'),
        y,
        "save scope was truncated",
    );
    selected.last_hint("Enter");
    selected.click(&mut terminal, "Enter");
    capture(&mut terminal, "已切换至");
    terminal.quit();
    assert_eq!(
        read_json(&fixture.agent_file("settings.json"))["modelThinkingLevels"]
            [format!("fixture/{MODEL}")],
        "high"
    );
}

fn narrow_approval(provider: &str, language: Language) {
    let fixture = fixture(provider, language);
    let mut terminal = Terminal::spawn(agent_command(&fixture), 25, 19);
    Frame::sized(
        &mut terminal,
        Surface::Agent,
        25,
        19,
        language,
        &[Surface::Agent.label(language)],
    );
    command(&mut terminal, "Render the geometry fixture");
    let approval = Frame::sized(
        &mut terminal,
        Surface::Approval,
        25,
        19,
        language,
        &["must-not-run.txt"],
    );
    approval.last_hint(language.choose("Enter 确认", "Enter Confirm"));
    approval.last_hint("Esc");
    approval.click(&mut terminal, "Esc");
    Frame::sized(
        &mut terminal,
        Surface::Agent,
        25,
        19,
        language,
        &["本轮已停止"],
    );
    command(&mut terminal, "Render the geometry response");
    Frame::sized(
        &mut terminal,
        Surface::Agent,
        25,
        19,
        language,
        &["Geometry complete."],
    );
    terminal.quit();
    assert!(!fixture.project().join("must-not-run.txt").exists());
}

fn click(terminal: &mut Terminal, x: usize, y: usize) {
    terminal.output.clear();
    let report = format!("\x1b[<0;{};{}", x + 1, y + 1);
    terminal.send(&format!("{report}M{report}m"));
}

fn command(terminal: &mut Terminal, input: &str) {
    terminal.output.clear();
    terminal.send(&format!("\x1b[200~{input}\x1b[201~\r"));
}

fn fixture(provider: &str, language: Language) -> Sandbox {
    let fixture = Sandbox::new(provider);
    let settings = fixture.agent_file("settings.json");
    let mut value = read_json(&settings);
    value["ui"] = json!({"locale": language.choose("zh", "en")});
    fs::write(settings, kiana_json::stringify(&value)).unwrap();
    fixture
}

fn read_json(path: &std::path::Path) -> Value {
    kiana_json::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

fn agent_command(fixture: &Sandbox) -> std::process::Command {
    let mut process = fixture.command();
    process.args([
        "--app",
        "agent",
        "--tui-mode",
        "regular",
        "--model",
        &format!("fixture/{MODEL}"),
    ]);
    process
}

fn mock(request: &Request) -> ResponseTemplate {
    let data: Value = request.body_json().expect("terminal fixture request");
    let messages = data["messages"].as_array().unwrap();
    if messages.iter().any(|msg| {
        msg["role"] == "user"
            && msg["content"]
                .to_string()
                .contains("Render the geometry response")
    }) {
        return crate::u3_terminal::completion_chunk(
            json!({"content": format!("{TABLE}\n\nGeometry complete.")}),
            "stop",
        );
    }
    crate::u3_terminal::completion(request)
}

fn run_case(provider: &str, width: u16, language: Language) {
    let fixture = fixture(provider, language);
    let mut terminal = Terminal::spawn(agent_command(&fixture), width, ROWS);
    let agent = Frame::capture(&mut terminal, Surface::Agent, width, language);
    agent.last_hint(language.choose("Enter 发送", "Enter Send"));
    for label in [MODEL, language.choose("? 改文件先问", "? Ask before edits")] {
        let (_, row) = agent.find(label);
        agent.check(
            row == agent.rows.len() - 1,
            row,
            &format!("{label:?} is not in the footer"),
        );
    }
    // At 60 columns the English pointer and command hints yield to the model.
    if matches!(language, Language::En) {
        if width == 60 {
            let row = agent.rows.len() - 1;
            agent.check(
                !agent.rows[row].contains("Shift+Drag") && !agent.rows[row].contains("Ctrl+P"),
                row,
                "optional hints should not displace the model",
            );
        } else {
            agent.last_hint("Shift+Drag Select text");
        }
    }

    command(&mut terminal, "Render the geometry fixture");
    let approval = Frame::capture(&mut terminal, Surface::Approval, width, language);
    approval.last_hint(language.choose("Esc 拒绝", "Esc Decline"));
    approval.find("must-not-run.txt");
    terminal.output.clear();
    terminal.send("\x1b");
    Frame::wait(&mut terminal, Surface::Agent, width, language, "本轮已停止");
    command(&mut terminal, "Render the geometry response");
    Frame::sized(
        &mut terminal,
        Surface::Agent,
        width,
        ROWS,
        language,
        &[
            "Geometry complete.",
            language.choose("Enter 发送", "Enter Send"),
        ],
    )
    .cjk_table();
    assert!(!fixture.project().join("must-not-run.txt").exists());

    for (route, surface, zh, en) in [
        ("/settings", Surface::Settings, "Esc 关闭", "Esc Close"),
        ("/help", Surface::Help, "Esc 关闭", "Esc Close"),
        ("/resume", Surface::Sessions, "Esc 返回", "Esc Back"),
        ("/model", Surface::Model, "Enter 确认", "Enter Confirm"),
    ] {
        command(&mut terminal, route);
        let screen = Frame::capture(&mut terminal, surface, width, language);
        if matches!(surface, Surface::Help) {
            screen.find(language.choose(zh, en));
            screen.help_columns();
        } else {
            screen.last_hint(language.choose(zh, en));
        }
        terminal.output.clear();
        terminal.send("\x1b");
        Frame::capture(&mut terminal, Surface::Agent, width, language);
    }

    command(&mut terminal, "/work");
    let home = Frame::capture(&mut terminal, Surface::WorkHome, width, language);
    home.last_hint(language.choose("Enter 打开", "Enter Open"));
    home.divider();
    let tags = language.tags();
    home.click(&mut terminal, tags[1]);
    let progress = Frame::capture(&mut terminal, Surface::WorkProgress, width, language);
    progress.find(language.choose("需要你 0", "Needs you 0"));
    progress.last_hint(language.choose("Esc 返回", "Esc Back"));
    progress.click(&mut terminal, tags[2]);
    let teams = Frame::capture(&mut terminal, Surface::WorkTeams, width, language);
    teams.last_hint(Surface::WorkTeams.label(language));
    teams.find(language.choose("M 手动分工", "M Assign roles manually"));
    teams.click(&mut terminal, tags[0]);
    Frame::capture(&mut terminal, Surface::WorkHome, width, language);
    for tag in tags {
        let expected = home.find(tag);
        for screen in [&progress, &teams] {
            let seen = screen.find(tag);
            screen.check(
                seen == expected,
                seen.1,
                &format!("{tag:?} shifted from {expected:?} to {seen:?}"),
            );
        }
    }
    terminal.quit();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_terminal_layout_matrix() {
    let start = Instant::now();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(mock)
        .expect(20)
        .mount(&server)
        .await;
    let provider = format!("{}/v1", server.uri());
    std::thread::scope(|profile| {
        for width in WIDTHS {
            let provider = &provider;
            profile.spawn(move || {
                for language in [Language::Zh, Language::En] {
                    run_case(provider, width, language);
                }
            });
        }
    });
    for language in [Language::Zh, Language::En] {
        narrow_model(&provider, language);
        narrow_approval(&provider, language);
    }
    server.verify().await;
    println!(
        "9 native surfaces × 4 widths × 2 languages: {:.2}s",
        start.elapsed().as_secs_f64()
    );
}
