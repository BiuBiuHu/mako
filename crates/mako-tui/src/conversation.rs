//! Conversation entries. Tool calls are structured so they can be folded to one
//! line and expanded on demand (Ctrl+O). Design and rationale:
//! docs/collapsible-tools/04-engineering/technical-design.md
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

/// Lines of tool output shown inline when expanded; F5 still shows everything.
pub(crate) const EXPANDED_LINES: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolStatus {
    Running,
    Ok,
    Failed,
}

#[derive(Clone, Debug)]
pub(crate) struct ToolEntry {
    pub call_id: String,
    pub name: String,
    /// One-line summary of the arguments: command, pattern or path.
    pub target: String,
    /// Full shell command, shown when expanded (it can span lines).
    pub command: Option<String>,
    pub status: ToolStatus,
    /// Short outcome on the folded line, e.g. "退出码 101" or the error.
    pub outcome: String,
    /// Markdown body from `tool_output::result_text`.
    pub output: String,
}

#[derive(Clone, Debug)]
pub(crate) enum Entry {
    /// Markdown text: user and assistant messages, notices.
    Text(String),
    Tool(ToolEntry),
    /// Reasoning of one model step, folded after it ends: the kept text and
    /// how many characters before it were dropped (see [`THINKING_KEEP_CHARS`]).
    Thinking(String, usize),
}

impl From<String> for Entry {
    fn from(text: String) -> Self {
        Entry::Text(text)
    }
}

impl Entry {
    /// Text search used by tests.
    #[cfg(test)]
    pub fn contains(&self, needle: &str) -> bool {
        match self {
            Entry::Text(text) => text.contains(needle),
            Entry::Thinking(text, _) => text.contains(needle),
            Entry::Tool(tool) => {
                tool.name.contains(needle)
                    || tool.target.contains(needle)
                    || tool.output.contains(needle)
            }
        }
    }
}

/// First line, at most `max` characters, for the folded summary.
fn short(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max || text.lines().nth(1).is_some() {
        out.push('…');
    }
    out
}

impl ToolEntry {
    pub fn started(call_id: String, name: String, arguments: &str) -> Self {
        let args: serde_json::Value = serde_json::from_str(arguments).unwrap_or_default();
        let command = args["command"].as_str().map(str::to_owned);
        let target = command
            .as_deref()
            .or_else(|| args["pattern"].as_str())
            .or_else(|| args["path"].as_str())
            .or_else(|| args["url"].as_str())
            .or_else(|| args["query"].as_str())
            .or_else(|| {
                args["code"]
                    .as_str()
                    .and_then(|code| code.lines().map(str::trim).find(|l| !l.is_empty()))
            })
            .map(|text| short(text, 80))
            .unwrap_or_default();
        Self {
            call_id,
            name,
            target,
            command,
            status: ToolStatus::Running,
            outcome: String::new(),
            output: String::new(),
        }
    }

    pub fn finish(&mut self, ok: bool, result: &serde_json::Value, output: String) {
        self.status = if ok {
            ToolStatus::Ok
        } else {
            ToolStatus::Failed
        };
        self.outcome = if result["denied"] == true {
            "已拒绝".into()
        } else if result["cancelled"] == true {
            "已取消".into()
        } else if let Some(code) = result["result"]["exit_code"].as_i64() {
            let timed_out = result["result"]["timed_out"] == true;
            if code == 0 && !timed_out {
                String::new()
            } else {
                format!("退出码 {code}{}", if timed_out { " · 超时" } else { "" })
            }
        } else if !ok {
            short(result["error"].as_str().unwrap_or("失败"), 60)
        } else {
            String::new()
        };
        self.output = output;
    }

