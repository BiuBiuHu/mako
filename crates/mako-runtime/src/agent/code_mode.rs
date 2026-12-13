//! Code Mode: the model writes JavaScript that calls Mako tools.
//! Design and rationale: docs/code-mode/04-engineering/technical-design.md
use super::planning::{PLAN_TOOL, TODO_TOOL};
use super::*;
use mako_sdk::provider::{FunctionCall, ToolCall};
use rquickjs::{CatchResultExt, Context as JsContext, Function, Promise, Runtime};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, mpsc as std_mpsc};
use std::time::{Duration, Instant};

pub(crate) const CODE_TOOL: &str = "execute_code";
/// Call IDs of tools called from a script: `{execute_code id}:code:{n}`.
pub const NESTED_MARK: &str = ":code:";
/// JavaScript execution time, excluding time spent in tools and approvals.
const CPU_LIMIT: Duration = Duration::from_secs(30);
const MAX_CALLS: usize = 50;
const MEMORY_LIMIT: usize = 64 << 20;
const STACK_LIMIT: usize = 1 << 20;
const MAX_OUTPUT_CHARS: usize = 20_000;
const MAX_CODE_BYTES: usize = 100_000;
const MAX_CATALOG: usize = 200;
/// Tools that change the conversation itself; only callable directly.
const FORBIDDEN: &[&str] = &[
    CODE_TOOL,
    TODO_TOOL,
    PLAN_TOOL,
    "run_subagent",
    "activate_skill",
    mako_sdk::image::VIEW_IMAGE_TOOL,
];

const CODE_GUIDANCE: &str = "\nCODE MODE IS ACTIVE. When a task needs several tool calls, loops, filtering or combining results, call execute_code once with a JavaScript program instead of many separate tool calls, and return only what you need. MCP tools (mcp__*) are only reachable from execute_code. Simple single actions may still use tools directly.";

/// Defines `tools`, `mako` and `console` on top of the raw host functions.
const PRELUDE: &str = r#"(() => {
  const call = globalThis.__mako_call, log = globalThis.__mako_log;
  const catalog = JSON.parse(globalThis.__mako_catalog);
  delete globalThis.__mako_call; delete globalThis.__mako_log; delete globalThis.__mako_catalog;
  class ToolError extends Error {
    constructor(tool, info) {
      super(info.error || `${tool} failed`);
      this.name = 'ToolError'; this.tool = tool;
      this.denied = !!info.denied; this.cancelled = !!info.cancelled;
    }
  }
  const invoke = (name, args) => {
    if (typeof name !== 'string') throw new TypeError('tool name must be a string');
    const reply = JSON.parse(call(name, JSON.stringify(args === undefined ? {} : args)));
    if (reply.ok === true) return 'result' in reply ? reply.result : reply;
    throw new ToolError(name, reply);
  };
  const fmt = (v) => {
    if (typeof v === 'string') return v;
    try { const s = JSON.stringify(v, null, 2); return s === undefined ? String(v) : s; }
    catch (_) { return String(v); }
  };
  const write = (prefix) => (...args) => log(prefix + args.map(fmt).join(' '));
  const describe = (d) => ({ name: d.function.name, description: d.function.description || '' });
  globalThis.ToolError = ToolError;
  globalThis.console = { log: write(''), info: write(''), debug: write(''), warn: write('[warn] '), error: write('[error] ') };
  globalThis.tools = new Proxy({}, { get: (_, name) => typeof name === 'string' ? (args) => invoke(name, args) : undefined });
  globalThis.mako = Object.freeze({
    call: invoke,
    listTools(query) {
      const q = String(query || '').toLowerCase();
      return catalog.map(describe).filter(t => !q || t.name.toLowerCase().includes(q) || t.description.toLowerCase().includes(q));
    },
    describe(name) {
      const d = catalog.find(t => t.function.name === name);
      if (!d) throw new Error(`unknown tool: ${name}`);
      return { ...describe(d), parameters: d.function.parameters || {} };
    },
  });
  globalThis.__mako_done = (v) => {
    let s;
    try { s = JSON.stringify(v === undefined ? null : v); } catch (_) { s = JSON.stringify(String(v)); }
    return JSON.stringify({ ok: true, value: s === undefined ? 'null' : s });
  };
  globalThis.__mako_fail = (e) => JSON.stringify({ ok: false, error:
    e instanceof Error ? `${e.name}: ${e.message}${e.stack ? '\n' + e.stack : ''}` : `Uncaught: ${fmt(e)}` });
})();"#;

type Request = (String, String, std_mpsc::SyncSender<String>);

struct Outcome {
    value: std::result::Result<String, String>,
    logs: String,
}

impl Agent {
    pub fn code_mode(&self) -> bool {
        self.code_mode
    }

