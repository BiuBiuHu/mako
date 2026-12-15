//! Todo list and plan mode. Design and rationale:
//! docs/todos-plan-mode/04-engineering/technical-design.md
use super::*;
use crate::session::{Todo, TodoStatus};

const MAX_TODOS: usize = 50;
const MAX_TODO_CHARS: usize = 200;

pub(crate) const TODO_TOOL: &str = "update_todos";
pub(crate) const PLAN_TOOL: &str = "present_plan";

const TODO_GUIDANCE: &str = "\nTask list: for work with 3 or more steps, call update_todos with the full list (pending / in_progress / completed), keep exactly one item in_progress while working, and mark items completed as soon as they are done. Skip it for trivial requests.";

const PLAN_GUIDANCE: &str = "\nPLAN MODE IS ACTIVE. You may only read and search the workspace; file writes, commands and subagents are unavailable and will be refused. Investigate enough to be confident, then call present_plan once with a concise, step-by-step implementation plan in the user's language (files to change, approach, risks, how to verify). Do not start implementing.";

/// What a mode command asks the runtime to do next.
pub(crate) enum ModeCommand {
    /// Answer locally; do not call the model.
    Reply(String),
    /// Run this prompt as the user turn.
    Run(String),
}

impl Agent {
    pub fn plan_mode(&self) -> bool {
        self.plan_mode
    }

    fn set_plan_mode(&mut self, enabled: bool, emit: &(dyn Fn(ProgressEvent) + Send + Sync)) {
        if self.plan_mode != enabled {
            self.plan_mode = enabled;
            emit(ProgressEvent::PlanModeChanged { enabled });
        }
    }

