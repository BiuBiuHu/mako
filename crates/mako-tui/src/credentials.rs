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
    error: Option<String>,
    overflow: bool,
}

impl KeyInput {
    fn insert(&mut self, text: &str) {
        let remaining = 4096usize.saturating_sub(self.characters.len());
        if text.chars().count() > remaining {
            self.overflow = true;
            self.error =
                Some("API Key 超过 4096 字符，请清空后重新输入；未截取或保存内容。".into());
            return;
        }
        self.characters.extend(text.chars());
        self.overflow = false;
        self.error = None;
    }

    fn submit(&mut self) -> Option<String> {
        if self.overflow {
            return None;
        }
        let key = self.characters.iter().collect::<String>().trim().to_owned();
        if key.is_empty() || !key.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            self.error = Some("请输入非空 API Key；不能含空格、换行或非 ASCII 字符。".into());
            return None;
        }
        Some(key)
    }

    fn draw(&self, frame: &mut Frame, provider: &str, environment: &str) {
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(6),
            Constraint::Length(3),
            Constraint::Min(1),
        ])
        .split(frame.area());
        frame.render_widget(
            Paragraph::new(format!("{provider} · 配置 API Key"))
                .style(Style::default().fg(Color::Cyan))
                .block(Block::bordered().title(" Mako ")),
            areas[0],
        );
        frame.render_widget(Paragraph::new(format!("在界面输入或粘贴 API Key，即可开始使用。\nEnter 会保存到系统凭证库，重启后自动读取；不写入项目或会话。\n系统钥匙串访问弹窗使用 Mac 登录密码。\n也可设置 {environment} 供后续启动读取。")).wrap(Wrap{trim:false}).block(Block::bordered().title(" 凭证设置 ")),areas[1]);
        // Never give raw secret characters to the renderer, even temporarily.
        let mask = "*".repeat(self.characters.len().min(64));
        frame.render_widget(
            Paragraph::new(mask).block(Block::bordered().title(" API Key（隐藏输入） ")),
            areas[2],
        );
        frame.render_widget(Paragraph::new(self.error.as_deref().unwrap_or("Enter 保存 · Ctrl+R 仅本次 · Ctrl+U 清空 · Esc 取消。这里只检查格式，连接结果在发送任务后显示。")).wrap(Wrap{trim:false}),areas[3]);
    }
}

/// Ask for a credential and save through the host callback; Ctrl+R explicitly skips storage.
pub async fn prompt_api_key_persisted(
    provider: &str,
    environment: &str,
    save: impl Fn(&str) -> Result<()>,
) -> Result<Option<String>> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "TUI 需要交互终端；脚本请使用 run 或 serve"
    );
    let mut terminal = ratatui::try_init()?;
    terminal.clear()?;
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
                    input.overflow = false;
                    input.error = None;
                }
                KeyCode::Char('r') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Some(key) = input.submit() {
                        return Ok(Some(key));
                    }
                }
                KeyCode::Enter => {
                    if let Some(key) = input.submit() {
                        if save(&key).is_ok() {
                            return Ok(Some(key));
                        }
                        input.error = Some("系统凭证库保存失败。请解锁后按 Enter 重试；Ctrl+R 可明确选择仅本次使用。".into());
                    }
                }
                KeyCode::Backspace => {
                    input.characters.pop();
                    input.overflow = false;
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

pub enum CredentialRecovery {
    Retry,
    EnterKey,
    Cancel,
}

/// No editable secret field until the user explicitly chooses to replace the key.
pub async fn credential_recovery(provider: &str, environment: &str) -> Result<CredentialRecovery> {
    let mut terminal = ratatui::try_init()?;
    let _restore = super::Restore;
    terminal.clear()?;
    loop {
        terminal.draw(|frame| {
            let body=format!("{provider} 的凭证暂时无法读取，原有密钥未修改。\n请解锁系统凭证库并允许访问，或设置 {environment} 后重新启动。\n\nEnter 重试读取 · F3 手动输入新 Key · Esc 取消");
            frame.render_widget(Paragraph::new(body).wrap(Wrap{trim:false}).block(Block::bordered().title(" 无法读取系统凭证库 ")),frame.area());
        })?;
        if let Event::Key(key) = super::read_terminal_event().await? {
            if key.kind == KeyEventKind::Release {
                continue;
            }
            match key.code {
                KeyCode::Enter => return Ok(CredentialRecovery::Retry),
                KeyCode::F(3) => return Ok(CredentialRecovery::EnterKey),
                KeyCode::Esc => return Ok(CredentialRecovery::Cancel),
                KeyCode::Char('q' | 'c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(CredentialRecovery::Cancel);
                }
                _ => {}
            }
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
    fn oversized_paste_is_rejected_instead_of_saving_a_truncated_key() {
        let mut input = KeyInput::default();
        input.insert(&"a".repeat(4097));
        assert!(input.characters.is_empty());
        assert!(input.submit().is_none());
        assert!(input.error.is_some());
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