    /// Host default such as `--code-mode`; emits no event.
    pub fn set_code_mode(&mut self, enabled: bool) {
        self.code_mode = enabled;
    }

    pub(crate) fn code_mode_active(&self) -> bool {
        self.code_mode && self.depth == 0
    }

    /// `/code`, `/code on`, `/code off`.
    pub(crate) fn code_command(
        &mut self,
        args: &str,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> String {
        let enabled = match args {
            "" | "on" => true,
            "off" => false,
            _ => return "用法：/code 打开 Code Mode，/code off 关闭".into(),
        };
        if self.code_mode != enabled {
            self.code_mode = enabled;
            emit(ProgressEvent::CodeModeChanged { enabled });
        }
        if enabled {
            "已打开 Code Mode：模型可以写 JavaScript 批量调用工具和 MCP，中间结果不进入对话；写文件、执行命令仍逐次请求审批。/code off 关闭。".into()
        } else {
            "已关闭 Code Mode。".into()
        }
    }

    pub(crate) fn code_prompt(&self) -> &'static str {
        if self.code_mode_active() {
            CODE_GUIDANCE
        } else {
            ""
        }
    }

    /// Tools a script may call: what the model could call directly, minus
    /// conversation-level tools and anything plan mode forbids.
    fn code_catalog(&self) -> Vec<Value> {
        let mut definitions = if self.approvals.is_some() {
            self.tools.approval_definitions()
        } else {
            self.tools.definitions()
        };
        definitions.retain(|v| {
            let name = tool_name(v);
            !FORBIDDEN.contains(&name) && !self.blocked_by_plan_mode(name)
        });
        definitions
    }

    pub(crate) fn code_definition(&self) -> Value {
        let catalog = self.code_catalog();
        let mcp: Vec<&Value> = catalog
            .iter()
            .filter(|v| tool_name(v).starts_with("mcp__"))
            .collect();
        let mut description = format!(
            "Run a JavaScript program (QuickJS, ES2023; `await` and `return` work at top level). \
             The sandbox has no filesystem, network, timers or modules: every effect goes through tools. \
             `tools.NAME(args)` or `mako.call(NAME, args)` calls a tool synchronously and returns its result, \
             or throws ToolError (fields: tool, denied, cancelled). `mako.listTools(query?)` lists tools, \
             `mako.describe(NAME)` returns a tool's parameter schema. Use console.log for notes and `return` \
             a JSON-serializable value; only that and the logs come back to you. Every call has the same \
             permissions and user approvals as a direct call; after a denial, later write/shell calls in the \
             same script are refused, so stop and tell the user. Limits per run: 30 s CPU, {MAX_CALLS} tool calls, \
             64 MiB memory, {MAX_OUTPUT_CHARS} characters of logs and of result. Not callable from code: {}.",
            FORBIDDEN.join(", ")
        );
        if !mcp.is_empty() {
            description.push_str(
                "\nMCP tools (only callable from code; use mako.describe(name) for parameters):",
            );
            for v in mcp.iter().take(MAX_CATALOG) {
                let summary: String = v["function"]["description"]
                    .as_str()
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(80)
                    .collect();
                description.push_str(&format!("\n- {} — {summary}", tool_name(v)));
            }
            if mcp.len() > MAX_CATALOG {
                description.push_str(&format!(
                    "\n…and {} more; use mako.listTools(query).",
                    mcp.len() - MAX_CATALOG
                ));
            }
        }
        json!({"type":"function","function":{"name":CODE_TOOL,"description":description,"parameters":{"type":"object","properties":{"code":{"type":"string","minLength":1,"description":"JavaScript program body"}},"required":["code"],"additionalProperties":false}}})
    }