    /// The folded line: `▸ ✓ run_command · cargo test · 退出码 101`.
    pub fn header(&self, expanded: bool) -> Line<'static> {
        let (mark, color) = match self.status {
            ToolStatus::Running => ("…", Color::Cyan),
            ToolStatus::Ok => ("✓", Color::Green),
            ToolStatus::Failed => ("✗", Color::Red),
        };
        let quiet = Style::default().fg(Color::DarkGray);
        // Tools called from a Code Mode script sit under their execute_code row.
        let indent = if self.call_id.contains(mako_runtime::CODE_CALL_MARK) {
            "  ↳ "
        } else {
            ""
        };
        let mut spans = vec![
            Span::styled(indent, quiet),
            Span::styled(if expanded { "▾ " } else { "▸ " }, quiet),
            Span::styled(format!("{mark} "), Style::default().fg(color)),
            Span::styled(
                self.name.clone(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ];
        if !self.target.is_empty() {
            spans.push(Span::styled(" · ", quiet));
            spans.push(Span::raw(self.target.clone()));
        }
        if !self.outcome.is_empty() {
            spans.push(Span::styled(" · ", quiet));
            spans.push(Span::styled(
                self.outcome.clone(),
                Style::default().fg(color),
            ));
        }
        Line::from(spans)
    }

    /// Markdown shown under the header when expanded.
    pub fn body(&self) -> String {
        let mut body = String::new();
        if let Some(command) = self.command.as_deref().filter(|c| c.contains('\n')) {
            body.push_str(&format!("```sh\n{command}\n```\n\n"));
        }
        if self.status == ToolStatus::Running {
            body.push_str("执行中…");
            return body;
        }
        // The output starts with its own "#### name · status" heading; the header
        // line already says that.
        let output = self
            .output
            .split_once('\n')
            .filter(|(first, _)| first.starts_with("#### "))
            .map_or(self.output.as_str(), |(_, rest)| rest.trim_start());
        let lines: Vec<&str> = output.lines().collect();
        body.push_str(&lines[..lines.len().min(EXPANDED_LINES)].join("\n"));
        if lines.len() > EXPANDED_LINES {
            // Close a fence cut in the middle so it cannot swallow later entries.
            let fences = lines[..EXPANDED_LINES]
                .iter()
                .filter(|l| l.trim_start().starts_with("```"))
                .count();
            if fences % 2 == 1 {
                body.push_str("\n```");
            }
            body.push_str(&format!(
                "\n\n[还有 {} 行 · F5 查看完整工具结果]",
                lines.len() - EXPANDED_LINES
            ));
        }
        body
    }
}

/// Live reasoning keeps only its tail on screen so the answer area stays usable:
/// this many *visual* (already wrapped) lines, so the block keeps one height
/// while it streams. See docs/stream-resilience.
pub(crate) const LIVE_THINKING_LINES: usize = 6;

/// Reasoning kept in memory per model step. Beyond this the oldest text is
/// dropped (and counted), so the live tail keeps moving instead of freezing.
pub(crate) const THINKING_KEEP_CHARS: usize = 64_000;

fn char_count_label(count: usize) -> String {
    if count >= 1000 {
        format!("{:.1}k 字", count as f64 / 1000.0)
    } else {
        format!("{count} 字")
    }
}

/// `▸ 思考 · 1.2k 字` (folded) or the reasoning in quiet text (expanded / live),
/// wrapped to `width` columns. `dropped` characters before `text` were not kept.
pub(crate) fn thinking_lines(
    text: &str,
    dropped: usize,
    expanded: bool,
    live: bool,
    width: usize,
) -> Vec<Line<'static>> {
    let quiet = Style::default().fg(Color::DarkGray);
    let size = char_count_label(dropped + text.chars().count());
    let capped = if dropped > 0 {
        format!(
            " · 思考预览已达上限，只显示最近 {}k 字",
            THINKING_KEEP_CHARS / 1000
        )
    } else {
        String::new()
    };
    let title = if live {
        format!("◌ 思考中 · {size}{capped}")
    } else {
        format!("{} 思考 · {size}{capped}", if expanded { "▾" } else { "▸" })
    };
    let mut lines = super::wrap_styled(
        ratatui::text::Text::from(Line::styled(title, quiet.add_modifier(Modifier::ITALIC))),
        width,
    );
    if !(expanded || live) {
        return lines;
    }
    let wrap = |line: &str| {
        super::wrap_styled(
            ratatui::text::Text::from(Line::styled(format!("  {line}"), quiet)),
            width,
        )
    };
    let raw = text.lines().filter(|l| !l.trim().is_empty());
    if live && !expanded {
        // Wrap first, then take the tail: a long line must count as the rows
        // it occupies, or the block's height jumps as long lines scroll out.
        let mut tail: Vec<Line<'static>> = Vec::new();
        for line in raw.rev() {
            let mut rows = wrap(line);
            rows.append(&mut tail);
            tail = rows;
            if tail.len() >= LIVE_THINKING_LINES {
                break;
            }
        }
        let skip = tail.len().saturating_sub(LIVE_THINKING_LINES);
        lines.extend(tail.into_iter().skip(skip));
    } else {
        if dropped > 0 {
            lines.extend(wrap(&format!("…前 {}未保留…", char_count_label(dropped))));
        }
        for line in raw {
            lines.extend(wrap(line));
        }
    }
    lines
}