    /// Interpret `/plan`, `/plan off`, `/plan TASK` and `/approve [note]`.
    pub(crate) fn mode_command(
        &mut self,
        prompt: &str,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Option<ModeCommand> {
        if self.depth > 0 {
            return None;
        }
        let trimmed = prompt.trim();
        if let Some(rest) = command_args(trimmed, "/code") {
            return Some(ModeCommand::Reply(self.code_command(rest, emit)));
        }
        if let Some(rest) = command_args(trimmed, "/plan") {
            return Some(match rest {
                "" => {
                    self.set_plan_mode(true, emit);
                    ModeCommand::Reply(
                        "已进入计划模式：只能查看代码，不会修改文件或执行命令。描述任务后，模型会先给出计划；输入 /approve 执行，/plan off 退出。".into(),
                    )
                }
                "off" => {
                    self.set_plan_mode(false, emit);
                    ModeCommand::Reply("已退出计划模式。".into())
                }
                task => {
                    self.set_plan_mode(true, emit);
                    ModeCommand::Run(task.to_owned())
                }
            });
        }
        if let Some(note) = command_args(trimmed, "/approve") {
            if !self.plan_mode {
                return Some(ModeCommand::Reply(
                    "当前不在计划模式，没有待批准的计划。".into(),
                ));
            }
            self.set_plan_mode(false, emit);
            let mut prompt = "The user approved the plan above. Exit planning and implement it now, step by step, keeping the todo list up to date. Verify the result when command execution is available.".to_owned();
            if !note.is_empty() {
                prompt.push_str(&format!("\nAdditional instructions from the user: {note}"));
            }
            return Some(ModeCommand::Run(prompt));
        }
        None
    }

    /// Extra system prompt text: the current todo list and the plan-mode contract.
    pub(crate) fn planning_prompt(&self) -> String {
        if self.depth > 0 {
            return String::new();
        }
        let mut text = TODO_GUIDANCE.to_owned();
        if !self.session.todos.is_empty() {
            text.push_str("\nCurrent todo list (authoritative; it survives context compaction):");
            for todo in &self.session.todos {
                let mark = match todo.status {
                    TodoStatus::Pending => "[ ]",
                    TodoStatus::InProgress => "[>]",
                    TodoStatus::Completed => "[x]",
                };
                text.push_str(&format!("\n{mark} {}", todo.content));
            }
        }
        if self.plan_mode {
            text.push_str(PLAN_GUIDANCE);
        }
        text
    }

    pub(crate) fn planning_definitions(&self) -> Vec<Value> {
        let mut defs = vec![
            json!({"type":"function","function":{"name":TODO_TOOL,"description":"Replace the task's todo list with the full, updated list. At most one item may be in_progress.","parameters":{"type":"object","properties":{"todos":{"type":"array","maxItems":MAX_TODOS,"items":{"type":"object","properties":{"content":{"type":"string","minLength":1,"maxLength":MAX_TODO_CHARS},"status":{"type":"string","enum":["pending","in_progress","completed"]}},"required":["content","status"],"additionalProperties":false}}},"required":["todos"],"additionalProperties":false}}}),
        ];
        if self.plan_mode {
            defs.push(json!({"type":"function","function":{"name":PLAN_TOOL,"description":"Submit the implementation plan for the user's approval. Ends this turn.","parameters":{"type":"object","properties":{"plan":{"type":"string","minLength":1}},"required":["plan"],"additionalProperties":false}}}));
        }
        defs
    }

    /// Whether plan mode forbids this tool: anything needing a permission except
    /// read-only web research (still approved per call), and subagents.
    pub(crate) fn blocked_by_plan_mode(&self, name: &str) -> bool {
        self.plan_mode
            && (self
                .tools
                .required_permission(name)
                .is_some_and(|p| p != mako_sdk::PermissionKind::Web)
                || name == "run_subagent"
                // Teams write code; only reading the team state is allowed.
                || (team::is_team_tool(name) && !matches!(name, "team_status" | "team_wait")))
    }

    pub(crate) fn update_todos(
        &mut self,
        arguments: &str,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Value {
        match parse_todos(arguments) {
            Ok(todos) => {
                self.session.todos = todos.clone();
                emit(ProgressEvent::TodosUpdated { todos });
                json!({"ok":true,"result":"待办清单已更新"})
            }
            Err(error) => json!({"ok":false,"error":format!("{error:#}")}),
        }
    }
}

pub(crate) fn command_args<'a>(text: &'a str, command: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(command)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

pub(crate) fn parse_todos(arguments: &str) -> Result<Vec<Todo>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Args {
        todos: Vec<Todo>,
    }
    let args: Args = serde_json::from_str(arguments).context("参数应为 {\"todos\":[...]}")?;
    ensure!(args.todos.len() <= MAX_TODOS, "待办最多 {MAX_TODOS} 项");
    for todo in &args.todos {
        ensure!(
            !todo.content.trim().is_empty() && todo.content.chars().count() <= MAX_TODO_CHARS,
            "每项待办应为 1..={MAX_TODO_CHARS} 个字符"
        );
    }
    ensure!(
        args.todos
            .iter()
            .filter(|t| t.status == TodoStatus::InProgress)
            .count()
            <= 1,
        "同一时间最多一项 in_progress"
    );
    Ok(args.todos)
}

pub(crate) fn parse_plan(arguments: &str) -> Result<String> {
    let value: Value = serde_json::from_str(arguments)?;
    let plan = value["plan"].as_str().context("缺少 plan")?.trim();
    ensure!(!plan.is_empty(), "plan 不能为空");
    Ok(plan.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_constraints() {
        let ok = r#"{"todos":[{"content":"a","status":"in_progress"},{"content":"b","status":"pending"}]}"#;
        assert_eq!(parse_todos(ok).unwrap().len(), 2);
        let two = r#"{"todos":[{"content":"a","status":"in_progress"},{"content":"b","status":"in_progress"}]}"#;
        assert!(parse_todos(two).is_err());
        let empty = r#"{"todos":[{"content":" ","status":"pending"}]}"#;
        assert!(parse_todos(empty).is_err());
        let bad_status = r#"{"todos":[{"content":"a","status":"done"}]}"#;
        assert!(parse_todos(bad_status).is_err());
        let many = serde_json::json!({"todos": (0..51).map(|i| serde_json::json!({"content":i.to_string(),"status":"pending"})).collect::<Vec<_>>()});
        assert!(parse_todos(&many.to_string()).is_err());
    }

    #[test]
    fn command_args_requires_word_boundary() {
        assert_eq!(command_args("/plan", "/plan"), Some(""));
        assert_eq!(command_args("/plan  修复登录", "/plan"), Some("修复登录"));
        assert_eq!(command_args("/planner", "/plan"), None);
    }
}