    pub(crate) async fn run_code(
        &self,
        call: &ToolCall,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Value {
        emit(ProgressEvent::ToolStarted {
            arguments: call.function.arguments.clone(),
            call_id: call.id.clone(),
            name: call.function.name.clone(),
        });
        let code = match parse_code(&call.function.arguments) {
            Ok(code) => code,
            Err(error) => return json!({"ok":false,"error":format!("{error:#}")}),
        };
        let catalog = self.code_catalog();
        let names: HashSet<String> = catalog.iter().map(|v| tool_name(v).to_owned()).collect();
        let catalog = serde_json::to_string(&catalog).unwrap_or_else(|_| "[]".into());
        let (sender, mut receiver) = tokio::sync::mpsc::channel::<Request>(1);
        let abort = Arc::new(AtomicBool::new(false));
        let worker = tokio::task::spawn_blocking({
            let abort = abort.clone();
            move || run_script(&code, &catalog, sender, abort)
        });
        let mut calls: Vec<Value> = Vec::new();
        let mut denied = false;
        loop {
            let request = tokio::select! {
                biased;
                _ = cancellation.cancelled(), if !abort.load(Ordering::Relaxed) => {
                    abort.store(true, Ordering::Relaxed);
                    continue;
                }
                request = receiver.recv() => request,
            };
            let Some((name, arguments, reply)) = request else {
                break;
            };
            let id = format!("{}{NESTED_MARK}{}", call.id, calls.len() + 1);
            let result = self
                .code_call(
                    &id,
                    calls.len() + 1,
                    &name,
                    arguments,
                    &names,
                    &mut denied,
                    cancellation,
                    emit,
                )
                .await;
            calls.push(json!({"tool":name,"ok":result["ok"] == true}));
            let _ = reply.send(result.to_string());
        }
        let outcome = match worker.await {
            Ok(outcome) => outcome,
            Err(error) => Outcome {
                value: Err(format!("脚本线程异常退出：{error}")),
                logs: String::new(),
            },
        };
        if cancellation.is_cancelled() {
            return json!({"ok":false,"cancelled":true,"error":"任务已取消；脚本已中止，已执行的工具调用可能已产生副作用。","logs":outcome.logs,"calls":calls});
        }
        match outcome.value {
            Ok(value) => {
                let mut result = json!({"logs":outcome.logs,"calls":calls});
                if value.chars().count() > MAX_OUTPUT_CHARS {
                    result["value"] = Value::String(truncate_chars(&value, MAX_OUTPUT_CHARS));
                    result["value_truncated"] = Value::Bool(true);
                } else {
                    result["value"] = serde_json::from_str(&value).unwrap_or(Value::String(value));
                }
                json!({"ok":true,"result":result})
            }
            Err(error) => {
                json!({"ok":false,"error":error,"logs":outcome.logs,"calls":calls})
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn code_call(
        &self,
        id: &str,
        number: usize,
        name: &str,
        arguments: String,
        names: &HashSet<String>,
        denied: &mut bool,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Value {
        let result = if number > MAX_CALLS {
            json!({"ok":false,"error":format!("单个脚本最多调用 {MAX_CALLS} 次工具")})
        } else if FORBIDDEN.contains(&name) {
            json!({"ok":false,"error":format!("{name} 不能在 execute_code 中调用，请直接调用")})
        } else if self.blocked_by_plan_mode(name) {
            json!({"ok":false,"denied":true,"error":"计划模式只允许只读工具；请先用 present_plan 提交计划，等待用户 /approve。"})
        } else if !names.contains(name) {
            json!({"ok":false,"error":format!("未知或当前不可用的工具：{name}；用 mako.listTools() 查看可用工具")})
        } else if *denied && self.tools.required_permission(name).is_some() {
            json!({"ok":false,"denied":true,"error":"本脚本中用户已拒绝过操作，后续需要权限的调用一律拒绝；请结束脚本并向用户说明，不要绕过。"})
        } else {
            let call = ToolCall {
                id: id.to_owned(),
                kind: "function".into(),
                function: FunctionCall {
                    name: name.to_owned(),
                    arguments,
                },
            };
            self.execute_tool_call(&call, cancellation, emit).await
        };
        if result["denied"] == true {
            *denied = true;
        }
        emit(ProgressEvent::ToolFinished {
            call_id: id.to_owned(),
            name: name.to_owned(),
            result: result.clone(),
        });
        result
    }
}

fn tool_name(definition: &Value) -> &str {
    definition["function"]["name"].as_str().unwrap_or_default()
}

fn parse_code(arguments: &str) -> Result<String> {
    let value: Value = serde_json::from_str(arguments).context("参数应为 {\"code\":\"...\"}")?;
    let code = value["code"].as_str().context("缺少 code")?;
    ensure!(!code.trim().is_empty(), "code 不能为空");
    ensure!(
        code.len() <= MAX_CODE_BYTES,
        "code 超过 {MAX_CODE_BYTES} 字节"
    );
    Ok(code.to_owned())
}

/// `SyntaxError: message` plus the stack, like the in-script error reports.
fn describe(error: rquickjs::CaughtError) -> String {
    if let rquickjs::CaughtError::Exception(exception) = &error {
        let name: String = exception.get("name").unwrap_or_else(|_| "Error".to_owned());
        let message = exception.message().unwrap_or_default();
        let stack = exception.stack().unwrap_or_default();
        return format!("{name}: {message}\n{stack}").trim_end().to_owned();
    }
    error.to_string()
}

fn truncate_chars(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    out.push_str(&format!("\n…[已截断，原长 {} 字符]", text.chars().count()));
    out
}

/// Runs on a blocking thread; tool calls are sent to the async side and awaited.
fn run_script(
    code: &str,
    catalog: &str,
    sender: tokio::sync::mpsc::Sender<Request>,
    abort: Arc<AtomicBool>,
) -> Outcome {
    let logs = Arc::new(Mutex::new(String::new()));
    let value = execute(code, catalog, sender, abort, logs.clone());
    let logs = std::mem::take(&mut *logs.lock().unwrap());
    Outcome { value, logs }
}

fn execute(
    code: &str,
    catalog: &str,
    sender: tokio::sync::mpsc::Sender<Request>,
    abort: Arc<AtomicBool>,
    logs: Arc<Mutex<String>>,
) -> std::result::Result<String, String> {
    let host_nanos = Arc::new(AtomicU64::new(0));
    let timed_out = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let runtime = Runtime::new().map_err(|e| format!("无法创建 JavaScript 运行时：{e}"))?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(STACK_LIMIT);
    runtime.set_interrupt_handler(Some(Box::new({
        let (abort, host_nanos, timed_out) = (abort.clone(), host_nanos.clone(), timed_out.clone());
        move || {
            if abort.load(Ordering::Relaxed) {
                return true;
            }
            let host = Duration::from_nanos(host_nanos.load(Ordering::Relaxed));
            if start.elapsed().saturating_sub(host) > CPU_LIMIT {
                timed_out.store(true, Ordering::Relaxed);
                return true;
            }
            false
        }
    })));
    let context =
        JsContext::full(&runtime).map_err(|e| format!("无法创建 JavaScript 上下文：{e}"))?;
    let result = context.with(|ctx| -> std::result::Result<String, String> {
        let globals = ctx.globals();
        let call = Function::new(ctx.clone(), {
            let host_nanos = host_nanos.clone();
            move |name: String, arguments: String| -> String {
                let started = Instant::now();
                let (reply, response) = std_mpsc::sync_channel(1);
                let result = if sender.blocking_send((name, arguments, reply)).is_ok() {
                    response.recv().ok()
                } else {
                    None
                };
                host_nanos.fetch_add(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
                result.unwrap_or_else(|| {
                    json!({"ok":false,"cancelled":true,"error":"任务已取消"}).to_string()
                })
            }
        })
        .map_err(|e| e.to_string())?;
        let log = Function::new(ctx.clone(), {
            let logs = logs.clone();
            move |line: String| {
                let mut logs = logs.lock().unwrap();
                let used = logs.chars().count();
                if used >= MAX_OUTPUT_CHARS {
                    return;
                }
                if !logs.is_empty() {
                    logs.push('\n');
                }
                let room = MAX_OUTPUT_CHARS.saturating_sub(used);
                if line.chars().count() > room {
                    logs.push_str(&line.chars().take(room).collect::<String>());
                    logs.push_str("\n…[日志已截断]");
                } else {
                    logs.push_str(&line);
                }
            }
        })
        .map_err(|e| e.to_string())?;
        globals.set("__mako_call", call).map_err(|e| e.to_string())?;
        globals.set("__mako_log", log).map_err(|e| e.to_string())?;
        globals
            .set("__mako_catalog", catalog)
            .map_err(|e| e.to_string())?;
        ctx.eval::<(), _>(PRELUDE)
            .catch(&ctx)
            .map_err(describe)?;
        // User code starts on line 1 so error line numbers match the model's code.
        let source = format!(
            "(async () => {{ try {{ return __mako_done(await (async () => {{ {code}\n}})()); }} catch (e) {{ return __mako_fail(e); }} }})()"
        );
        let promise: Promise = ctx
            .eval(source)
            .catch(&ctx)
            .map_err(describe)?;
        let reply: String = promise
            .finish()
            .catch(&ctx)
            .map_err(|e| {
                let text = describe(e);
                if text.contains("dead lock") || text.contains("WouldBlock") {
                    "脚本在等待一个永远不会完成的 Promise（沙箱里没有定时器和网络）".to_owned()
                } else {
                    text
                }
            })?;
        let reply: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
        if reply["ok"] == true {
            Ok(reply["value"].as_str().unwrap_or("null").to_owned())
        } else {
            Err(reply["error"].as_str().unwrap_or("脚本执行失败").to_owned())
        }
    });
    if abort.load(Ordering::Relaxed) {
        return Err("任务已取消，脚本已中止".into());
    }
    if timed_out.load(Ordering::Relaxed) {
        return Err(format!(
            "脚本 JavaScript 执行时间超过 {} 秒（不含工具调用），已中止",
            CPU_LIMIT.as_secs()
        ));
    }
    result.map_err(|error| {
        if error.contains("out of memory") {
            format!("脚本内存超过 {} MiB，已中止", MEMORY_LIMIT >> 20)
        } else {
            error
        }
    })
}
