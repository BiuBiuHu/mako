//! Terminal frontend. All execution is delegated to han-agent-runtime.
mod approvals;
mod credentials;
mod models;
use anyhow::{Result, ensure};
pub use credentials::prompt_api_key_persisted;
use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind,
    },
    execute,
};
use han_agent_runtime::{
    ApprovalDecision, EventEnvelope, ProgressEvent, RuntimeEvent, RuntimeHandle, RuntimeSnapshot,
    RuntimeStatus,
};
pub use models::{ModelPreset, select_model};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::{Line, Text},
    widgets::{Block, Borders, Paragraph},
};
use std::{
    collections::VecDeque,
    future::Future,
    io::{self, IsTerminal},
    time::Duration,
};
use unicode_width::UnicodeWidthChar;

const MAX_INPUT: usize = 10_000;

#[derive(Default)]
struct View {
    approval: approvals::ApprovalView,
    last_sequence: u64,
    input: Vec<char>,
    cursor: usize,
    messages: VecDeque<String>,
    tools: VecDeque<String>,
    scroll: usize,
    scroll_max: usize,
    tool_scroll: usize,
    tool_scroll_max: usize,
    tool_column: u16,
    tools_focused: bool,
    rendered: Option<(u16, Vec<Line<'static>>)>,
    anchor: Option<(u16, usize)>,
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
        // Invalidate the Markdown cache only when messages change below.
        if !matches!(&event.event, RuntimeEvent::Progress { .. }) {
            if let Some((width, lines)) = self.rendered.take() {
                if self.scroll > 0 {
                    self.anchor = Some((width, lines.len()));
                }
            }
        }
        match event.event {
            RuntimeEvent::ModelChanged { provider, model } => push(
                &mut self.messages,
                format!("已切换模型：{provider}/{model}；保留对话上下文。"),
            ),
            RuntimeEvent::Started { prompt } => {
                push(&mut self.messages, format!("### 你\n\n{prompt}"));
            }
            RuntimeEvent::Progress { event } => match event {
                ProgressEvent::ApprovalRequested { request } => {
                    push(&mut self.tools, format!("等待审批：{}", request.tool_name))
                }
                ProgressEvent::ApprovalResolved { decision, .. } => push(
                    &mut self.tools,
                    format!(
                        "审批结果：{}",
                        match decision {
                            Some(ApprovalDecision::AllowOnce) => "仅本次允许",
                            Some(ApprovalDecision::AllowSession) => "本次会话允许同类操作",
                            Some(ApprovalDecision::Deny) => "拒绝",
                            None => "已取消",
                        }
                    ),
                ),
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
                    format!("### Han · {} 轮\n\n{}", result.steps, result.text),
                );
            }
            RuntimeEvent::Failed { error } => push(&mut self.messages, format!("错误\n{error}")),
            RuntimeEvent::Cancelled => push(
                &mut self.messages,
                "任务已取消；已完成的操作不会回滚。".into(),
            ),
            RuntimeEvent::Closed => {}
        }
    }

    fn scroll_by(&mut self, up: bool, amount: usize, tools: bool) {
        let (offset, max) = if tools {
            (&mut self.tool_scroll, self.tool_scroll_max)
        } else {
            (&mut self.scroll, self.scroll_max)
        };
        *offset = if up {
            offset.saturating_add(amount).min(max)
        } else {
            offset.saturating_sub(amount)
        };
    }

    fn draw(&mut self, frame: &mut Frame, title: &str, snapshot: &RuntimeSnapshot) {
        if let Some(request) = &snapshot.pending_approval {
            frame.render_widget(ratatui::widgets::Clear, frame.area());
            self.approval.draw(frame, request);
            return;
        }
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(5),
            Constraint::Length(1),
        ])
        .split(frame.area());
        let status = if snapshot.pending_approval.is_some() {
            "等待权限审批"
        } else {
            match snapshot.status {
                RuntimeStatus::Idle => "就绪",
                RuntimeStatus::Running => "执行中",
                RuntimeStatus::Completed => "已完成",
                RuntimeStatus::Failed => "失败",
                RuntimeStatus::Cancelled => "已取消",
                RuntimeStatus::Closed => "已关闭",
            }
        };
        let permission = |allowed| {
            if allowed {
                "已授权"
            } else if snapshot.approvals_enabled {
                "询问"
            } else {
                "禁用"
            }
        };
        frame.render_widget(
            Paragraph::new(format!(
                "{title}  |  {status}  |  写入:{} Shell:{}  |  #{}",
                permission(snapshot.permissions.write),
                permission(snapshot.permissions.shell),
                snapshot.run_id
            ))
            .style(Style::default().fg(Color::Cyan))
            .block(Block::bordered().title(" Han Agent ")),
            areas[0],
        );
        let panels = Layout::horizontal([Constraint::Percentage(70), Constraint::Percentage(30)])
            .split(areas[1]);
        self.tool_column = panels[1].x;
        let width = panels[0].width.saturating_sub(2);
        if self
            .rendered
            .as_ref()
            .is_none_or(|(cached, _)| *cached != width)
        {
            let conversation = self
                .messages
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n\n");
            let text = markdown(&conversation);
            self.rendered = Some((width, wrap_styled(text, usize::from(width))));
            if let Some((old_width, old_length)) = self.anchor.take() {
                if old_width == width && self.scroll > 0 {
                    self.scroll = self.scroll.saturating_add(
                        self.rendered
                            .as_ref()
                            .unwrap()
                            .1
                            .len()
                            .saturating_sub(old_length),
                    );
                }
            }
        }
        let lines = &self.rendered.as_ref().unwrap().1;
        self.scroll_max = lines
            .len()
            .saturating_sub(usize::from(panels[0].height.saturating_sub(2)));
        self.scroll = self.scroll.min(self.scroll_max);
        let label = if self.scroll == 0 {
            " 对话 · 最新 "
        } else {
            " 对话 · 阅读历史，End 返回最新 "
        };
        render_lines(frame, panels[0], label, lines, self.scroll);
        let logs = self.tools.iter().cloned().collect::<Vec<_>>().join("\n");
        let log_lines = wrapped(&logs, usize::from(panels[1].width.saturating_sub(2)));
        self.tool_scroll_max = log_lines
            .len()
            .saturating_sub(usize::from(panels[1].height.saturating_sub(2)));
        self.tool_scroll = self.tool_scroll.min(self.tool_scroll_max);
        render_lines(frame, panels[1], " 执行记录 ", &log_lines, self.tool_scroll);
        let mut input = self.input.clone();
        input.insert(self.cursor, '▏');
        let input: String = input.into_iter().collect();
        let input_width = usize::from(areas[2].width.saturating_sub(2));
        let lines = wrapped(&input, input_width);
        let prefix: String = self.input[..self.cursor].iter().collect();
        let cursor_row = wrapped(&format!("{prefix}▏"), input_width)
            .len()
            .saturating_sub(1);
        let height = usize::from(areas[2].height.saturating_sub(2)).max(1);
        let first = cursor_row.saturating_sub(height - 1);
        let offset = lines.len().saturating_sub(height).saturating_sub(first);
        render_lines(
            frame,
            areas[2],
            " 任务 · Shift+Enter 换行 · Esc 取消 ",
            &lines,
            offset,
        );
        frame.render_widget(
            Paragraph::new(
                "Enter 发送 · Ctrl+Q 退出 · F2 模型 · F3 Key · 滚轮/PgUp/PgDn · End 最新",
            ),
            areas[3],
        );
    }
}

