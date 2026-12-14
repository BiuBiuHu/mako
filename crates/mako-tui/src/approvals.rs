//! Approval review is a frontend only; the runtime owns permissions and execution.
use mako_runtime::{ApprovalDecision, ApprovalRequest};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::{Block, Clear, Paragraph},
};

#[derive(Default)]
pub(crate) struct ApprovalView {
    id: Option<u64>,
    choice: usize,
    offset: usize,
    max: usize,
    cached: Option<(u16, Vec<Line<'static>>)>,
    blocked: bool,
}
impl ApprovalView {
    pub fn sync(&mut self, request: &ApprovalRequest) {
        if self.id != Some(request.approval_id) {
            self.id = Some(request.approval_id);
            // Default to a one-time allow: the full arguments are on screen and Enter
            // is a deliberate keypress. Session-wide grants still need an explicit choice.
            self.choice = 0;
            self.offset = 0;
            self.cached = None;
        }
    }
    pub fn select(&mut self, choice: usize) {
        self.choice = choice.min(2);
    }
    pub fn next(&mut self) {
        self.choice = (self.choice + 1) % 3;
    }
    pub fn previous(&mut self) {
        self.choice = (self.choice + 2) % 3;
    }
    pub fn decision(&self) -> ApprovalDecision {
        if self.blocked {
            return ApprovalDecision::Deny;
        }
        [
            ApprovalDecision::AllowOnce,
            ApprovalDecision::AllowSession,
            ApprovalDecision::Deny,
        ][self.choice]
    }
    pub fn scroll(&mut self, down: bool, amount: usize) {
        self.offset = if down {
            self.offset.saturating_add(amount).min(self.max)
        } else {
            self.offset.saturating_sub(amount)
        };
    }
    /// `teammate`: the actor is an agent-team member rather than a project subagent.
    pub fn draw(&mut self, frame: &mut Frame, request: &ApprovalRequest, teammate: bool) {
        self.sync(request);
        let full = frame.area();
        let area = Rect::new(
            full.x + full.width / 30,
            full.y + full.height / 20,
            full.width.saturating_sub(full.width / 15),
            full.height.saturating_sub(full.height / 10),
        );
        frame.render_widget(Clear, area);
        let block = Block::bordered()
            .title(" 权限审批 · 操作尚未执行 ")
            .border_style(Style::default().fg(Color::Yellow));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.blocked = full.width < 60 || full.height < 18;
        if self.blocked {
            frame.render_widget(Paragraph::new("终端过小，请放大至至少 60×18。\n当前只能拒绝或取消，不能允许操作。\nEnter / Esc 拒绝 · Ctrl+C 取消 · Ctrl+Q 退出").wrap(ratatui::widgets::Wrap{trim:false}),inner);
            return;
        }
        let vertical_choices = inner.width < 100;
        let areas = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(if vertical_choices { 5 } else { 3 }),
            Constraint::Length(2),
        ])
        .split(inner);
        let capability = match request.permission {
            mako_sdk::PermissionKind::Write => "工作区文件写入（创建、替换、编辑）",
            mako_sdk::PermissionKind::Shell => "Shell 命令（当前用户完整权限，非工作区沙箱）",
            mako_sdk::PermissionKind::Mcp => {
                "MCP 外部工具（由你配置的 MCP 服务器执行，可能作用于工作区以外）"
            }
            mako_sdk::PermissionKind::Web => {
                "联网（URL 或搜索词会发送给外部网站/搜索服务，返回内容不可信）"
            }
        };
        let actor = request
            .actor
            .as_ref()
            .map(|a| format!(" · {} {a}", if teammate { "队友" } else { "子代理" }))
            .unwrap_or_default();
        frame.render_widget(Paragraph::new(format!("工具：{}{actor}  ·  任务 #{} / 审批 #{}\n权限：{}\n以下为完整执行信息，可滚动查看：",request.tool_name,request.run_id,request.approval_id,capability)),areas[0]);
        if self
            .cached
            .as_ref()
            .is_none_or(|(width, _)| *width != areas[1].width)
        {
            let text = format!(
                "工作区：{}\n权限：{capability}\n会话允许：本次对话后续同类操作免询问，切换会话或重启后失效。\n\n{}",
                request.workspace.display(),
                review_arguments(&request.arguments, request.previous_content.as_deref())
            );
            self.cached = Some((
                areas[1].width,
                super::wrapped(&text, usize::from(areas[1].width)),
            ));
        }
        let lines = &self.cached.as_ref().unwrap().1;
        let height = usize::from(areas[1].height);
        self.max = lines.len().saturating_sub(height);
        self.offset = self.offset.min(self.max);
        frame.render_widget(
            Paragraph::new(Text::from(
                lines
                    .iter()
                    .skip(self.offset)
                    .take(height)
                    .cloned()
                    .collect::<Vec<_>>(),
            )),
            areas[1],
        );
        let labels = ["1 仅本次允许", "2 本次会话允许同类操作", "3 拒绝"];
        let choices = labels
            .iter()
            .enumerate()
            .map(|(i, label)| {
                Span::styled(
                    format!(" {}{} ", if self.choice == i { "▶ " } else { "" }, label),
                    if self.choice == i {
                        Style::default().fg(Color::Black).bg(Color::Yellow)
                    } else {
                        Style::default()
                    },
                )
            })
            .collect::<Vec<_>>();
        let choices = if vertical_choices {
            Text::from(choices.into_iter().map(Line::from).collect::<Vec<_>>())
        } else {
            Text::from(Line::from(choices))
        };
        frame.render_widget(Paragraph::new(choices).block(Block::bordered()), areas[2]);
        frame.render_widget(Paragraph::new(format!("1/2/3 或 ←/→ 选择，Enter 确认 · Esc 拒绝 · Ctrl+C 取消任务\nPgUp/PgDn/滚轮查看全部参数 · 行 {}/{} · Ctrl+Q 退出",self.offset+1,lines.len())),areas[3]);
    }
}

