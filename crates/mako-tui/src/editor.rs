use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style, Stylize},
    widgets::Block,
};
use tui_textarea::TextArea;

const MAX_INPUT: usize = 100_000;
const PLACEHOLDER: &str = "输入任务，/ 查看命令；↑ 找回上一条输入";
pub(crate) struct Editor {
    area: TextArea<'static>,
    history: Vec<String>,
    index: Option<usize>,
    draft: String,
    pub error: Option<String>,
    /// Images attached to the next message (docs/image-input).
    pub images: Vec<mako_sdk::ImageRef>,
    /// Next-prompt suggestion shown as grey text while the input is empty;
    /// Tab or → puts it in the input (docs/prompt-suggestion).
    suggestion: Option<String>,
    /// Counts every edit (key or paste), so a suggestion that arrives after the
    /// user started typing is not shown even if the input is empty again.
    pub edits: u64,
}
impl Default for Editor {
    fn default() -> Self {
        let mut area = TextArea::default();
        area.set_cursor_line_style(Style::default());
        area.set_style(Style::default());
        area.set_placeholder_text(PLACEHOLDER);
        Self {
            area,
            history: Vec::new(),
            index: None,
            draft: String::new(),
            error: None,
            images: Vec::new(),
            suggestion: None,
            edits: 0,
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
    pub fn suggestion(&self) -> Option<&str> {
        self.suggestion.as_deref()
    }
    /// Show a suggestion; ignored once the user has typed something.
    pub fn set_suggestion(&mut self, text: String) {
        if self.is_empty() && self.images.is_empty() {
            self.suggestion = Some(text);
        }
    }
    pub fn dismiss_suggestion(&mut self) {
        self.suggestion = None;
    }
    /// Put the suggestion into the empty input (Tab / →). Not sent: the user
    /// reviews it and presses Enter.
    pub fn accept_suggestion(&mut self) -> bool {
        if !self.is_empty() {
            return false;
        }
        let Some(text) = self.suggestion.take() else {
            return false;
        };
        self.edits += 1;
        self.area.insert_str(text);
        true
    }
    pub fn insert(&mut self, text: &str) {
        self.edits += 1;
        self.suggestion = None;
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
    /// True when the character just before the cursor is `\`: Enter then
    /// continues the line instead of sending (shell-style continuation that
    /// works in every terminal, see docs/multiline-input).
    pub fn backslash_before_cursor(&self) -> bool {
        let (row, col) = self.area.cursor();
        col > 0
            && self.area.lines()[row]
                .chars()
                .nth(col - 1)
                .is_some_and(|c| c == '\\')
    }
    /// Replace the `\` before the cursor with a line break.
    pub fn continue_line(&mut self) {
        if self.backslash_before_cursor() {
            self.area.delete_char();
            self.area.insert_newline();
            self.error = None;
        }
    }
    pub fn clear(&mut self) {
        self.area = Self::default().area;
        self.index = None;
        self.error = None;
        self.images.clear();
        self.suggestion = None;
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
        if self.suggestion.is_some()
            && matches!(key.code, KeyCode::Tab | KeyCode::Right)
            && self.accept_suggestion()
        {
            return;
        }
        self.edits += 1;
        self.suggestion = None;
        if key.code == KeyCode::Backspace && self.is_empty() && self.images.pop().is_some() {
            self.error = None;
            return;
        }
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
                " 插话 · Enter 发送（下一步送达）· Shift+Enter / Ctrl+J 换行 · Ctrl+C 取消当前任务 "
                    .into()
            } else if self.suggestion.is_some() && self.is_empty() {
                " 任务 · Tab / → 采用建议 · 直接输入忽略 · Shift+Enter / Ctrl+J 换行 ".into()
            } else {
                " 任务 · Enter 发送 · Shift+Enter / Ctrl+J / \\+Enter 换行 · Ctrl+U 清空 ".into()
            }
        });
        let mut block = Block::bordered().title(title);
        if !self.images.is_empty() {
            let names: Vec<String> = self
                .images
                .iter()
                .enumerate()
                .map(|(i, image)| format!("[{}] {}", i + 1, image.label()))
                .collect();
            block = block.title_bottom(format!(
                " 图片 {} · 空输入时 Backspace 删除最后一张 ",
                names.join(" ")
            ));
        }
        self.area.set_block(
            block.border_style(Style::default().fg(if self.error.is_some() {
                Color::Yellow
            } else {
                Color::Cyan
            })),
        );
        match &self.suggestion {
            Some(text) => {
                self.area.set_placeholder_text(text.clone());
                self.area
                    .set_placeholder_style(Style::default().fg(Color::DarkGray).italic());
            }
            None => {
                self.area.set_placeholder_text(PLACEHOLDER);
                self.area
                    .set_placeholder_style(Style::default().fg(Color::DarkGray));
            }
        }
        frame.render_widget(&self.area, area);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suggestion_is_accepted_with_tab_or_right_and_dropped_by_typing() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut editor = Editor::default();
        editor.set_suggestion("运行测试".into());
        let mut terminal = Terminal::new(TestBackend::new(60, 4)).unwrap();
        terminal.draw(|f| editor.draw(f, f.area(), false)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("运") && screen.contains("Tab"), "{screen}");
        // Tab puts it in the input but does not send it.
        editor.key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(editor.text(), "运行测试");
        assert!(editor.suggestion().is_none());
        editor.clear();
        editor.set_suggestion("commit".into());
        editor.key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(editor.text(), "commit");
        // Typing dismisses it; deleting back to empty does not bring it back.
        editor.clear();
        editor.set_suggestion("commit".into());
        let edits = editor.edits;
        editor.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        editor.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert!(editor.is_empty() && editor.suggestion().is_none());
        assert!(editor.edits > edits);
        editor.key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_ne!(editor.text(), "commit");
        // A draft blocks a late suggestion.
        editor.clear();
        editor.insert("draft");
        editor.set_suggestion("commit".into());
        assert!(editor.suggestion().is_none());
    }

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