/// Minimal base64 for OSC 52 clipboard writes.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// OSC 52: ask the terminal to put `text` on the system clipboard. Works over
/// SSH; terminals without support (e.g. macOS Terminal.app) ignore it.
pub(crate) fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
            ("中文", "5Lit5paH"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected, "{input}");
        }
        assert_eq!(osc52("foo"), "\x1b]52;c;Zm9v\x07");
    }

    #[test]
    fn folded_line_summarises_target_and_outcome() {
        let mut tool = ToolEntry::started(
            "a".into(),
            "run_command".into(),
            r#"{"command":"cargo test\ncargo clippy"}"#,
        );
        assert_eq!(tool.target, "cargo test…");
        let result = json!({"ok":true,"result":{"exit_code":101,"stdout":"boom"}});
        tool.finish(
            false,
            &result,
            "#### run_command · 失败\n\n退出码：101".into(),
        );
        let header: String = tool
            .header(false)
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(header, "▸ ✗ run_command · cargo test… · 退出码 101");
        let body = tool.body();
        assert!(body.contains("cargo clippy") && body.contains("退出码：101"));
        assert!(!body.contains("####"));
    }

    #[test]
    fn thinking_folds_to_one_line_and_live_view_shows_only_the_tail() {
        let text = (0..20)
            .map(|i| format!("step {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(thinking_lines(&text, 0, false, false, 80).len(), 1);
        let live = thinking_lines(&text, 0, false, true, 80);
        assert_eq!(live.len(), 1 + LIVE_THINKING_LINES);
        assert!(live.last().unwrap().spans[0].content.contains("step 19"));
        assert_eq!(thinking_lines(&text, 0, true, false, 80).len(), 21);
    }

    fn plain(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    /// M-02: the live block keeps one height however long the newest lines
    /// are, because the tail is taken after wrapping (CJK and ASCII).
    #[test]
    fn live_thinking_height_is_stable_with_long_wrapped_lines() {
        let mut text = String::new();
        let mut heights = std::collections::BTreeSet::new();
        for i in 0..40 {
            if i % 3 == 0 {
                text.push_str(&format!(
                    "长行{i} {}\n",
                    "中文与 English 混排的推理内容".repeat(6)
                ));
            } else {
                text.push_str(&format!("short {i}\n"));
            }
            for width in [24, 80] {
                let live = thinking_lines(&text, 0, false, true, width);
                if i >= 6 {
                    heights.insert((width, live.len()));
                }
                // Every row fits the width: nothing is wrapped again later.
                for row in plain(&live) {
                    assert!(
                        unicode_width::UnicodeWidthStr::width(row.as_str()) <= width,
                        "{row}"
                    );
                }
            }
        }
        // One height per width: the title (may wrap at 24 columns) + 6 rows.
        assert_eq!(heights.iter().filter(|(w, _)| *w == 80).count(), 1);
        assert_eq!(heights.iter().filter(|(w, _)| *w == 24).count(), 1);
        assert!(heights.contains(&(80, 1 + LIVE_THINKING_LINES)));
    }

    /// M-03: past the keep limit the title says so and counts everything.
    #[test]
    fn capped_thinking_says_so_and_counts_dropped_text() {
        let live = plain(&thinking_lines("最新的推理", 70_000, false, true, 200));
        assert!(
            live[0].contains("70.0k 字") && live[0].contains("思考预览已达上限"),
            "{live:?}"
        );
        assert!(live.last().unwrap().contains("最新的推理"));
        let expanded = plain(&thinking_lines("最新的推理", 70_000, true, false, 200));
        assert!(expanded[1].contains("前 70.0k 字未保留"), "{expanded:?}");
    }

    #[test]
    fn long_output_is_cut_with_a_closed_fence() {
        let mut tool = ToolEntry::started("a".into(), "read_file".into(), r#"{"path":"a.rs"}"#);
        let output = format!(
            "#### read_file · 成功\n\n```text\n{}\n```",
            (0..100)
                .map(|i| format!("L{i}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        tool.finish(true, &json!({"ok":true}), output);
        let body = tool.body();
        assert!(body.contains("L0") && !body.contains("L99"));
        assert!(body.contains("F5 查看完整"));
        assert_eq!(body.matches("```").count() % 2, 0);
    }
}
