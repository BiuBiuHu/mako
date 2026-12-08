//! Terminal frontend. All execution is delegated to han-agent-runtime.
mod credentials;
use anyhow::{Result, ensure};
pub use credentials::prompt_api_key;
use crossterm::{
    event::{
        DisableBracketedPaste, EnableBracketedPaste, Event, EventStream, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute,
};
use futures_util::StreamExt;
use han_agent_runtime::{
    EventEnvelope, ProgressEvent, RuntimeEvent, RuntimeHandle, RuntimeSnapshot, RuntimeStatus,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::{Line, Text},
    widgets::{Block, Borders, Paragraph},
};
use std::{
    collections::VecDeque,
    io::{self, IsTerminal},
    time::Duration,
};
use unicode_width::UnicodeWidthChar;

const MAX_INPUT: usize = 10_000;

#[derive(Default)]
struct View {
    last_sequence: u64,
    input: Vec<char>,
    cursor: usize,
    messages: VecDeque<String>,
    tools: VecDeque<String>,
    scroll: usize,
}

fn push(queue: &mut VecDeque<String>, value: String) {
    let mut characters = value
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    let mut value: String = characters.by_ref().take(64_000).collect();
    if characters.next().is_some() {
        value.push_str("\n[界面显示已截断]");
    }
    queue.push_back(value);
    while queue.len() > 200 {
        queue.pop_front();
    }
}

impl View {
    fn insert(&mut self, text: &str) {
        let insert: Vec<_> = text
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .take(MAX_INPUT.saturating_sub(self.input.len()))
            .collect();
        let count = insert.len();
        self.input.splice(self.cursor..self.cursor, insert);
        self.cursor += count;
    }

    fn event(&mut self, event: EventEnvelope) {
        if event.sequence <= self.last_sequence {
            return;
        }
        self.last_sequence = event.sequence;
        match event.event {
            RuntimeEvent::Started { prompt } => {
                push(&mut self.messages, format!("你\n{prompt}"));
                self.scroll = 0;
            }
            RuntimeEvent::Progress { event } => match event {
                ProgressEvent::StepStarted { step } => {
                    push(&mut self.tools, format!("第 {step} 轮模型调用"))
                }
                ProgressEvent::ToolStarted { name, .. } => {
                    push(&mut self.tools, format!("▶ {name}"))
                }
                ProgressEvent::ToolFinished { name, result, .. } => {
                    let detail = if result["ok"] == true {
                        "完成"
                    } else {
                        result["error"].as_str().unwrap_or("失败")
                    };
                    push(&mut self.tools, format!("{name}: {detail}"));
                }
            },
            RuntimeEvent::Completed { result } => {
                push(
                    &mut self.messages,
                    format!("Han · {} 轮\n{}", result.steps, result.text),
                );
                self.scroll = 0;
            }
            RuntimeEvent::Failed { error } => push(&mut self.messages, format!("错误\n{error}")),
            RuntimeEvent::Cancelled => push(
                &mut self.messages,
                "任务已取消；已完成的操作不会回滚。".into(),
            ),
            RuntimeEvent::Closed => {}
        }
    }

    fn draw(&self, frame: &mut Frame, title: &str, snapshot: &RuntimeSnapshot) {
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(5),
            Constraint::Length(1),
        ])
        .split(frame.area());
        let status = match snapshot.status {
            RuntimeStatus::Idle => "就绪",
            RuntimeStatus::Running => "执行中",
            RuntimeStatus::Completed => "已完成",
            RuntimeStatus::Failed => "失败",
            RuntimeStatus::Cancelled => "已取消",
            RuntimeStatus::Closed => "已关闭",
        };
        frame.render_widget(
            Paragraph::new(format!(
                "{title}  |  {status}  |  任务 #{}",
                snapshot.run_id
            ))
            .style(Style::default().fg(Color::Cyan))
            .block(Block::bordered().title(" Han Agent ")),
            areas[0],
        );
        let panels = Layout::horizontal([Constraint::Percentage(70), Constraint::Percentage(30)])
            .split(areas[1]);
        let conversation = self
            .messages
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n");
        let logs = self.tools.iter().cloned().collect::<Vec<_>>().join("\n");
        render_scrolled(frame, panels[0], " 对话 ", &conversation, self.scroll);
        render_scrolled(frame, panels[1], " 执行记录 ", &logs, 0);
        let mut input = self.input.clone();
        input.insert(self.cursor, '▏');
        let input: String = input.into_iter().collect();
        render_scrolled(frame, areas[2], " 任务 · 执行时可编辑下一条 ", &input, 0);
        frame.render_widget(
            Paragraph::new(
                "Enter 发送 · Shift+Enter 换行 · Esc 取消 · PgUp/PgDn 滚动 · Ctrl+Q 退出",
            ),
            areas[3],
        );
    }
}

// Character wrapping keeps scroll offsets deterministic for CJK and multiline text.
fn wrapped(text: &str, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for source in text.split('\n') {
        let mut line = String::new();
        let mut columns = 0;
        for character in source.chars() {
            let character = if character.is_control() {
                ' '
            } else {
                character
            };
            let size = character.width().unwrap_or(0);
            if columns + size > width && !line.is_empty() {
                lines.push(Line::from(std::mem::take(&mut line)));
                columns = 0;
            }
            line.push(character);
            columns += size;
        }
        lines.push(Line::from(line));
    }
    lines
}

