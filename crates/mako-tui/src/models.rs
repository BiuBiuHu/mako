use anyhow::{Result, ensure};
use crossterm::{
    event::{Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
};
use ratatui::{
    layout::{Constraint, Layout},
    style::{Color, Style},
    widgets::{Block, List, ListItem, ListState, Paragraph},
};
use std::io::{self, IsTerminal};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelPreset {
    pub provider: String,
    pub model: String,
}

struct Selection {
    presets: Vec<ModelPreset>,
    index: usize,
    model: String,
    error: bool,
}
impl Selection {
    fn new(presets: &[ModelPreset], provider: &str, model: &str) -> Self {
        let index = presets
            .iter()
            .position(|p| p.provider == provider && p.model == model)
            .or_else(|| presets.iter().position(|p| p.provider == provider))
            .unwrap_or(0);
        Self {
            presets: presets.to_vec(),
            index,
            model: model.into(),
            error: false,
        }
    }
    fn move_model(&mut self, delta: isize) {
        self.index = (self.index as isize + delta).rem_euclid(self.presets.len() as isize) as usize;
        self.model = self.presets[self.index].model.clone();
        self.error = false;
    }
    fn selected(&mut self) -> Option<ModelPreset> {
        if self.model.len() > 256
            || self.model.trim().is_empty()
            || !self.model.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            self.error = true;
            return None;
        }
        Some(ModelPreset {
            provider: self.presets[self.index].provider.clone(),
            model: self.model.clone(),
        })
    }
}

pub async fn select_model(
    presets: &[ModelPreset],
    provider: &str,
    model: &str,
) -> Result<Option<ModelPreset>> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "TUI 需要交互终端；脚本请使用 run 或 serve"
    );
    ensure!(!presets.is_empty(), "没有可用的模型厂商配置");
    let mut terminal = ratatui::try_init()?;
    terminal.clear()?;
    let _restore = super::Restore;
    execute!(io::stdout(), crossterm::event::EnableBracketedPaste)?;
    let mut selection = Selection::new(presets, provider, model);
    let mut list_state = ListState::default();
    let mut editor = tui_textarea::TextArea::new(vec![selection.model.clone()]);
    loop {
        editor.set_block(Block::bordered().title(" 模型 ID · 可编辑；Ctrl+U 清空 "));
        editor.set_cursor_line_style(Style::default());
        terminal.draw(|frame| {
            let parts = Layout::vertical([
                Constraint::Length(3),
                Constraint::Length(
                    (selection.presets.len().min(12) as u16 + 2)
                        .min(frame.area().height.saturating_sub(8)),
                ),
                Constraint::Length(3),
                Constraint::Min(1),
            ])
            .split(frame.area());
            frame.render_widget(
                Paragraph::new("选择模型 · 保留对话和工具结果，移除旧模型的专用推理字段")
                    .style(Style::default().fg(Color::Cyan))
                    .block(Block::bordered().title(" 模型设置 ")),
                parts[0],
            );
            let rows = selection
                .presets
                .iter()
                .map(|p| ListItem::new(format!("{} · {}", p.provider, p.model)))
                .collect::<Vec<_>>();
            list_state.select(Some(selection.index));
            frame.render_stateful_widget(
                List::new(rows)
                    .highlight_symbol("▶ ")
                    .highlight_style(Style::default().fg(Color::Cyan))
                    .block(Block::bordered().title(" ↑ / ↓ 选择厂商与模型 ")),
                parts[1],
                &mut list_state,
            );
            frame.render_widget(&editor, parts[2]);
            frame.render_widget(
                Paragraph::new(if selection.error {
                    "模型 ID 必须为 1..256 字节 ASCII，不能包含空格"
                } else {
                    "输入或粘贴模型 ID · Enter 确认 · Esc 取消 · Ctrl+Q 退出面板"
                }),
                parts[3],
            );
        })?;
        match super::read_terminal_event().await? {
            Event::Paste(text) => {
                if text.len() <= 256 {
                    selection.model = text.trim().into();
                    editor = tui_textarea::TextArea::new(vec![selection.model.clone()]);
                    selection.error = false;
                } else {
                    selection.error = true;
                }
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Esc => return Ok(None),
                KeyCode::Char('q' | 'c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(None);
                }
                KeyCode::Up => {
                    selection.move_model(-1);
                    editor = tui_textarea::TextArea::new(vec![selection.model.clone()]);
                }
                KeyCode::Down | KeyCode::Tab => {
                    selection.move_model(1);
                    editor = tui_textarea::TextArea::new(vec![selection.model.clone()]);
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    selection.model.clear();
                    editor = tui_textarea::TextArea::default();
                }
                KeyCode::Backspace => {
                    editor.input(key);
                    selection.model = editor.lines().join("\n");
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    if selection.model.len() < 256 {
                        editor.insert_char(c);
                        selection.model = editor.lines().join("\n");
                    }
                }
                KeyCode::Enter => {
                    if let Some(value) = selection.selected() {
                        return Ok(Some(value));
                    }
                }
                _ => {
                    editor.input(key);
                    selection.model = editor.lines().join("\n");
                }
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_model_picker_selects_the_current_model_within_a_provider() {
        let presets = ["glm-5.4", "glm-5.3", "glm-4.7"].map(|model| ModelPreset {
            provider: "glm".into(),
            model: model.into(),
        });
        let mut selection = Selection::new(&presets, "glm", "glm-5.3");
        assert_eq!(selection.index, 1);
        selection.move_model(1);
        assert_eq!(selection.selected().unwrap().model, "glm-4.7");
        selection.move_model(1);
        assert_eq!(selection.selected().unwrap().model, "glm-5.4");
        let mut custom = Selection::new(&presets, "glm", "private-model");
        assert_eq!(custom.selected().unwrap().model, "private-model");
    }
    #[test]
    fn provider_navigation_and_custom_model_are_independent() {
        let presets = vec![
            ModelPreset {
                provider: "qwen".into(),
                model: "qwen4-max".into(),
            },
            ModelPreset {
                provider: "glm".into(),
                model: "glm-4.7".into(),
            },
        ];
        let mut s = Selection::new(&presets, "qwen", "custom");
        assert_eq!(s.selected().unwrap().model, "custom");
        s.move_model(1);
        assert_eq!(s.selected().unwrap(), presets[1]);
        s.model = "another-model".into();
        assert_eq!(s.selected().unwrap().model, "another-model");
        s.model = "bad id".into();
        assert!(s.selected().is_none());
    }
}
