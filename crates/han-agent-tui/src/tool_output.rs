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
    } else if !ok {
        value["error"].as_str().unwrap_or("操作失败").into()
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
            han_agent_sdk::tools::truncate(&body, 96_000)
        ),
    )
}
#[cfg(test)]
mod tests {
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
