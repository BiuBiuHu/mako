//! Lifecycle hooks: shell commands that the user (or a trusted project) attaches
//! to fixed points of the agent loop — before/after a tool call, when a prompt
//! is submitted, when the agent wants to stop, and so on.
//!
//! The configuration shape, stdin JSON, exit codes and JSON output follow
//! Claude Code's hooks so existing scripts can be reused with little change.
//! This module only reads configuration, matches and runs commands and folds
//! their results into one [`HookOutcome`]; what an outcome *means* for the run
//! (block a tool, continue instead of stopping…) is decided by mako-runtime.
//!
//! Design: docs/hooks/04-engineering/technical-design.md
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::RwLock,
    time::Duration,
};
use tokio::io::AsyncWriteExt;

/// Project files that may declare hooks, lowest priority first. Both need
/// trust: they run commands on the user's machine.
pub const PROJECT_FILES: [&str; 2] = [".mako/settings.json", ".mako/settings.local.json"];
/// Default per-command time limit; `timeout` (seconds) overrides it.
pub const DEFAULT_TIMEOUT_SECS: u64 = 60;
pub const MAX_TIMEOUT_SECS: u64 = 600;
/// Upper bound of handlers in one configuration source.
const MAX_HANDLERS: usize = 64;
/// Context a single hook may add to the conversation (characters).
pub const MAX_CONTEXT_CHARS: usize = 10_000;

/// The points of the agent loop where hooks run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HookEvent {
    /// First prompt of a conversation; matcher: `startup` | `resume` | `clear`.
    SessionStart,
    /// A user prompt before it is added to the conversation.
    UserPromptSubmit,
    /// A tool call before approval and execution; matcher: tool name.
    PreToolUse,
    /// A tool call after it ran; matcher: tool name.
    PostToolUse,
    /// The main agent answered without tool calls and is about to end the run.
    Stop,
    /// A project subagent or teammate is about to return its answer.
    SubagentStop,
    /// Before the conversation is compacted; matcher: `manual` | `auto`.
    PreCompact,
}

impl HookEvent {
    pub const ALL: [HookEvent; 7] = [
        Self::SessionStart,
        Self::UserPromptSubmit,
        Self::PreToolUse,
        Self::PostToolUse,
        Self::Stop,
        Self::SubagentStop,
        Self::PreCompact,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::Stop => "Stop",
            Self::SubagentStop => "SubagentStop",
            Self::PreCompact => "PreCompact",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.name() == name)
    }

    /// Events whose matcher is checked; the others run every group.
    fn uses_matcher(self) -> bool {
        matches!(
            self,
            Self::SessionStart | Self::PreToolUse | Self::PostToolUse | Self::PreCompact
        )
    }

    /// Whether exit code 2 / `decision: "block"` changes what happens next.
    /// For the others it is reported to the user like any other failure.
    fn can_block(self) -> bool {
        !matches!(self, Self::SessionStart | Self::PreCompact)
    }

    /// Plain (non-JSON) stdout of a successful hook becomes model context.
    fn stdout_is_context(self) -> bool {
        matches!(self, Self::SessionStart | Self::UserPromptSubmit)
    }
}

impl std::fmt::Display for HookEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// `hooks` in the user TOML or a project settings file:
/// `{EVENT: [{matcher, hooks: [{type: "command", command, timeout}]}]}`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HookSettings(pub BTreeMap<String, Vec<MatcherGroup>>);

impl HookSettings {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MatcherGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(default)]
    pub hooks: Vec<HandlerConfig>,
}

/// One handler. Only `type = "command"` is supported; unknown fields such as
/// Claude Code's `statusMessage` are accepted and ignored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandlerConfig {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Seconds; default [`DEFAULT_TIMEOUT_SECS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
}

/// Where a handler was configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookSource {
    /// The `--config` TOML: the user's own file, always active.
    User,
    /// A workspace settings file: active only after trust.
    Project(PathBuf),
}

impl std::fmt::Display for HookSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::User => f.write_str("用户配置"),
            Self::Project(path) => write!(f, "{}", path.display()),
        }
    }
}

