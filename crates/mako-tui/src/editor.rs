use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Style},
    text::Line,
    widgets::{Block, Paragraph},
};
use tui_textarea::TextArea;
use unicode_width::UnicodeWidthChar;

const PLACEHOLDER: &str = "输入任务，/ 查看命令；↑ 找回上一条输入";
const TAB: &str = "    ";

const MAX_INPUT: usize = 100_000;
pub(crate) struct Editor {
    area: TextArea<'static>,
    history: Vec<String>,
    index: Option<usize>,
    draft: String,
    pub error: Option<String>,
    /// First visible wrapped row; keeps the cursor row on screen.
    top: usize,
}
impl Default for Editor {
    fn default() -> Self {
        let mut area = TextArea::default();
        // TextArea only holds the editing state; `draw` renders the text itself.
        area.set_cursor_line_style(Style::default());
        area.set_style(Style::default());
        Self {
            area,
            history: Vec::new(),
            index: None,
            draft: String::new(),
            error: None,
            top: 0,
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
    /// Soft-wrap the text by display width (CJK characters take two columns) and
    /// locate the cursor in those wrapped rows.
    ///
    /// tui-textarea 0.7 scrolls horizontally by character count while the terminal
    /// counts columns, so a long Chinese line ran past the edge before it scrolled
    /// and its drawn cursor left the screen. It also never places the terminal's
    /// own cursor, so IME composition text appeared wherever the last frame ended.
    fn layout(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let width = width.max(1);
        let (cursor_line, cursor_char) = self.area.cursor();
        let mut rows = Vec::new();
        let mut cursor = (0, 0);
        for (index, line) in self.area.lines().iter().enumerate() {
            let mut row = String::new();
            let mut column = 0;
            for (position, character) in line.chars().enumerate() {
                let size = if character == '\t' {
                    TAB.len()
                } else {
                    character.width().unwrap_or(0)
                };
                if column + size > width && column > 0 {
                    rows.push(std::mem::take(&mut row));
                    column = 0;
                }
                if index == cursor_line && position == cursor_char {
                    cursor = (rows.len(), column);
                }
                if character == '\t' {
                    row.push_str(TAB);
                } else {
                    row.push(character);
                }
                column += size;
            }
            if index == cursor_line && cursor_char >= line.chars().count() {
                if column >= width {
                    rows.push(std::mem::take(&mut row));
                    column = 0;
                }
                cursor = (rows.len(), column);
            }
            rows.push(row);
        }
        (rows, cursor)
    }

    /// Rows the input needs at this inner width, for sizing the input box.
    pub fn visual_rows(&self, width: u16) -> usize {
        self.layout(usize::from(width)).0.len()
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect, running: bool) {
        let title = self.error.clone().unwrap_or_else(|| {
            if running {
                " 插话 · Enter 发送（下一步送达）· Ctrl+C 取消当前任务 ".into()
            } else {
                " 任务 · Enter 发送 · Ctrl+J 换行 · Ctrl+U 清空 ".into()
            }
        });
        let block = Block::bordered()
            .title(title)
            .border_style(Style::default().fg(if self.error.is_some() {
                Color::Yellow
            } else {
                Color::Cyan
            }));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let (rows, (row, column)) = if self.is_empty() {
            frame.render_widget(
                Paragraph::new(PLACEHOLDER).style(Style::default().fg(Color::DarkGray)),
                inner,
            );
            (Vec::new(), (0, 0))
        } else {
            self.layout(usize::from(inner.width))
        };
        let height = usize::from(inner.height);
        if row < self.top {
            self.top = row;
        } else if row >= self.top + height {
            self.top = row + 1 - height;
        }
        if !rows.is_empty() {
            let visible: Vec<Line> = rows
                .iter()
                .skip(self.top)
                .take(height)
                .map(|row| Line::raw(row.as_str()))
                .collect();
            frame.render_widget(Paragraph::new(visible), inner);
        }
        // The real terminal cursor: IME candidates and composition follow it.
        let column = column.min(usize::from(inner.width) - 1);
        frame.set_cursor_position(Position::new(
            inner.x + column as u16,
            inner.y + (row - self.top) as u16,
        ));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wide_characters_wrap_and_the_cursor_follows_them() {
        let mut editor = Editor::default();
        editor.insert("中文输入法测试");
        // 7 wide characters = 14 columns; width 10 wraps after 5 of them.
        let (rows, cursor) = editor.layout(10);
        assert_eq!(rows, vec!["中文输入法", "测试"]);
        assert_eq!(cursor, (1, 4));
        // Move left into the middle: the cursor stays on the character, not at the end.
        for _ in 0..3 {
            editor.key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        }
        assert_eq!(editor.layout(10).1, (0, 8));
        editor.insert("X");
        assert_eq!(editor.text(), "中文输入X法测试");
        assert_eq!(editor.layout(10).1, (1, 0));
        // Filling a row exactly puts the end cursor on a fresh row.
        let mut full = Editor::default();
        full.insert("一二三四五");
        assert_eq!(
            full.layout(10),
            (vec!["一二三四五".into(), String::new()], (1, 0))
        );
        assert_eq!(full.visual_rows(10), 2);
    }

    #[test]
    fn terminal_cursor_is_placed_at_the_input_position() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut editor = Editor::default();
        editor.insert("你好\nab");
        editor.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        let mut terminal = Terminal::new(TestBackend::new(20, 5)).unwrap();
        terminal
            .draw(|frame| editor.draw(frame, frame.area(), false))
            .unwrap();
        // Border at (0,0); row 0 is "你好", cursor after 2 chars = column 4 (both wide).
        terminal
            .backend_mut()
            .assert_cursor_position(Position::new(5, 1));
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
}