fn render_scrolled(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    title: &str,
    text: &str,
    offset: usize,
) {
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    let lines = wrapped(text, usize::from(inner.width));
    let start = lines
        .len()
        .saturating_sub(usize::from(inner.height))
        .saturating_sub(offset);
    let visible: Vec<_> = lines
        .into_iter()
        .skip(start)
        .take(usize::from(inner.height))
        .collect();
    frame.render_widget(Paragraph::new(Text::from(visible)).block(block), area);
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
        ratatui::restore();
    }
}

/// Run the terminal frontend and wait for runtime cleanup before restoring the terminal.
pub async fn run(runtime: RuntimeHandle, title: &str) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "TUI 需要交互终端；脚本请使用 run 或 serve"
    );
    let mut terminal = ratatui::try_init()?;
    let _restore = Restore;
    execute!(io::stdout(), EnableBracketedPaste)?;
    let mut events = runtime.subscribe();
    let mut input = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut view = View::default();
    push(
        &mut view.messages,
        "输入编码任务开始执行。权限由启动参数决定。".into(),
    );
    let result: Result<()> = async {
        loop {
            terminal.draw(|frame| view.draw(frame, title, &runtime.snapshot()))?;
            tokio::select! {
                _ = tick.tick() => {},
                event = events.recv() => match event {
                    Ok(event) => view.event(event),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        let snapshot = runtime.snapshot();
                        view.last_sequence = snapshot.sequence;
                        push(&mut view.tools, format!("跳过 {skipped} 条过期事件，已同步状态：{:?}",snapshot.status));
                        if let Some(result) = snapshot.last_result { push(&mut view.messages,result.text); }
                        if let Some(error) = snapshot.last_error { push(&mut view.messages,error); }
                    },
                    Err(_) => break,
                },
                event = input.next() => {
                    let Some(event) = event else { break; };
                    match event? {
                        Event::Paste(text) => view.insert(&text),
                        Event::Key(key) if key.kind != KeyEventKind::Release => {
                            let snapshot = runtime.snapshot();
                            match key.code {
                                KeyCode::Char('q') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                    if snapshot.status == RuntimeStatus::Running { runtime.cancel(snapshot.run_id); } else { break; }
                                },
                                KeyCode::Esc => { runtime.cancel(snapshot.run_id); },
                                KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => view.insert("\n"),
                                KeyCode::Enter if !view.input.is_empty() => {
                                    let prompt: String = view.input.iter().collect();
                                    match runtime.submit(prompt) {
                                        Ok(_) => { view.input.clear(); view.cursor = 0; },
                                        Err(error) => push(&mut view.tools,error.to_string()),
                                    }
                                },
                                KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => view.insert(&c.to_string()),
                                KeyCode::Left => view.cursor = view.cursor.saturating_sub(1),
                                KeyCode::Right => view.cursor = (view.cursor + 1).min(view.input.len()),
                                KeyCode::Home => view.cursor = 0,
                                KeyCode::End => view.cursor = view.input.len(),
                                KeyCode::Backspace if view.cursor > 0 => { view.cursor -= 1; view.input.remove(view.cursor); },
                                KeyCode::Delete if view.cursor < view.input.len() => { view.input.remove(view.cursor); },
                                KeyCode::PageUp => view.scroll = view.scroll.saturating_add(10),
                                KeyCode::PageDown => view.scroll = view.scroll.saturating_sub(10),
                                _ => {},
                            }
                        },
                        _ => {},
                    }
                },
            }
        }
        Ok(())
    }.await;
    runtime.shutdown().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use han_agent_runtime::RunResult;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn unicode_input_supports_insertion_at_character_cursor() {
        let mut view = View::default();
        view.insert("你好🦀");
        view.cursor = 1;
        view.insert("Rust");
        assert_eq!(view.input.iter().collect::<String>(), "你Rust好🦀");
        assert_eq!(view.cursor, 5);
    }

    #[test]
    fn ignores_old_events_after_snapshot_recovery() {
        let mut view = View {
            last_sequence: 100,
            ..View::default()
        };
        view.event(EventEnvelope {
            sequence: 99,
            run_id: 1,
            event: RuntimeEvent::Started {
                prompt: "旧消息".into(),
            },
        });
        assert!(view.messages.is_empty());
        view.event(EventEnvelope {
            sequence: 101,
            run_id: 2,
            event: RuntimeEvent::Started {
                prompt: "新消息".into(),
            },
        });
        assert_eq!(view.messages.len(), 1);
        assert!(view.messages[0].contains("新消息"));
    }

    #[test]
    fn renders_runtime_results_and_tool_activity_in_small_and_normal_terminals() {
        let mut view = View::default();
        view.event(EventEnvelope {
            sequence: 1,
            run_id: 1,
            event: RuntimeEvent::Started {
                prompt: "修复测试".into(),
            },
        });
        view.event(EventEnvelope {
            sequence: 2,
            run_id: 1,
            event: RuntimeEvent::Progress {
                event: ProgressEvent::ToolStarted {
                    call_id: "1".into(),
                    name: "read_file".into(),
                },
            },
        });
        view.event(EventEnvelope {
            sequence: 3,
            run_id: 1,
            event: RuntimeEvent::Completed {
                result: RunResult {
                    text: "修复完成".into(),
                    steps: 2,
                    usage: vec![],
                },
            },
        });
        for (width, height) in [(100, 25), (20, 8), (2, 2)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| view.draw(frame, "qwen/qwen4-max", &RuntimeSnapshot::default()))
                .unwrap();
            if width == 100 {
                let buffer = terminal.backend().buffer();
                let rendered: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
                assert!(rendered.contains("read_file"));
                // Wide glyphs occupy a symbol cell plus a blank continuation cell.
                assert!(rendered.replace(' ', "").contains("修复完成"));
            }
        }
    }
}