#[derive(Clone, Debug)]
enum Matcher {
    All,
    /// `Bash`, `edit_file|write_file`, `Edit, Write`: exact names.
    Names(Vec<String>),
    /// Any other character: an unanchored, case-sensitive regex.
    Regex(regex::Regex),
}

impl Matcher {
    fn parse(text: Option<&str>) -> Result<Self> {
        let text = text.map(str::trim).unwrap_or_default();
        if text.is_empty() || text == "*" {
            return Ok(Self::All);
        }
        let plain = text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ' | ',' | '|'));
        if plain {
            Ok(Self::Names(
                text.split(['|', ','])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
            ))
        } else {
            Ok(Self::Regex(
                regex::Regex::new(text).with_context(|| format!("matcher 正则无效：{text}"))?,
            ))
        }
    }

    /// Tool names also match their Claude Code alias (`run_command` ~ `Bash`),
    /// so matchers written for Claude Code keep working.
    fn matches(&self, value: &str) -> bool {
        let alias = tool_alias(value);
        let candidates = std::iter::once(value).chain(alias);
        match self {
            Self::All => true,
            Self::Names(names) => candidates.into_iter().any(|c| names.iter().any(|n| n == c)),
            Self::Regex(regex) => candidates.into_iter().any(|c| regex.is_match(c)),
        }
    }
}

/// Claude Code's name for a Mako tool, the same mapping subagent `tools:` lists use.
pub fn tool_alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "run_command" => "Bash",
        "read_file" => "Read",
        "write_file" => "Write",
        "edit_file" => "Edit",
        "glob" => "Glob",
        "grep" => "Grep",
        "list_files" => "LS",
        "web_fetch" => "WebFetch",
        "web_search" => "WebSearch",
        _ => return None,
    })
}

#[derive(Clone, Debug)]
struct Handler {
    event: HookEvent,
    matcher_text: Option<String>,
    matcher: Matcher,
    command: String,
    timeout: Duration,
    source: HookSource,
}

/// Validate and flatten one configuration source; problems become warnings
/// and only the broken entry is skipped.
fn compile(
    settings: &HookSettings,
    source: &HookSource,
    warnings: &mut Vec<String>,
) -> Vec<Handler> {
    let mut handlers = Vec::new();
    for (event_name, groups) in &settings.0 {
        let Some(event) = HookEvent::parse(event_name) else {
            warnings.push(format!(
                "{source} · hooks.{event_name}：不支持的事件（支持 {}）",
                HookEvent::ALL.map(HookEvent::name).join("、")
            ));
            continue;
        };
        for group in groups {
            let matcher = match Matcher::parse(group.matcher.as_deref()) {
                Ok(matcher) => matcher,
                Err(error) => {
                    warnings.push(format!("{source} · hooks.{event_name}：{error:#}"));
                    continue;
                }
            };
            for handler in &group.hooks {
                let checked: Result<Handler> = (|| {
                    ensure!(
                        handler.kind == "command",
                        "暂不支持 type = \"{}\"，只支持 command",
                        handler.kind
                    );
                    let command = handler.command.clone().unwrap_or_default();
                    ensure!(!command.trim().is_empty(), "command 不能为空");
                    let secs = handler.timeout.unwrap_or(DEFAULT_TIMEOUT_SECS);
                    ensure!(
                        (1..=MAX_TIMEOUT_SECS).contains(&secs),
                        "timeout 应为 1..={MAX_TIMEOUT_SECS} 秒"
                    );
                    Ok(Handler {
                        event,
                        matcher_text: group.matcher.clone(),
                        matcher: matcher.clone(),
                        command,
                        timeout: Duration::from_secs(secs),
                        source: source.clone(),
                    })
                })();
                match checked {
                    Ok(_) if handlers.len() >= MAX_HANDLERS => {
                        warnings.push(format!(
                            "{source}：hooks 超过 {MAX_HANDLERS} 个，其余已忽略"
                        ));
                        return handlers;
                    }
                    Ok(handler) => handlers.push(handler),
                    Err(error) => {
                        warnings.push(format!("{source} · hooks.{event_name}：{error:#}"))
                    }
                }
            }
        }
    }
    handlers
}

