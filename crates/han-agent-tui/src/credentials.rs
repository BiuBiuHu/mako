use anyhow::{Result, ensure};
use crossterm::{
    event::{EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    widgets::{Block, Paragraph, Wrap},
};
use std::io::{self, IsTerminal};

#[derive(Default)]
struct KeyInput {
    characters: Vec<char>,
    error: Option<&'static str>,
}

impl KeyInput {
    fn insert(&mut self, text: &str) {
        self.characters.extend(
            text.chars()
                .take(4096usize.saturating_sub(self.characters.len())),
        );
        self.error = None;
    }

    fn submit(&mut self) -> Option<String> {
        let key = self.characters.iter().collect::<String>().trim().to_owned();
        if key.is_empty() || !key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            self.error = Some("请输入非空 API Key；不能含空格、换行或非 ASCII 字符。");
            return None;
        }
        Some(key)
    }

    fn draw(&self, frame: &mut Frame, provider: &str, environment: &str) {
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(5),
            Constraint::Length(3),
            Constraint::Min(1),
        ])
        .split(frame.area());
        frame.render_widget(
            Paragraph::new(format!("{provider} · 配置 API Key"))
                .style(Style::default().fg(Color::Cyan))
                .block(Block::bordered().title(" Han Agent ")),
            areas[0],
        );
        frame.render_widget(Paragraph::new(format!("在界面输入或粘贴 API Key，即可开始使用。\n本次输入仅供本次 TUI 使用，不写入配置、会话或环境变量。\n也可在终端设置 {environment} 供后续启动读取。")).wrap(Wrap{trim:false}).block(Block::bordered().title(" 凭证设置 ")),areas[1]);
        // Never give raw secret characters to the renderer, even temporarily.
        let mask = "*".repeat(self.characters.len().min(64));
        frame.render_widget(
            Paragraph::new(mask).block(Block::bordered().title(" API Key（隐藏输入） ")),
            areas[2],
        );
        frame.render_widget(Paragraph::new(self.error.unwrap_or("Enter 确认 · Ctrl+U 清空 · Esc / Ctrl+Q 退出。这里只检查格式，连接结果在发送任务后显示。")).wrap(Wrap{trim:false}),areas[3]);
    }
}

/// Ask for a session-only credential before constructing a runtime. No logging or persistence.
pub async fn prompt_api_key(provider: &str, environment: &str) -> Result<Option<String>> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "TUI 需要交互终端；脚本请使用 run 或 serve"
    );
    let mut terminal = ratatui::try_init()?;
    let _restore = super::Restore;
    execute!(io::stdout(), EnableBracketedPaste)?;
    let mut input = KeyInput::default();
    loop {
        terminal.draw(|frame| input.draw(frame, provider, environment))?;
        // Keep the startup form free of EventStream background readers. The chat
        // frontend creates the single EventStream after this form returns.
        while !crossterm::event::poll(std::time::Duration::ZERO)? {
            tokio::time::sleep(std::time::Duration::from_millis(16)).await;
        }
        match crossterm::event::read()? {
            Event::Paste(text) => input.insert(&text),
            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Esc => return Ok(None),
                KeyCode::Char('q' | 'c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(None);
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.characters.clear();
                    input.error = None;
                }
                KeyCode::Enter => {
                    if let Some(key) = input.submit() {
                        return Ok(Some(key));
                    }
                }
                KeyCode::Backspace => {
                    input.characters.pop();
                    input.error = None;
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    input.insert(&c.to_string())
                }
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn validates_and_trims_credentials_without_echoing_errors() {
        for bad in ["", "  ", "bad key", "多字节", "a\nb", "a\u{1b}b"] {
            let mut input = KeyInput::default();
            input.insert(bad);
            assert!(input.submit().is_none());
        }
        let mut input = KeyInput::default();
        input.insert("  fixture-key\n");
        assert_eq!(input.submit().as_deref(), Some("fixture-key"));
    }

    #[test]
    fn rendered_screen_contains_masks_but_never_the_credential() {
        let mut input = KeyInput::default();
        input.insert("fixture-secret-never-display");
        let mut terminal = Terminal::new(TestBackend::new(100, 22)).unwrap();
        terminal
            .draw(|frame| input.draw(frame, "qwen/qwen4-max", "DASHSCOPE_API_KEY"))
            .unwrap();
        let rendered: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(rendered.contains("********"));
        assert!(!rendered.contains("fixture-secret"));
    }
}
