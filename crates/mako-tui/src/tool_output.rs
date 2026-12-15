use serde_json::Value;

pub(crate) fn result_text(name: &str, value: &Value) -> (bool, String) {
    let result = &value["result"];
    let ok = value["ok"] == true
        && if name == "run_command" {
            result["timed_out"] != true && result["exit_code"].as_i64() == Some(0)
        } else {
            true
        };
    let status = if value["denied"] == true {
        "已拒绝"
    } else if value["cancelled"] == true {
        "已取消"
    } else if ok {
        "成功"
    } else {
        "失败"
    };
    let body = if name == "run_command" && value["ok"] == true {
        format!(
            "退出码：{}{}\n\n```text\n{}{}{}\n```",
            result["exit_code"],
            if result["timed_out"] == true {
                " · 超时"
            } else {
                ""
            },
            result["stdout"].as_str().unwrap_or(""),
            result["stderr"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| format!("\n[stderr]\n{s}"))
                .unwrap_or_default(),
            result["error"].as_str().unwrap_or("")
        )
    } else if name == "execute_code" {
        code_text(value)
    } else if !ok {
        value["error"].as_str().unwrap_or("操作失败").into()
    } else if matches!(name, "grep" | "glob") {
        finder_text(result)
    } else if name == "web_search" {
        search_text(result)
    } else if name == "web_fetch" {
        fetch_text(result)
    } else if let Some(content) = result["text"]
        .as_str()
        .or_else(|| result["content"].as_str())
    {
        format!(
            "```text\n{content}\n```{}",
            if result["truncated"] == true {
                format!("\n[文件结果已截取；文件总行数：{}]", result["total_lines"])
            } else {
                String::new()
            }
        )
    } else {
        format!(
            "```json\n{}\n```",
            serde_json::to_string_pretty(result).unwrap_or_default()
        )
    };
    (
        ok,
        format!(
            "#### {name} · {status}\n\n{}",
            mako_sdk::tools::truncate(&body, 96_000)
        ),
    )
}
/// Numbered results with their links, the way a search page reads.
fn search_text(result: &Value) -> String {
    let hits = result["results"].as_array().cloned().unwrap_or_default();
    let mut text = format!(
        "{} · “{}” · {} 条结果",
        result["provider"].as_str().unwrap_or("search"),
        result["query"].as_str().unwrap_or(""),
        hits.len()
    );
    for (i, hit) in hits.iter().enumerate() {
        text.push_str(&format!(
            "\n\n{}. **{}**{}\n   {}\n   {}",
            i + 1,
            hit["title"].as_str().unwrap_or(""),
            hit["published"]
                .as_str()
                .map(|p| format!(" · {p}"))
                .unwrap_or_default(),
            hit["url"].as_str().unwrap_or(""),
            hit["snippet"].as_str().unwrap_or("")
        ));
    }
    text
}

/// Page header, then the Markdown as plain text (it is untrusted, not rendered).
fn fetch_text(result: &Value) -> String {
    let mut text = format!(
        "{}{}\n{} · 第 {}–{} 字 / 共 {} 字{}",
        result["title"]
            .as_str()
            .map(|t| format!("**{t}**\n"))
            .unwrap_or_default(),
        result["url"].as_str().unwrap_or(""),
        result["content_type"].as_str().unwrap_or(""),
        result["start_char"].as_u64().unwrap_or(0),
        result["next_start_char"]
            .as_u64()
            .or_else(|| result["total_chars"].as_u64())
            .unwrap_or(0),
        result["total_chars"].as_u64().unwrap_or(0),
        if result["cached"] == true {
            " · 缓存"
        } else {
            ""
        }
    );
    text.push_str(&format!(
        "\n\n```text\n{}\n```",
        result["content"].as_str().unwrap_or("")
    ));
    if let Some(note) = result["note"].as_str() {
        text.push_str(&format!("\n{note}"));
    }
    text
}

/// Code Mode: tool calls made, logs, then the returned value or the error.
fn code_text(value: &Value) -> String {
    let result = if value["ok"] == true {
        &value["result"]
    } else {
        value
    };
    let calls = result["calls"].as_array().map_or(0, Vec::len);
    let mut text = format!("脚本调用工具 {calls} 次");
    if let Some(logs) = result["logs"].as_str().filter(|s| !s.is_empty()) {
        text.push_str(&format!("\n\n```text\n{logs}\n```"));
    }
    if value["ok"] == true {
        text.push_str(&format!(
            "\n\n返回值：\n```json\n{}\n```",
            serde_json::to_string_pretty(&result["value"]).unwrap_or_default()
        ));
    } else {
        text.push_str(&format!(
            "\n\n{}",
            value["error"].as_str().unwrap_or("脚本执行失败")
        ));
    }
    text
}

/// `path:line: text` for matches, one path per line for file lists.
fn finder_text(result: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(matches) = result["matches"].as_array() {
        for m in matches {
            let separator = if m["match"] == false { '-' } else { ':' };
            lines.push(format!(
                "{}{separator}{}{separator} {}",
                m["path"].as_str().unwrap_or(""),
                m["line"],
                m["text"].as_str().unwrap_or("")
            ));
        }
    } else if let Some(counts) = result["counts"].as_array() {
        for c in counts {
            lines.push(format!(
                "{}: {}",
                c["path"].as_str().unwrap_or(""),
                c["count"]
            ));
        }
    } else if let Some(files) = result["files"].as_array() {
        lines.extend(files.iter().filter_map(|f| f.as_str().map(str::to_owned)));
    }
    let mut text = if lines.is_empty() {
        "没有匹配".to_owned()
    } else {
        format!("```text\n{}\n```", lines.join("\n"))
    };
    if result["truncated"] == true {
        text.push_str("\n[结果已达上限，已截断]");
    }
    if result["skipped"].as_u64().is_some_and(|n| n > 0) {
        text.push_str(&format!("\n[跳过 {} 个无法读取的条目]", result["skipped"]));
    }
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn finder_results_are_compact() {
        let (ok, text) = super::result_text(
            "grep",
            &serde_json::json!({"ok":true,"result":{"matches":[
                {"path":"a.rs","line":1,"text":"ctx","match":false},
                {"path":"a.rs","line":2,"text":"hit","match":true}],"truncated":true,"skipped":0}}),
        );
        assert!(ok);
        assert!(text.contains("a.rs-1- ctx") && text.contains("a.rs:2: hit"));
        assert!(text.contains("截断"));
        let (_, text) = super::result_text(
            "glob",
            &serde_json::json!({"ok":true,"result":{"files":[],"truncated":false,"skipped":2}}),
        );
        assert!(text.contains("没有匹配") && text.contains("跳过 2"));
    }
    use super::*;
    #[test]
    fn command_exit_and_timeout_are_failures_with_output() {
        let (ok, text) = result_text(
            "run_command",
            &serde_json::json!({"ok":true,"result":{"exit_code":7,"stdout":"output","stderr":"error"}}),
        );
        assert!(!ok);
        assert!(text.contains("失败") && text.contains('7') && text.contains("error"));
        assert!(
            !result_text(
                "run_command",
                &serde_json::json!({"ok":true,"result":{"timed_out":true}})
            )
            .0
        );
    }
}