/// `{"hooks": {...}}`; every other key of the settings file is ignored.
#[derive(Deserialize)]
struct SettingsFile {
    #[serde(default)]
    hooks: HookSettings,
}

struct ProjectHooks {
    handlers: Vec<Handler>,
    warnings: Vec<String>,
    /// Raw file contents; a change after trust withdraws the trust.
    fingerprint: String,
}

fn discover_project(root: &Path) -> ProjectHooks {
    let mut result = ProjectHooks {
        handlers: Vec::new(),
        warnings: Vec::new(),
        fingerprint: String::new(),
    };
    for file in PROJECT_FILES {
        let path = root.join(file);
        if !path.exists() {
            continue;
        }
        let parsed = crate::project::read_local(root, &path).and_then(|text| {
            result.fingerprint.push_str(file);
            result.fingerprint.push('\0');
            result.fingerprint.push_str(&text);
            serde_json::from_str::<SettingsFile>(&text).context("JSON 格式错误")
        });
        match parsed {
            Ok(settings) => {
                let source = HookSource::Project(PathBuf::from(file));
                let found = compile(&settings.hooks, &source, &mut result.warnings);
                result.handlers.extend(found);
            }
            Err(error) => result.warnings.push(format!("{file}: {error:#}")),
        }
    }
    result
}

struct State {
    user: Vec<Handler>,
    user_warnings: Vec<String>,
    project: ProjectHooks,
    project_trusted: bool,
}

/// All hooks of one workspace. Shared (`Arc`) by the main agent, its subagents
/// and teammates; trust and reload go through `&self`.
pub struct Hooks {
    root: PathBuf,
    trust_at_start: bool,
    state: RwLock<State>,
}

/// One configured handler, for `/hooks`.
#[derive(Clone, Debug)]
pub struct HookEntry {
    pub event: HookEvent,
    pub matcher: Option<String>,
    pub command: String,
    pub timeout_secs: u64,
    pub source: HookSource,
    /// Project hooks are inactive until trusted.
    pub active: bool,
}

impl Hooks {
    /// No hooks at all (tests, hosts without configuration).
    pub fn empty(root: &Path) -> Self {
        Self::load(root, &HookSettings::default(), false, false)
    }

    /// Read the user's hooks and the workspace's settings files. Reading never
    /// runs anything; project hooks wait for [`Hooks::trust_project`] unless
    /// `trust_project` (the `--trust-project-hooks` flag) says otherwise.
    pub fn load(root: &Path, user: &HookSettings, trust_project: bool, read_project: bool) -> Self {
        let mut user_warnings = Vec::new();
        let user = compile(user, &HookSource::User, &mut user_warnings);
        let project = if read_project {
            discover_project(root)
        } else {
            ProjectHooks {
                handlers: Vec::new(),
                warnings: Vec::new(),
                fingerprint: String::new(),
            }
        };
        Self {
            root: root.to_owned(),
            trust_at_start: trust_project,
            state: RwLock::new(State {
                user,
                user_warnings,
                project,
                project_trusted: trust_project,
            }),
        }
    }

    /// Re-read the project files (`/reload`). If they changed, interactive trust
    /// is withdrawn: what the user trusted is no longer what would run.
    /// Returns whether the project hooks changed.
    pub fn reload_project(&self) -> bool {
        let fresh = discover_project(&self.root);
        let mut state = self.state.write().unwrap();
        let changed = fresh.fingerprint != state.project.fingerprint;
        if changed && !self.trust_at_start {
            state.project_trusted = false;
        }
        state.project = fresh;
        changed
    }

    /// Activate project hooks for this conversation; returns how many.
    pub fn trust_project(&self) -> usize {
        let mut state = self.state.write().unwrap();
        state.project_trusted = true;
        state.project.handlers.len()
    }

    /// Drop interactive trust on a conversation change; `--trust-project-hooks`
    /// lasts for the whole process.
    pub fn reset_session_trust(&self) {
        if !self.trust_at_start {
            self.state.write().unwrap().project_trusted = false;
        }
    }