    #[test]
    fn backslash_enter_continues_line_only_right_after_backslash() {
        let mut editor = Editor::default();
        editor.insert("first \\");
        assert!(editor.backslash_before_cursor());
        editor.continue_line();
        editor.insert("second");
        assert_eq!(editor.text(), "first \nsecond");
        assert!(!editor.backslash_before_cursor());
        // A backslash elsewhere on the line does not count.
        editor.clear();
        editor.insert("C:\\dir");
        assert!(!editor.backslash_before_cursor());
        // Cursor moved back to just after the backslash: continuation splits there.
        for _ in 0..3 {
            editor.key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        }
        assert!(editor.backslash_before_cursor());
        editor.continue_line();
        assert_eq!(editor.text(), "C:\ndir");
        assert!(!Editor::default().backslash_before_cursor());
    }

    #[test]
    fn attached_images_show_and_backspace_removes_them_only_when_empty() {
        use ratatui::{Terminal, backend::TestBackend};
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        let mut editor = Editor::default();
        editor
            .images
            .push(mako_sdk::ImageRef::from_bytes("shot.png", png).unwrap());
        let mut terminal = Terminal::new(TestBackend::new(80, 5)).unwrap();
        terminal.draw(|f| editor.draw(f, f.area(), false)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("[1] shot.png 1 KB"), "{screen}");
        editor.insert("ab");
        editor.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        editor.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(editor.images.len(), 1);
        editor.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert!(editor.images.is_empty());
        editor
            .images
            .push(mako_sdk::ImageRef::from_bytes("a.png", b"\x89PNG\r\n\x1a\n".to_vec()).unwrap());
        editor.remember("sent");
        assert!(editor.images.is_empty());
    }
}
