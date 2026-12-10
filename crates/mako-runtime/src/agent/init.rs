//! `/init`: generate or improve the root project instruction file.
//! Design and rationale: docs/init-command/04-engineering/technical-design.md
use super::*;

/// Same order as `ProjectContext::discover`: the first existing one is the file in effect.
const INSTRUCTION_FILES: [&str; 5] = [
    "AGENTS.override.md",
    "AGENTS.md",
    "agent.md",
    "AGENT.md",
    "CLAUDE.md",
];

impl Agent {
    /// The root instruction file to improve, or `AGENTS.md` when none exists.
    pub(crate) fn instruction_target(&self) -> (&'static str, bool) {
        INSTRUCTION_FILES
            .iter()
            .find(|name| self.tools.root().join(name).is_file())
            .map_or(("AGENTS.md", false), |name| (name, true))
    }

    fn init_prompt(&self, focus: &str) -> String {
        let (target, exists) = self.instruction_target();
        let task = if exists {
            format!(
                "The project already has {target}, which Mako loads every turn. Read it first and improve it in place with minimal edit_file changes. Keep the user's existing content unless it is wrong or outdated. Do not create AGENTS.md or any other instruction file, because only {target} is loaded."
            )
        } else {
            format!("Create {target} at the workspace root with write_file.")
        };
        let mut prompt = format!(
            "Task (/init): write the project instruction file that future coding sessions in this repository will read.\n\
             {task}\n\n\
             First investigate with read-only tools (glob, grep, read_file, list_files): README and docs, build and dependency manifests (Cargo.toml, package.json, pyproject.toml, go.mod, Makefile, etc.), CI workflows, and existing assistant rules (.cursorrules, .cursor/rules/, .github/copilot-instructions.md, CLAUDE.md).\n\n\
             Include only what a capable engineer could not infer at a glance:\n\
             - exact commands to build, lint/format, run all tests, and run a single test;\n\
             - the high-level architecture: main components, how they interact, where to find things;\n\
             - project-specific conventions, constraints and pitfalls (generated files, directories not to edit, required checks).\n\n\
             Rules: be specific and concise (about 150 lines at most; this file is sent with every request). No generic advice such as \"write clean code\". Never invent commands or facts you did not see. Never include secrets, tokens or personal data. Write in the language of the project's documentation, or the user's language if there is none. Start with a top-level heading.\n\n\
             When done, reply with a short summary of what you wrote."
        );
        if !focus.is_empty() {
            prompt.push_str(&format!("\n\nAdditional focus from the user: {focus}"));
        }
        prompt
    }

    /// Run `/init`; returns `None` when `prompt` is not the init command.
    pub(crate) async fn run_init(
        &mut self,
        prompt: &str,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Option<Result<RunResult>> {
        if self.depth > 0 {
            return None;
        }
        let focus = planning::command_args(prompt.trim(), "/init")?;
        let local = |text: &str| {
            Some(Ok(RunResult {
                text: text.into(),
                steps: 0,
                usage: Vec::new(),
            }))
        };
        if self.plan_mode() {
            return local(
                "计划模式下不能写文件，/init 需要写入指令文件。请先 /plan off 再执行 /init。",
            );
        }
        if self.approvals.is_none() && !self.tools.permissions().write {
            return local(
                "/init 需要写入指令文件，但当前没有写权限。请使用 --allow-write 启动，或在 TUI 中执行（写入前会请求审批）。",
            );
        }
        let (target, _) = self.instruction_target();
        let task = self.init_prompt(focus);
        let mut result = match self.run_inner(&task, cancellation, emit).await {
            Ok(result) => result,
            Err(error) => return Some(Err(error)),
        };
        if self.tools.root().join(target).is_file() {
            match self.reload_project() {
                Ok(()) => result
                    .text
                    .push_str(&format!("\n\n（已重新加载项目配置，{target} 从下一轮起生效。）")),
                Err(error) => result.text.push_str(&format!(
                    "\n\n（{target} 已写入，但重新加载失败：{error:#}；原项目配置保持不变，修正后执行 /reload。）"
                )),
            }
        } else {
            result
                .text
                .push_str(&format!("\n\n（未检测到 {target}，项目配置未变化。）"));
        }
        Some(Ok(result))
    }
}