fn review_arguments(arguments: &str, previous: Option<&str>) -> String {
    // JSON strings are expanded for review, while control bytes remain visible.
    // Never interpret Markdown/ANSI supplied by the model as trusted UI markup.
    fn visible(text: &str) -> String {
        text.chars()
            .flat_map(|c| {
                if c.is_control() && c != '\n' {
                    c.escape_default().collect::<Vec<_>>()
                } else {
                    vec![c]
                }
            })
            .collect()
    }
    if let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(arguments) {
        let mut fields: Vec<_> = fields.iter().collect();
        fields.sort_by_key(|(key, _)| match key.as_str() {
            "path" | "url" | "query" => 0,
            "command" => 1,
            "timeout_secs" => 2,
            "old_text" => 3,
            "new_text" => 4,
            "content" => 5,
            _ => 6,
        });
        let field = |name: &str| {
            fields
                .iter()
                .find(|(key, _)| key.as_str() == name)
                .and_then(|(_, v)| v.as_str())
        };
        let pair = if let Some(content) = field("content") {
            (previous, Some(content))
        } else {
            (field("old_text"), field("new_text"))
        };
        let diff = match pair {
            (Some(old), Some(new)) => format!(
                "编辑差异（- 删除 / + 新增）：\n{}\n实际完整参数：\n",
                similar::TextDiff::configure()
                    .deadline(std::time::Instant::now() + std::time::Duration::from_millis(100))
                    .diff_lines(&visible(old), &visible(new))
                    .unified_diff()
                    .context_radius(3)
                    .header("before", "after")
            ),
            _ => String::new(),
        };
        diff + &fields
            .into_iter()
            .map(|(key, value)| {
                format!(
                    "{}:\n{}",
                    visible(key),
                    visible(
                        value
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| value.to_string())
                            .as_str()
                    )
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    } else {
        visible(arguments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_keeps_all_content_and_controls_visible() {
        let text = review_arguments(
            r#"{"path":"index.html","content":"<h1>hi</h1>\n\u001b[31mLAST"}"#,
            None,
        );
        assert!(text.contains("<h1>hi</h1>\n\\u{1b}[31mLAST"));
        assert!(!text.contains('\u{1b}'));
    }
    #[test]
    fn new_requests_default_to_allow_once_and_never_to_a_session_grant() {
        let mut view = ApprovalView::default();
        let mut request = ApprovalRequest {
            approval_id: 1,
            run_id: 1,
            call_id: "a".into(),
            actor: None,
            previous_content: None,
            workspace: "/fixture".into(),
            tool_name: "write_file".into(),
            permission: mako_sdk::PermissionKind::Write,
            arguments: "{}".into(),
        };
        view.sync(&request);
        assert_eq!(view.decision(), ApprovalDecision::AllowOnce);
        view.select(2);
        view.sync(&request);
        assert_eq!(view.decision(), ApprovalDecision::Deny);
        // A new request resets the choice; it never inherits a previous selection.
        view.select(1);
        request.approval_id = 2;
        view.sync(&request);
        assert_eq!(view.decision(), ApprovalDecision::AllowOnce);
    }
}

#[cfg(test)]
mod rendering_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    #[test]
    fn full_details_scroll_and_small_screens_cannot_grant_unreviewable_operations() {
        let request=ApprovalRequest {approval_id:1,run_id:1,call_id:"a".into(),actor:None,previous_content:None, workspace:"/fixture".into(),tool_name:"write_file".into(),permission:mako_sdk::PermissionKind::Write,arguments:serde_json::json!({"path":"index.html","content":format!("{}\nEND_OF_FULL_CONTENT", "line\n".repeat(100))}).to_string()};
        let mut view = ApprovalView::default();
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal.draw(|f| view.draw(f, &request, false)).unwrap();
        assert_eq!(view.decision(), ApprovalDecision::AllowOnce);
        view.scroll(true, usize::MAX);
        terminal.draw(|f| view.draw(f, &request, false)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(rendered.contains("END_OF_FULL_CONTENT"));
        view.select(0);
        assert_eq!(view.decision(), ApprovalDecision::AllowOnce);
        for (width, height) in [(60, 18), (80, 24), (20, 8), (2, 2)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| view.draw(f, &request, false)).unwrap();
            if width < 60 {
                assert_eq!(view.decision(), ApprovalDecision::Deny);
            } else {
                assert_eq!(view.decision(), ApprovalDecision::AllowOnce);
            }
        }
    }
}
