use super::*;
use ratatui::widgets::{List, ListState};

fn age(time: std::time::SystemTime) -> String {
    let secs = time.elapsed().unwrap_or_default().as_secs();
    match secs {
        0..=59 => "刚刚".into(),
        60..=3599 => format!("{} 分钟前", secs / 60),
        3600..=86399 => format!("{} 小时前", secs / 3600),
        _ => format!("{} 天前", secs / 86400),
    }
}

pub(super) async fn pick(
    terminal: &mut ratatui::DefaultTerminal,
    runtime: &RuntimeHandle,
) -> Result<bool> {
    let handle = runtime.clone();
    let rows = tokio::task::spawn_blocking(move || handle.recent_sessions()).await??;
    ensure!(!rows.is_empty(), "当前项目暂无其他可恢复的会话。");
    let labels: Vec<_> = rows
        .iter()
        .map(|row| {
            format!("{} · {} · {}", age(row.modified), row.model, row.title)
                .chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
        })
        .collect();
    let mut state = ListState::default();
    let mut index = 0;
    loop {
        state.select(Some(index));
        terminal.draw(|frame| {
            let list = List::new(labels.clone())
                .highlight_symbol("▶ ")
                .highlight_style(Style::default().fg(Color::Cyan))
                .block(Block::bordered().title(format!(
                    " 恢复会话 · {}/{} · ↑↓ 选择 · Enter 恢复 · Esc 取消 ",
                    index + 1,
                    rows.len()
                )));
            frame.render_stateful_widget(list, frame.area(), &mut state);
        })?;
        if let Event::Key(key) = read_terminal_event().await? {
            if key.kind == KeyEventKind::Release {
                continue;
            }
            match key.code {
                KeyCode::Up => index = index.saturating_sub(1),
                KeyCode::Down => index = (index + 1).min(rows.len() - 1),
                KeyCode::PageUp => index = index.saturating_sub(10),
                KeyCode::PageDown => index = (index + 10).min(rows.len() - 1),
                KeyCode::Enter => {
                    runtime.resume_session(&rows[index].path)?;
                    return Ok(true);
                }
                KeyCode::Esc => return Ok(false),
                KeyCode::Char('q' | 'c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(false);
                }
                _ => {}
            }
        }
    }
}