    /// Project hooks found but not trusted yet.
    pub fn untrusted(&self) -> Vec<HookEntry> {
        self.entries().into_iter().filter(|e| !e.active).collect()
    }

    pub fn entries(&self) -> Vec<HookEntry> {
        let state = self.state.read().unwrap();
        state
            .user
            .iter()
            .map(|h| (h, true))
            .chain(
                state
                    .project
                    .handlers
                    .iter()
                    .map(|h| (h, state.project_trusted)),
            )
            .map(|(h, active)| HookEntry {
                event: h.event,
                matcher: h.matcher_text.clone(),
                command: h.command.clone(),
                timeout_secs: h.timeout.as_secs(),
                source: h.source.clone(),
                active,
            })
            .collect()
    }

    pub fn warnings(&self) -> Vec<String> {
        let state = self.state.read().unwrap();
        state
            .user_warnings
            .iter()
            .chain(&state.project.warnings)
            .cloned()
            .collect()
    }

    /// Whether any active handler listens to `event`: lets callers skip
    /// building the input JSON on the hot path.
    pub fn listens(&self, event: HookEvent) -> bool {
        let state = self.state.read().unwrap();
        state.user.iter().any(|h| h.event == event)
            || (state.project_trusted && state.project.handlers.iter().any(|h| h.event == event))
    }

    /// Active handlers for `event` whose matcher accepts `target`, in
    /// configuration order (user first), identical commands once.
    fn select(&self, event: HookEvent, target: Option<&str>) -> Vec<Handler> {
        let state = self.state.read().unwrap();
        let project: &[Handler] = if state.project_trusted {
            &state.project.handlers
        } else {
            &[]
        };
        let mut seen = HashSet::new();
        state
            .user
            .iter()
            .chain(project)
            .filter(|h| h.event == event)
            .filter(|h| !event.uses_matcher() || h.matcher.matches(target.unwrap_or_default()))
            .filter(|h| seen.insert(h.command.clone()))
            .cloned()
            .collect()
    }

    /// Run every matching handler in parallel and fold their results.
    /// `input` carries the event-specific fields; `hook_event_name` is added
    /// here. Dropping the future (cancellation) kills the commands.
    pub async fn run(
        &self,
        event: HookEvent,
        target: Option<&str>,
        mut input: Value,
    ) -> HookOutcome {
        let handlers = self.select(event, target);
        let mut outcome = HookOutcome::default();
        if handlers.is_empty() {
            return outcome;
        }
        if let Some(object) = input.as_object_mut() {
            object.insert("hook_event_name".into(), json!(event.name()));
            object
                .entry("cwd")
                .or_insert_with(|| json!(self.root.display().to_string()));
        }
        let stdin = serde_json::to_string(&input).unwrap_or_default();
        let mut set = tokio::task::JoinSet::new();
        for (index, handler) in handlers.iter().enumerate() {
            let command = handler.command.clone();
            let root = self.root.clone();
            let stdin = stdin.clone();
            let timeout = handler.timeout;
            set.spawn(async move { (index, execute(&command, &root, &stdin, timeout).await) });
        }
        let mut runs: Vec<Option<Run>> = vec![None; handlers.len()];
        while let Some(joined) = set.join_next().await {
            if let Ok((index, run)) = joined {
                runs[index] = Some(run);
            }
        }
        for (handler, run) in handlers.iter().zip(runs) {
            let run = run.unwrap_or_else(|| Run::failed("hook 任务异常结束"));
            outcome.absorb(event, handler, run);
        }
        outcome
    }
}

/// Result of one command.
#[derive(Clone, Debug, Default)]
struct Run {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    /// Spawn failure or timeout.
    failure: Option<String>,
}

impl Run {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            failure: Some(message.into()),
            ..Self::default()
        }
    }
}

