use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    widgets::Block,
};
use tui_textarea::TextArea;

const MAX_INPUT: usize = 100_000;
pub(crate) struct Editor {
    area: TextArea<'static>,
    history: Vec<String>,
    index: Option<usize>,
    draft: String,
    pub error: Option<String>,
}
impl Default for Editor {
    fn default() -> Self {
        let mut area = TextArea::default();
        area.set_cursor_line_style(Style::default());
        area.set_style(Style::default());
        area.set_placeholder_text("输入任务，/ 查看命令；↑ 找回上一条输入");
        Self {
            area,
            history: Vec::new(),
            index: None,
            draft: String::new(),
            error: None,
        }
    }
}
impl Editor {
    pub fn text(&self) -> String {
        self.area.lines().join("\n")
    }
    pub fn is_empty(&self) -> bool {
        self.text().is_empty()
    }
    pub fn lines(&self) -> usize {
        self.area.lines().len()
    }
    pub fn insert(&mut self, text: &str) {
        let clean: String = text
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        if self.text().chars().count() + clean.chars().count() > MAX_INPUT {
            self.error = Some(format!(
                "输入上限 {MAX_INPUT} 字符；本次粘贴未插入，原草稿保留。"
            ));
            return;
        }
        self.area.insert_str(clean);
        self.error = None;
    }
    pub fn clear(&mut self) {
        self.area = Self::default().area;
        self.index = None;
        self.error = None;
    }
    pub fn remember(&mut self, text: &str) {
        if self.history.last().is_none_or(|v| v != text) {
            self.history.push(text.into());
        }
        if self.history.len() > 100 {
            self.history.remove(0);
        }
        self.clear();
    }
    pub fn key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('u') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.clear();
            return;
        }
        if self.lines() == 1
            && matches!(key.code, KeyCode::Up | KeyCode::Down)
            && !self.history.is_empty()
        {
            if self.index.is_none() {
                self.draft = self.text();
            }
            self.index = match (self.index, key.code) {
                (None, KeyCode::Up) => Some(self.history.len() - 1),
                (Some(i), KeyCode::Up) => Some(i.saturating_sub(1)),
                (Some(i), KeyCode::Down) if i + 1 < self.history.len() => Some(i + 1),
                _ => None,
            };
            let text = self
                .index
                .map(|i| self.history[i].clone())
                .unwrap_or_else(|| self.draft.clone());
            self.area = Self::default().area;
            self.area.insert_str(text);
            return;
        }
        if matches!(key.code, KeyCode::Char(_))
            && self.text().chars().count() >= MAX_INPUT
            && !key.modifiers.contains(KeyModifiers::CONTROL)
        {
            self.error = Some(format!("输入已达 {MAX_INPUT} 字符，请删减后继续。"));
            return;
        }
        self.area.input(key);
    }
    pub fn draw(&mut self, frame: &mut Frame, area: Rect, running: bool) {
        let title = self.error.clone().unwrap_or_else(|| {
            if running {
                " 草稿 · 任务结束后按 Enter 发送 · Ctrl+C 取消当前任务 ".into()
            } else {
                " 任务 · Enter 发送 · Ctrl+J 换行 · Ctrl+U 清空 ".into()
            }
        });
        self.area.set_block(
            Block::bordered()
                .title(title)
                .border_style(Style::default().fg(if self.error.is_some() {
                    Color::Yellow
                } else {
                    Color::Cyan
                })),
        );
        frame.render_widget(&self.area, area);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multiline_unicode_history_and_rejected_paste_preserve_draft() {
        let mut editor = Editor::default();
        editor.insert("你好\nsecond");
        editor.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        editor.insert("X");
        assert!(editor.text().lines().next().unwrap().contains('X'));
        let before = editor.text();
        editor.insert(&"a".repeat(MAX_INPUT + 1));
        assert_eq!(editor.text(), before);
        assert!(editor.error.is_some());
        editor.remember("previous");
        editor.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(editor.text(), "previous");
        editor.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert!(editor.is_empty());
    }
}