fn wrapped(text: &str, width: usize) -> Vec<Line<'static>> {
    wrap_styled(Text::raw(text), width)
}

// Reuse the library parser/styles, adapting its source-like code framing.
fn markdown(source: &str) -> Text<'_> {
    let mut text = tui_markdown::from_str(source);
    let mut code = false;
    for line in &mut text.lines {
        if let Some(first) = line.spans.first_mut() {
            if let Some(language) = first.content.strip_prefix("```") {
                let label = if code {
                    "└────────────────".to_owned()
                } else {
                    format!(
                        "┌ {}",
                        if language.is_empty() {
                            "code"
                        } else {
                            language
                        }
                    )
                };
                *line = Line::styled(label, Style::default().fg(Color::DarkGray));
                code = !code;
            } else if !code && first.content.trim().chars().all(|c| c == '#') {
                first.content = "".into();
            }
        }
        if code {
            line.style = line.style.bg(Color::Rgb(25, 29, 37));
        }
    }
    text
}

// Wrap the mature Markdown renderer's styled spans without dropping CJK widths or styles.
fn wrap_styled(text: Text<'_>, width: usize) -> Vec<Line<'static>> {
    use ratatui::text::Span;
    let width = width.max(1);
    let mut lines = Vec::new();
    for source in text.lines {
        let mut spans: Vec<Span<'static>> = vec![];
        let mut columns = 0;
        for span in source.spans {
            let style = source.style.patch(span.style);
            for character in span.content.chars() {
                let character = if character.is_control() {
                    ' '
                } else {
                    character
                };
                let size = character.width().unwrap_or(0);
                if columns + size > width && !spans.is_empty() {
                    lines.push(Line::from(std::mem::take(&mut spans)));
                    columns = 0;
                }
                if let Some(last) = spans.last_mut().filter(|s| s.style == style) {
                    last.content.to_mut().push(character);
                } else {
                    spans.push(Span::styled(character.to_string(), style));
                }
                columns += size;
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}

fn render_lines(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    title: &str,
    lines: &[Line<'static>],
    offset: usize,
) {
    let block = Block::default().borders(Borders::ALL).title(title);
    let height = usize::from(block.inner(area).height);
    let start = lines.len().saturating_sub(height).saturating_sub(offset);
    let visible: Vec<_> = lines.iter().skip(start).take(height).cloned().collect();
    frame.render_widget(Paragraph::new(Text::from(visible)).block(block), area);
}

pub(crate) async fn read_terminal_event() -> io::Result<Event> {
    loop {
        if crossterm::event::poll(Duration::ZERO)? {
            return crossterm::event::read();
        }
        tokio::time::sleep(Duration::from_millis(16)).await;
    }
}

#[derive(Clone, Copy)]
pub enum SettingsKind {
    Model,
    Credential,
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste, DisableMouseCapture);
        ratatui::restore();
    }
}

async fn configure<F, Fut>(
    terminal: &mut ratatui::DefaultTerminal,
    runtime: &RuntimeHandle,
    view: &mut View,
    title: &mut String,
    settings: &mut F,
    kind: SettingsKind,
) -> Result<()>
where
    F: FnMut(RuntimeHandle, SettingsKind) -> Fut,
    Fut: Future<Output = Result<Option<String>>>,
{
    if runtime.snapshot().status == RuntimeStatus::Running {
        push(
            &mut view.tools,
            "请先完成或取消当前任务，再切换模型或更新 Key。".into(),
        );
        return Ok(());
    }
    let result = settings(runtime.clone(), kind).await;
    crossterm::terminal::enable_raw_mode()?;
    execute!(
        io::stdout(),
        crossterm::terminal::EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    terminal.clear()?;
    match result {
        Ok(Some(updated)) => *title = updated,
        Ok(None) => {}
        Err(error) => push(&mut view.tools, error.to_string()),
    }
    Ok(())
}

/// Run the terminal frontend and wait for runtime cleanup before restoring the terminal.
pub async fn run(runtime: RuntimeHandle, title: &str) -> Result<()> {
    run_configurable(runtime, title, |_, _| async {
        anyhow::bail!("此宿主未提供设置入口")
    })
    .await
}

pub async fn run_configurable<F, Fut>(
    runtime: RuntimeHandle,
    title: &str,
    mut settings: F,
) -> Result<()>
where
    F: FnMut(RuntimeHandle, SettingsKind) -> Fut,
    Fut: Future<Output = Result<Option<String>>>,
{
    let mut title = title.to_owned();
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "TUI 需要交互终端；脚本请使用 run 或 serve"
    );
    let mut terminal = ratatui::try_init()?;
    terminal.clear()?;
    let _restore = Restore;
    execute!(io::stdout(), EnableBracketedPaste, EnableMouseCapture)?;
    let mut events = runtime.subscribe();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut view = View::default();
    push(
        &mut view.messages,
        if runtime.snapshot().approvals_enabled {
            "输入编码任务开始执行。写文件、执行命令前会在界面中询问权限，无需重启。".into()
        } else {
            "输入编码任务开始执行。权限由宿主预授权配置决定。".into()
        },
    );
    let result: Result<()> = async {
        loop {
            terminal.draw(|frame| view.draw(frame, &title, &runtime.snapshot()))?;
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
                event = read_terminal_event() => {
                    let event = event?;
                    if let Some(request) = runtime.snapshot().pending_approval {
                        view.approval.sync(&request);
                        match event {
                            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                                KeyCode::Char('q') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {runtime.cancel(request.run_id);},
                                KeyCode::Esc => {runtime.approve(request.run_id,request.approval_id,ApprovalDecision::Deny);},
                                KeyCode::Enter => {runtime.approve(request.run_id,request.approval_id,view.approval.decision());},
                                KeyCode::Char('1') => view.approval.select(0),
                                KeyCode::Char('2') => view.approval.select(1),
                                KeyCode::Char('3') => view.approval.select(2),
                                KeyCode::Right | KeyCode::Tab => view.approval.next(),
                                KeyCode::Left | KeyCode::BackTab => view.approval.previous(),
                                KeyCode::PageDown | KeyCode::Down => view.approval.scroll(true,10),
                                KeyCode::PageUp | KeyCode::Up => view.approval.scroll(false,10),
                                _=>{},
                            },
                            Event::Mouse(mouse) => match mouse.kind {
                                MouseEventKind::ScrollDown => view.approval.scroll(true,3),
                                MouseEventKind::ScrollUp => view.approval.scroll(false,3),
                                _=>{},
                            },
                            _=>{},
                        }
                        continue;
                    }
                    match event {
                        Event::Paste(text) => view.insert(&text),
                        Event::Mouse(mouse) => match mouse.kind {
                            MouseEventKind::ScrollUp => view.scroll_by(true,3,mouse.column >= view.tool_column),
                            MouseEventKind::ScrollDown => view.scroll_by(false,3,mouse.column >= view.tool_column),
                            _=>{},
                        },
                        Event::Key(key) if key.kind != KeyEventKind::Release => {
                            let snapshot = runtime.snapshot();
                            match key.code {
                                KeyCode::Char('q') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                    if snapshot.status == RuntimeStatus::Running { runtime.cancel(snapshot.run_id); } else { break; }
                                },
                                KeyCode::F(2) | KeyCode::F(3) => {
                                    let kind=if key.code==KeyCode::F(2){SettingsKind::Model}else{SettingsKind::Credential};
                                    configure(&mut terminal,&runtime,&mut view,&mut title,&mut settings,kind).await?;
                                },
                                KeyCode::Tab => view.tools_focused = !view.tools_focused,
                                KeyCode::Esc => { runtime.cancel(snapshot.run_id); },
                                KeyCode::Enter if key.modifiers.contains(KeyModifiers::SHIFT) => view.insert("\n"),
                                KeyCode::Enter if !view.input.is_empty() => {
                                    let prompt: String = view.input.iter().collect();
                                    match prompt.trim() {
                                        "/model" | "/key" => {
                                            let kind=if prompt.trim()=="/model"{SettingsKind::Model}else{SettingsKind::Credential};
                                            configure(&mut terminal,&runtime,&mut view,&mut title,&mut settings,kind).await?;
                                            view.input.clear();view.cursor=0;
                                        },
                                        "/help" => {
                                            push(&mut view.messages,"### 帮助\n\n- `/model` / F2：切换厂商和模型\n- `/key` / F3：更新并保存 API Key\n- 鼠标滚轮、PgUp/PgDn：滚动对话；Tab 切到执行记录\n- End：返回最新消息\n- 审批弹窗：1/2/3 选择，Enter 确认；Esc 拒绝；Ctrl+C 取消任务\n- Esc：取消当前任务；Ctrl+Q：退出\n- Shift+Enter 或粘贴：多行输入".into());
                                            view.rendered=None;view.scroll=0;view.input.clear();view.cursor=0;
                                        },
                                        _ => match runtime.submit(prompt) {
                                            Ok(_) => { view.input.clear(); view.cursor = 0;view.scroll=0; },
                                            Err(error) => push(&mut view.tools,error.to_string()),
                                        },
                                    }
                                },
                                KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => view.insert(&c.to_string()),
                                KeyCode::Left => view.cursor = view.cursor.saturating_sub(1),
                                KeyCode::Right => view.cursor = (view.cursor + 1).min(view.input.len()),
                                KeyCode::Home => view.cursor = 0,
                                KeyCode::End => {view.cursor = view.input.len();view.scroll=0;view.tool_scroll=0;},
                                KeyCode::Backspace if view.cursor > 0 => { view.cursor -= 1; view.input.remove(view.cursor); },
                                KeyCode::Delete if view.cursor < view.input.len() => { view.input.remove(view.cursor); },
                                KeyCode::PageUp => view.scroll_by(true,10,view.tools_focused),
                                KeyCode::PageDown => view.scroll_by(false,10,view.tools_focused),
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

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn markdown_keeps_styles_and_code_but_removes_fence_markers() {
        use ratatui::style::Modifier;
        let text = markdown(
            "# Heading\n\n**bold** and `inline`\n\n- item\n\n```html\n<section>Hello</section>\n```\n",
        );
        let lines = wrap_styled(text, 80);
        let visible = lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect::<String>();
        assert!(visible.contains("Heading") && visible.contains("<section>Hello</section>"));
        assert!(!visible.contains("```"));
        assert!(!visible.contains("**bold**"));
        assert!(
            lines.iter().flat_map(|l| l.spans.iter()).any(
                |s| s.content.contains("bold") && s.style.add_modifier.contains(Modifier::BOLD)
            )
        );
    }

    #[test]
    fn scrolling_is_bounded_and_preserves_reading_position_on_new_answer() {
        let mut view = View::default();
        let content = (0..70)
            .map(|i| format!("line-{i:03}\n"))
            .collect::<String>();
        push(&mut view.messages, content);
        let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
        terminal
            .draw(|f| view.draw(f, "fixture", &RuntimeSnapshot::default()))
            .unwrap();
        let bottom = buffer_text(&terminal);
        assert!(bottom.contains("line-069"));
        view.scroll_by(true, 20, false);
        terminal
            .draw(|f| view.draw(f, "fixture", &RuntimeSnapshot::default()))
            .unwrap();
        let before = buffer_text(&terminal);
        assert!(!before.contains("line-069"));
        let offset = view.scroll;
        view.event(EventEnvelope {
            sequence: 1,
            run_id: 1,
            event: RuntimeEvent::Completed {
                result: RunResult {
                    text: "new answer".into(),
                    steps: 1,
                    usage: vec![],
                },
            },
        });
        terminal
            .draw(|f| view.draw(f, "fixture", &RuntimeSnapshot::default()))
            .unwrap();
        assert!(view.scroll > offset);
        // The body remains at the same old lines while the footer/status can change.
        let after = buffer_text(&terminal);
        for i in 40..45 {
            if before.contains(&format!("line-{i:03}")) {
                assert!(after.contains(&format!("line-{i:03}")));
            }
        }
        view.scroll_by(true, usize::MAX, false);
        assert_eq!(view.scroll, view.scroll_max);
        view.scroll_by(false, usize::MAX, false);
        assert_eq!(view.scroll, 0);
        terminal
            .draw(|f| view.draw(f, "fixture", &RuntimeSnapshot::default()))
            .unwrap();
        assert!(buffer_text(&terminal).contains("new answer"));
    }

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