async fn execute(command: &str, root: &Path, stdin: &str, timeout: Duration) -> Run {
    match tokio::time::timeout(timeout, spawn_and_wait(command, root, stdin)).await {
        Ok(Ok(run)) => run,
        Ok(Err(error)) => Run::failed(format!("无法运行：{error:#}")),
        // The future is dropped here: kill_on_drop ends the shell and the
        // process-group guard ends whatever it started.
        Err(_) => Run::failed(format!("超过 {} 秒，已终止", timeout.as_secs())),
    }
}

async fn spawn_and_wait(command: &str, root: &Path, stdin: &str) -> Result<Run> {
    let mut process = tokio::process::Command::new(if cfg!(windows) { "cmd" } else { "/bin/sh" });
    process
        .arg(if cfg!(windows) { "/C" } else { "-c" })
        .arg(command)
        .current_dir(root)
        .env("MAKO_PROJECT_DIR", root)
        // Scripts written for Claude Code read this variable.
        .env("CLAUDE_PROJECT_DIR", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    process.process_group(0);
    let mut child = process.spawn().context("无法启动 shell")?;
    // Dropping the guard (normal exit, timeout or cancellation) also ends any
    // background process the hook left behind.
    #[cfg(unix)]
    let _group = crate::tools::ProcessGroup(child.id().context("进程没有 PID")? as i32);
    let mut input = child.stdin.take().context("无 stdin")?;
    let stdout = child.stdout.take().context("无 stdout")?;
    let stderr = child.stderr.take().context("无 stderr")?;
    let write = async move {
        // A hook that does not read stdin may exit first: a broken pipe is fine.
        let _ = input.write_all(stdin.as_bytes()).await;
        let _ = input.shutdown().await;
    };
    let (_, stdout, stderr, status) = tokio::join!(
        write,
        crate::tools::capture(stdout),
        crate::tools::capture(stderr),
        child.wait()
    );
    Ok(Run {
        exit_code: status?.code(),
        stdout: stdout?,
        stderr: stderr?,
        failure: None,
    })
}

/// `hookSpecificOutput.permissionDecision` of `PreToolUse`, besides `deny`
/// (which is a block).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionDecision {
    /// Skip the interactive approval prompt. Never grants a capability the
    /// host has not enabled (`--allow-shell` etc.).
    Allow,
    /// Ask the user even if a session grant would skip the prompt.
    Ask,
}

/// The folded result of every handler of one event.
#[derive(Clone, Debug, Default)]
pub struct HookOutcome {
    /// Handlers that ran.
    pub ran: usize,
    /// Exit code 2, `decision: "block"` or `permissionDecision: "deny"`;
    /// the text is the reason given to the model (or the user).
    pub block: Option<String>,
    pub permission: Option<PermissionDecision>,
    /// `hookSpecificOutput.updatedInput`: replacement tool arguments.
    pub updated_input: Option<Value>,
    /// Text for the model: `additionalContext`, or plain stdout of
    /// SessionStart / UserPromptSubmit.
    pub context: Vec<String>,
    /// `continue: false`: end the run; the text is `stopReason`.
    pub halt: Option<String>,
    /// For the user only: `systemMessage` and non-blocking failures.
    pub notices: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    #[serde(default, rename = "continue")]
    continue_: Option<bool>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    system_message: Option<String>,
    #[serde(default)]
    decision: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    hook_specific_output: Option<SpecificOutput>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpecificOutput {
    #[serde(default)]
    permission_decision: Option<String>,
    #[serde(default)]
    permission_decision_reason: Option<String>,
    #[serde(default)]
    updated_input: Option<Value>,
    #[serde(default)]
    additional_context: Option<String>,
}

fn clip(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_CONTEXT_CHARS {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(MAX_CONTEXT_CHARS).collect();
    clipped.push_str("\n[hook 输出已截断]");
    clipped
}

fn label(handler: &Handler) -> String {
    let mut command: String = handler.command.chars().take(60).collect();
    if handler.command.chars().count() > 60 {
        command.push('…');
    }
    format!("{} hook `{command}`", handler.event)
}

impl HookOutcome {
    fn add_block(&mut self, reason: String) {
        self.block = Some(match self.block.take() {
            Some(previous) => format!("{previous}\n{reason}"),
            None => reason,
        });
    }

    fn absorb(&mut self, event: HookEvent, handler: &Handler, run: Run) {
        self.ran += 1;
        let who = label(handler);
        if let Some(failure) = run.failure {
            self.notices.push(format!("{who} {failure}"));
            return;
        }
        match run.exit_code {
            Some(0) => {}
            Some(2) => {
                let reason = match run.stderr.trim() {
                    "" => format!("{who} 阻止了此操作（未给出原因）"),
                    text => clip(text),
                };
                if event.can_block() {
                    self.add_block(reason);
                } else {
                    self.notices.push(format!("{who}：{reason}"));
                }
                return;
            }
            code => {
                let code = code.map_or("被信号终止".into(), |c| format!("退出码 {c}"));
                let detail = run.stderr.trim();
                self.notices.push(if detail.is_empty() {
                    format!("{who} 失败（{code}），已忽略")
                } else {
                    format!("{who} 失败（{code}），已忽略：{}", clip(detail))
                });
                return;
            }
        }
        let stdout = run.stdout.trim();
        if !(stdout.starts_with('{') && stdout.ends_with('}')) {
            if event.stdout_is_context() && !stdout.is_empty() {
                self.context.push(clip(stdout));
            }
            return;
        }
        let output: Output = match serde_json::from_str(stdout) {
            Ok(output) => output,
            Err(error) => {
                self.notices
                    .push(format!("{who} 输出的 JSON 无效，已忽略：{error}"));
                return;
            }
        };
        if let Some(message) = output.system_message.filter(|m| !m.trim().is_empty()) {
            self.notices.push(format!("{who}：{}", clip(&message)));
        }
        if output.continue_ == Some(false) {
            let reason = output
                .stop_reason
                .unwrap_or_else(|| format!("{who} 要求结束本次任务"));
            self.halt.get_or_insert(clip(&reason));
        }
        let specific = output.hook_specific_output.unwrap_or_default();
        if let Some(context) = specific.additional_context.filter(|c| !c.trim().is_empty()) {
            self.context.push(clip(&context));
        }
        let reason = specific
            .permission_decision_reason
            .or(output.reason)
            .map(|r| clip(&r));
        // Claude Code's older top-level "approve" equals "allow".
        let decision = specific.permission_decision.or(output.decision);
        match decision.as_deref() {
            Some("block" | "deny") if event.can_block() => {
                self.add_block(reason.unwrap_or_else(|| format!("{who} 阻止了此操作")))
            }
            Some("allow" | "approve") if event == HookEvent::PreToolUse => {
                if self.permission.is_none() {
                    self.permission = Some(PermissionDecision::Allow);
                }
            }
            Some("ask") if event == HookEvent::PreToolUse => {
                self.permission = Some(PermissionDecision::Ask)
            }
            _ => {}
        }
        if event == HookEvent::PreToolUse {
            if let Some(input) = specific.updated_input {
                if input.is_object() {
                    self.updated_input = Some(input);
                } else {
                    self.notices
                        .push(format!("{who} 的 updatedInput 不是 JSON 对象，已忽略"));
                }
            }
        }
    }

    /// Context lines as one block for the model, if any.
    pub fn context_text(&self) -> Option<String> {
        (!self.context.is_empty()).then(|| self.context.join("\n\n"))
    }
}

/// Validate user hook settings at startup so a typo in the TOML fails loudly
/// instead of silently disabling a guard.
pub fn validate_user(settings: &HookSettings) -> Result<()> {
    let mut warnings = Vec::new();
    compile(settings, &HookSource::User, &mut warnings);
    if !warnings.is_empty() {
        bail!("hooks 配置错误：\n{}", warnings.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(json: Value) -> HookSettings {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn matchers_follow_claude_code_rules_and_aliases() {
        let all = Matcher::parse(None).unwrap();
        assert!(all.matches("anything"));
        assert!(Matcher::parse(Some("*")).unwrap().matches("x"));
        let names = Matcher::parse(Some("Edit|Write")).unwrap();
        assert!(names.matches("edit_file") && names.matches("write_file"));
        assert!(!names.matches("run_command"));
        let list = Matcher::parse(Some("run_command, grep")).unwrap();
        assert!(list.matches("grep") && list.matches("run_command"));
        // Plain names are exact, not substrings.
        assert!(!Matcher::parse(Some("Bas")).unwrap().matches("run_command"));
        let regex = Matcher::parse(Some("^mcp__github__.*")).unwrap();
        assert!(regex.matches("mcp__github__create_issue"));
        assert!(!regex.matches("mcp__docs__search"));
        assert!(Matcher::parse(Some("Ba.h")).unwrap().matches("run_command"));
        assert!(Matcher::parse(Some("(")).is_err());
    }

    #[test]
    fn invalid_entries_become_warnings_and_strict_validation_fails() {
        let config = settings(json!({
            "PreToolUse": [{"matcher": "Bash", "hooks": [
                {"type": "command", "command": "true"},
                {"type": "prompt", "command": "x"},
                {"type": "command", "command": " "},
                {"type": "command", "command": "x", "timeout": 0}
            ]}],
            "Notification": [{"hooks": [{"type": "command", "command": "true"}]}]
        }));
        let mut warnings = Vec::new();
        let handlers = compile(&config, &HookSource::User, &mut warnings);
        assert_eq!(handlers.len(), 1);
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        assert!(validate_user(&config).is_err());
    }

    #[test]
    fn user_toml_shape_parses() {
        let config: crate::Config = toml::from_str(
            r#"
            [[hooks.PreToolUse]]
            matcher = "run_command"
            hooks = [{ type = "command", command = "./check.sh", timeout = 5 }]
            "#,
        )
        .unwrap();
        let group = &config.hooks.0["PreToolUse"][0];
        assert_eq!(group.matcher.as_deref(), Some("run_command"));
        assert_eq!(group.hooks[0].timeout, Some(5));
    }

    fn handler(event: HookEvent) -> Handler {
        Handler {
            event,
            matcher_text: None,
            matcher: Matcher::All,
            command: "check".into(),
            timeout: Duration::from_secs(1),
            source: HookSource::User,
        }
    }

    fn absorb(event: HookEvent, code: i32, stdout: &str, stderr: &str) -> HookOutcome {
        let mut outcome = HookOutcome::default();
        outcome.absorb(
            event,
            &handler(event),
            Run {
                exit_code: Some(code),
                stdout: stdout.into(),
                stderr: stderr.into(),
                failure: None,
            },
        );
        outcome
    }

    #[test]
    fn exit_codes_map_to_block_and_notices() {
        let blocked = absorb(HookEvent::PreToolUse, 2, "", "禁止删除");
        assert_eq!(blocked.block.as_deref(), Some("禁止删除"));
        let failed = absorb(HookEvent::PreToolUse, 1, "", "boom");
        assert!(failed.block.is_none() && failed.notices[0].contains("boom"));
        // SessionStart cannot block: exit 2 is only reported.
        let start = absorb(HookEvent::SessionStart, 2, "", "nope");
        assert!(start.block.is_none() && start.notices.len() == 1);
        // Plain stdout is context only for prompt/session events.
        assert_eq!(
            absorb(HookEvent::UserPromptSubmit, 0, "分支: main", "").context,
            ["分支: main"]
        );
        assert!(
            absorb(HookEvent::PostToolUse, 0, "log", "")
                .context
                .is_empty()
        );
    }

    #[test]
    fn json_output_controls_permission_input_and_halt() {
        let allow = absorb(
            HookEvent::PreToolUse,
            0,
            r#"{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"command":"ls -la"}}}"#,
            "",
        );
        assert_eq!(allow.permission, Some(PermissionDecision::Allow));
        assert_eq!(allow.updated_input, Some(json!({"command":"ls -la"})));
        let deny = absorb(
            HookEvent::PreToolUse,
            0,
            r#"{"hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"只读目录"}}"#,
            "",
        );
        assert_eq!(deny.block.as_deref(), Some("只读目录"));
        let stop = absorb(
            HookEvent::Stop,
            0,
            r#"{"decision":"block","reason":"测试还没跑"}"#,
            "",
        );
        assert_eq!(stop.block.as_deref(), Some("测试还没跑"));
        let halt = absorb(
            HookEvent::PostToolUse,
            0,
            r#"{"continue":false,"stopReason":"构建坏了","systemMessage":"注意"}"#,
            "",
        );
        assert_eq!(halt.halt.as_deref(), Some("构建坏了"));
        assert!(halt.notices[0].contains("注意"));
        let bad = absorb(HookEvent::PreToolUse, 0, "{not json}", "");
        assert!(bad.notices[0].contains("JSON"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_commands_in_parallel_with_stdin_env_and_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let config = settings(json!({
            "PreToolUse": [
                {"matcher": "Bash", "hooks": [
                    {"type": "command", "command": "cat > seen.json; echo \"$MAKO_PROJECT_DIR\" > env.txt; echo 不行 >&2; exit 2"},
                    {"type": "command", "command": "sleep 1; echo slow > slow.txt"}
                ]},
                {"matcher": "edit_file", "hooks": [{"type": "command", "command": "touch never"}]}
            ],
            "Stop": [{"hooks": [{"type": "command", "command": "sleep 5", "timeout": 1}]}]
        }));
        let hooks = Hooks::load(&root, &config, false, false);
        let started = std::time::Instant::now();
        let outcome = hooks
            .run(
                HookEvent::PreToolUse,
                Some("run_command"),
                json!({"tool_name":"run_command","tool_input":{"command":"rm -rf /"}}),
            )
            .await;
        assert_eq!(outcome.ran, 2);
        assert_eq!(outcome.block.as_deref(), Some("不行"));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "handlers run in parallel"
        );
        let seen: Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("seen.json")).unwrap())
                .unwrap();
        assert_eq!(seen["hook_event_name"], "PreToolUse");
        assert_eq!(seen["tool_input"]["command"], "rm -rf /");
        assert_eq!(seen["cwd"], root.display().to_string());
        assert_eq!(
            std::fs::read_to_string(root.join("env.txt"))
                .unwrap()
                .trim(),
            root.display().to_string()
        );
        assert!(root.join("slow.txt").exists());
        assert!(!root.join("never").exists());
        let stop = hooks.run(HookEvent::Stop, None, json!({})).await;
        assert!(
            stop.block.is_none() && stop.notices[0].contains("超过 1 秒"),
            "{stop:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn project_hooks_need_trust_and_lose_it_when_changed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join(".mako")).unwrap();
        let write = |command: &str| {
            std::fs::write(
                root.join(".mako/settings.json"),
                json!({"permissions": {}, "hooks": {"Stop": [{"hooks": [{"type": "command", "command": command}]}]}})
                    .to_string(),
            )
            .unwrap()
        };
        write("touch ran");
        let hooks = Hooks::load(&root, &HookSettings::default(), false, true);
        assert_eq!(hooks.untrusted().len(), 1);
        assert!(!hooks.listens(HookEvent::Stop));
        assert_eq!(hooks.run(HookEvent::Stop, None, json!({})).await.ran, 0);
        assert!(
            !root.join("ran").exists(),
            "untrusted project hooks never run"
        );
        assert_eq!(hooks.trust_project(), 1);
        assert_eq!(hooks.run(HookEvent::Stop, None, json!({})).await.ran, 1);
        assert!(root.join("ran").exists());
        // Unchanged reload keeps trust; a changed file withdraws it.
        assert!(!hooks.reload_project());
        assert!(hooks.listens(HookEvent::Stop));
        write("touch other");
        assert!(hooks.reload_project());
        assert!(!hooks.listens(HookEvent::Stop));
        hooks.trust_project();
        hooks.reset_session_trust();
        assert!(!hooks.listens(HookEvent::Stop));
        // The host flag trusts for the whole process.
        let flagged = Hooks::load(&root, &HookSettings::default(), true, true);
        flagged.reset_session_trust();
        assert!(flagged.listens(HookEvent::Stop));
    }
}
