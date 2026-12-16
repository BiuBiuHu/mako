use std::{
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};

mod changes;
mod finder;
pub use changes::FileChange;

const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_OUTPUT: usize = 32_000;
const PIPE_GRACE: Duration = Duration::from_secs(2);
/// Upper bound for one blocking `run_command`. Builds, test suites and model
/// training regularly take several minutes; anything longer should run in the
/// background (see docs/workspace-tools, §6.3).
pub const MAX_COMMAND_TIMEOUT_SECS: u64 = 600;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Permissions {
    pub write: bool,
    pub shell: bool,
    /// Tools from external MCP servers (they can act outside the workspace).
    #[serde(default)]
    pub mcp: bool,
    /// Built-in internet access: web_fetch and web_search (see docs/web-search).
    #[serde(default)]
    pub web: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    Write,
    Shell,
    Mcp,
    Web,
}

impl Permissions {
    pub fn allows(self, permission: PermissionKind) -> bool {
        match permission {
            PermissionKind::Write => self.write,
            PermissionKind::Shell => self.shell,
            PermissionKind::Mcp => self.mcp,
            PermissionKind::Web => self.web,
        }
    }
    pub fn grant(&mut self, permission: PermissionKind) {
        match permission {
            PermissionKind::Write => self.write = true,
            PermissionKind::Shell => self.shell = true,
            PermissionKind::Mcp => self.mcp = true,
            PermissionKind::Web => self.web = true,
        }
    }
}

/// Runtime-facing contract. Custom tool collections need no terminal or UI code.
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    fn root(&self) -> &Path;
    fn permissions(&self) -> Permissions;
    fn definitions(&self) -> Vec<Value>;
    async fn execute(&self, name: &str, arguments: &str) -> Value;
    /// Tools that opt into host approval must declare their required capability.
    fn required_permission(&self, _name: &str) -> Option<PermissionKind> {
        None
    }
    fn approval_definitions(&self) -> Vec<Value> {
        self.definitions()
    }
    /// Optional local review state. Custom executors need not support file undo.
    fn prepare_change(&self, _name: &str, _arguments: &str) -> Result<Option<FileChange>> {
        Ok(None)
    }
    /// Called only after the runtime has approved this exact invocation.
    async fn execute_approved(&self, name: &str, arguments: &str) -> Value {
        self.execute(name, arguments).await
    }
    /// Awaited before each run, e.g. until MCP servers finished connecting.
    async fn prepare(&self) {}
    /// The MCP connections behind this executor, for host status and trust commands.
    fn mcp(&self) -> Option<std::sync::Arc<crate::mcp::McpHub>> {
        None
    }
    /// The web_search backend, when this executor includes the web tools.
    fn web_search_status(&self) -> Option<crate::web::SearchStatus> {
        None
    }
}

#[async_trait]
impl ToolExecutor for WorkspaceTools {
    fn root(&self) -> &Path {
        self.root()
    }
    fn permissions(&self) -> Permissions {
        self.permissions
    }
    fn definitions(&self) -> Vec<Value> {
        self.definitions()
    }
    async fn execute(&self, name: &str, arguments: &str) -> Value {
        self.execute(name, arguments).await
    }
    fn prepare_change(&self, name: &str, arguments: &str) -> Result<Option<FileChange>> {
        FileChange::prepare(self, name, arguments)
    }
    fn required_permission(&self, name: &str) -> Option<PermissionKind> {
        match name {
            "write_file" | "edit_file" => Some(PermissionKind::Write),
            "run_command" => Some(PermissionKind::Shell),
            _ => None,
        }
    }
    fn approval_definitions(&self) -> Vec<Value> {
        Self {
            root: self.root.clone(),
            permissions: Permissions {
                write: true,
                shell: true,
                mcp: false,
                web: false,
            },
        }
        .definitions()
    }
    async fn execute_approved(&self, name: &str, arguments: &str) -> Value {
        let mut permissions = self.permissions;
        if let Some(kind) = self.required_permission(name) {
            permissions.grant(kind);
        }
        Self {
            root: self.root.clone(),
            permissions,
        }
        .execute(name, arguments)
        .await
    }
}

pub struct WorkspaceTools {
    root: PathBuf,
    pub permissions: Permissions,
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.into();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[输出已截断]", &s[..end])
}

fn schema(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({"type":"function","function":{"name":name,"description":description,"parameters":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}})
}

impl WorkspaceTools {
    pub fn new(root: &Path, permissions: Permissions) -> Result<Self> {
        let root = root.canonicalize().context("工作目录不存在")?;
        ensure!(root.is_dir(), "工作目录必须是目录");
        Ok(Self { root, permissions })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn validate_config_path(&self, path: &str) -> Result<PathBuf> {
        self.resolve(path, true)
    }
    pub fn read_config_text(&self, path: &str) -> Result<String> {
        self.read_text(&self.resolve(path, false)?)
    }

    pub fn definitions(&self) -> Vec<Value> {
        let mut tools = vec![
            schema(
                "list_files",
                "List workspace files, respecting .gitignore and skipping hidden files and symbolic links. Paths are relative to workspace.",
                json!({"path":{"type":"string"},"max_depth":{"type":"integer","minimum":1,"maximum":20}}),
                &["path"],
            ),
            schema(
                "read_file",
                "Read UTF-8 text with line numbers. start_line is 1-based; max_lines <= 400. All paths must be relative to workspace.",
                json!({"path":{"type":"string"},"start_line":{"type":"integer","minimum":1},"max_lines":{"type":"integer","minimum":1,"maximum":400}}),
                &["path"],
            ),
        ];
        // `grep` supersedes the literal-only `search`, which stays executable for compatibility.
        tools.extend(finder::definitions());
        if self.permissions.write {
            tools.push(schema("write_file", "Create or replace a UTF-8 file atomically. Read existing files first. Creates missing parent directories.", json!({"path":{"type":"string"},"content":{"type":"string"}}), &["path","content"]));
            tools.push(schema("edit_file", "Replace exactly one occurrence of old_text with new_text. Fails if old_text is absent, empty or ambiguous. Read the file first.", json!({"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"}}), &["path","old_text","new_text"]));
        }
        if self.permissions.shell {
            tools.push(schema("run_command", "Run a shell command in the workspace. timeout_secs: 1..=600 (default 30); raise it for builds, installs and tests. For work that may take longer, start it in the background with its output redirected to a file, e.g. `nohup make > build.log 2>&1 &`, then poll the log in later calls: background processes that do not hold this command's output keep running after it returns (also after a timeout of a later call). On timeout the command and its process group are killed. Output is bounded. This grants full user-level execution, not filesystem isolation.", json!({"command":{"type":"string"},"timeout_secs":{"type":"integer","minimum":1,"maximum":MAX_COMMAND_TIMEOUT_SECS}}), &["command"]));
        }
        tools
    }

    // This is path validation for a trusted, non-concurrently-mutated workspace,
    // not an OS sandbox. Reject symlinks instead of following them.
    fn resolve(&self, path: &str, writing: bool) -> Result<PathBuf> {
        resolve_in(&self.root, path, writing)
    }

    fn read_text(&self, path: &Path) -> Result<String> {
        ensure!(
            std::fs::symlink_metadata(path)?.file_type().is_file(),
            "只支持普通文件"
        );
        let file =
            std::fs::File::open(path).with_context(|| format!("无法读取 {}", path.display()))?;
        ensure!(file.metadata()?.is_file(), "只支持普通文件");
        ensure!(file.metadata()?.len() <= MAX_FILE, "文件超过 2 MiB");
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_FILE, "文件超过 2 MiB");
        String::from_utf8(bytes).context("文件不是 UTF-8 文本")
    }

    fn write_text(&self, path: &Path, content: &str) -> Result<()> {
        ensure!(content.len() as u64 <= MAX_FILE, "写入内容超过 2 MiB");
        let old_metadata = std::fs::metadata(path).ok();
        if let Some(metadata) = &old_metadata {
            ensure!(metadata.is_file(), "目标必须是普通文件");
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                ensure!(metadata.nlink() == 1, "禁止修改硬链接文件");
            }
        }
        let parent = path.parent().context("路径没有父目录")?;
        std::fs::create_dir_all(parent)?;
        // New files get 0o666 filtered by the process umask, like any ordinary file
        // creation; NamedTempFile's private 0o600 default would otherwise leak through.
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o666));
        }
        let mut temp = builder.tempfile_in(parent)?;
        temp.write_all(content.as_bytes())?;
        if let Some(metadata) = old_metadata {
            temp.as_file().set_permissions(metadata.permissions())?;
        }
        temp.as_file().sync_all()?;
        temp.persist(path).context("原子写入失败")?;
        Ok(())
    }

    fn walk(&self, base: &Path, depth: usize) -> ignore::Walk {
        let mut builder = WalkBuilder::new(base);
        builder
            .max_depth(Some(depth))
            .follow_links(false)
            .max_filesize(Some(MAX_FILE))
            .require_git(false);
        builder.filter_entry(|entry| {
            !matches!(
                entry.file_name().to_str(),
                Some(".git" | "target" | "node_modules")
            )
        });
        builder.build()
    }

    pub async fn execute(&self, name: &str, arguments: &str) -> Value {
        let result = match name {
            // Large walks run off the async workers so cancellation stays responsive.
            "grep" | "glob" => {
                let tools = Self {
                    root: self.root.clone(),
                    permissions: self.permissions,
                };
                let (name, arguments) = (name.to_owned(), arguments.to_owned());
                tokio::task::spawn_blocking(move || {
                    if name == "grep" {
                        tools.grep(&arguments)
                    } else {
                        tools.glob(&arguments)
                    }
                })
                .await
                .unwrap_or_else(|error| Err(anyhow::anyhow!("搜索任务异常终止：{error}")))
            }
            _ => self.execute_inner(name, arguments).await,
        };
        match result {
            Ok(value) => json!({"ok": true, "result": value}),
            Err(error) => json!({"ok": false, "error": truncate(&format!("{error:#}"), 2000)}),
        }
    }

    async fn execute_inner(&self, name: &str, arguments: &str) -> Result<Value> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct List {
            path: String,
            max_depth: Option<usize>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct ReadArgs {
            path: String,
            start_line: Option<usize>,
            max_lines: Option<usize>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Search {
            path: String,
            query: String,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct WriteArgs {
            path: String,
            content: String,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Edit {
            path: String,
            old_text: String,
            new_text: String,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Run {
            command: String,
            timeout_secs: Option<u64>,
        }
        match name {
            "list_files" => {
                let args: List = serde_json::from_str(arguments)?;
                let base = self.resolve(&args.path, false)?;
                ensure!(base.exists(), "目录不存在");
                let depth = args.max_depth.unwrap_or(8);
                ensure!((1..=20).contains(&depth), "max_depth 应为 1..=20");
                let mut files = vec![];
                let mut scanned = 0usize;
                let mut skipped = 0usize;
                let mut truncated = false;
                for entry in self.walk(&base, depth) {
                    scanned += 1;
                    // One unreadable directory entry must not hide the rest of the listing.
                    let Ok(entry) = entry else {
                        skipped += 1;
                        continue;
                    };
                    if entry.file_type().is_some_and(|t| t.is_file()) {
                        files.push(
                            entry
                                .path()
                                .strip_prefix(&self.root)?
                                .to_string_lossy()
                                .to_string(),
                        );
                    }
                    if files.len() >= 500 || scanned >= 10_000 {
                        truncated = true;
                        break;
                    }
                }
                files.sort();
                Ok(json!({"files":files,"truncated":truncated,"skipped":skipped}))
            }
            "read_file" => {
                let args: ReadArgs = serde_json::from_str(arguments)?;
                let path = self.resolve(&args.path, false)?;
                let text = self.read_text(&path)?;
                let start = args.start_line.unwrap_or(1);
                let max = args.max_lines.unwrap_or(200);
                ensure!(
                    start >= 1 && (1..=400).contains(&max),
                    "start_line >= 1 且 max_lines 应为 1..=400"
                );
                let lines: Vec<_> = text
                    .lines()
                    .enumerate()
                    .skip(start - 1)
                    .take(max)
                    .map(|(i, line)| format!("{}: {}", i + 1, line))
                    .collect();
                let output = lines.join("\n");
                Ok(
                    json!({"text":truncate(&output,MAX_OUTPUT),"total_lines":text.lines().count(),"truncated": output.len() > MAX_OUTPUT || text.lines().count() > start.saturating_sub(1).saturating_add(max)}),
                )
            }
            "search" => {
                let args: Search = serde_json::from_str(arguments)?;
                ensure!(!args.query.is_empty(), "query 不能为空");
                let base = self.resolve(&args.path, false)?;
                ensure!(base.exists(), "搜索路径不存在");
                let mut matches = vec![];
                let mut scanned = 0usize;
                let mut bytes = 0u64;
                let mut truncated = false;
                let mut skipped = 0usize;
                'files: for entry in self.walk(&base, 20) {
                    let Ok(entry) = entry else {
                        skipped += 1;
                        continue;
                    };
                    scanned += 1;
                    if scanned > 10_000 {
                        truncated = true;
                        break;
                    }
                    if !entry.file_type().is_some_and(|t| t.is_file()) {
                        continue;
                    }
                    // Revalidate explicit paths so even a symlink supplied as walker root is rejected.
                    // Skip entries that cannot be revalidated (non-UTF-8 names, races,
                    // permission errors) instead of failing the whole search.
                    let Some(relative) = entry
                        .path()
                        .strip_prefix(&self.root)
                        .ok()
                        .and_then(|p| p.to_str())
                        .map(str::to_owned)
                    else {
                        skipped += 1;
                        continue;
                    };
                    let Ok(path) = self.resolve(&relative, false) else {
                        skipped += 1;
                        continue;
                    };
                    let Ok(metadata) = std::fs::metadata(&path) else {
                        skipped += 1;
                        continue;
                    };
                    bytes += metadata.len();
                    if bytes > 32 * 1024 * 1024 {
                        truncated = true;
                        break;
                    }
                    let Ok(text) = self.read_text(&path) else {
                        continue;
                    };
                    for (line, value) in text.lines().enumerate() {
                        if value.contains(&args.query) {
                            matches.push(
                                json!({"path":relative,"line":line+1,"text":truncate(value,300)}),
                            );
                            if matches.len() >= 100 {
                                truncated = true;
                                break 'files;
                            }
                        }
                    }
                }
                Ok(json!({"matches": matches, "truncated": truncated, "skipped": skipped}))
            }
            "write_file" => {
                ensure!(self.permissions.write, "写入未授权，请使用 --allow-write");
                let args: WriteArgs = serde_json::from_str(arguments)?;
                let path = self.resolve(&args.path, true)?;
                self.write_text(&path, &args.content)?;
                Ok(json!({"path":args.path,"bytes":args.content.len()}))
            }
            "edit_file" => {
                ensure!(self.permissions.write, "写入未授权，请使用 --allow-write");
                let args: Edit = serde_json::from_str(arguments)?;
                ensure!(!args.old_text.is_empty(), "old_text 不能为空");
                let path = self.resolve(&args.path, true)?;
                let original = self.read_text(&path)?;
                ensure!(
                    original.matches(&args.old_text).count() == 1,
                    "old_text 必须恰好匹配一次，请增加上下文后重试"
                );
                let updated = original.replacen(&args.old_text, &args.new_text, 1);
                self.write_text(&path, &updated)?;
                Ok(json!({"path":args.path,"bytes":updated.len()}))
            }
            "run_command" => {
                ensure!(
                    self.permissions.shell,
                    "命令执行未授权，请使用 --allow-shell"
                );
                let args: Run = serde_json::from_str(arguments)?;
                ensure!(!args.command.trim().is_empty(), "command 不能为空");
                let secs = args.timeout_secs.unwrap_or(30);
                ensure!(
                    (1..=MAX_COMMAND_TIMEOUT_SECS).contains(&secs),
                    "timeout_secs 应为 1..={MAX_COMMAND_TIMEOUT_SECS}；更久的任务请用 nohup ... > log 2>&1 & 放到后台"
                );
                self.run_command(&args.command, secs).await
            }
            _ => bail!("未知工具: {name}"),
        }
    }

    async fn run_command(&self, script: &str, secs: u64) -> Result<Value> {
        let mut command =
            tokio::process::Command::new(if cfg!(windows) { "cmd" } else { "/bin/sh" });
        command
            .arg(if cfg!(windows) { "/C" } else { "-c" })
            .arg(script)
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(not(windows))]
        let mut child = command.spawn().context("无法启动命令")?;
        #[cfg(windows)]
        let mut child = {
            use process_wrap::tokio::{JobObject, KillOnDrop, TokioCommandWrap};
            let mut wrapped = TokioCommandWrap::from(command);
            wrapped.wrap(KillOnDrop).wrap(JobObject);
            wrapped.spawn().context("无法启动 Windows 命令作业")?
        };
        #[cfg(unix)]
        let group = ProcessGroup(child.id().context("进程没有 PID")? as i32);
        #[cfg(windows)]
        let native_child = child.inner_mut();
        #[cfg(not(windows))]
        let native_child = &mut child;
        let stdout = native_child.stdout.take().context("无 stdout")?;
        let stderr = native_child.stderr.take().context("无 stderr")?;
        let mut outputs =
            tokio::spawn(async move { tokio::try_join!(capture(stdout), capture(stderr)) });
        let status = tokio::time::timeout(Duration::from_secs(secs), native_child.wait()).await;
        let status = match status {
            Ok(status) => Some(status?),
            Err(_) => None,
        };
        // When the shell has exited, background processes it started may still hold the
        // pipes open. Give them a short grace period, then end the whole process group or
        // job so a finished command is not reported as timed out. On timeout, end it now.
        let grace = if status.is_some() {
            PIPE_GRACE
        } else {
            Duration::ZERO
        };
        let mut background_terminated = false;
        let joined = match tokio::time::timeout(grace, &mut outputs).await {
            Ok(joined) => Some(joined),
            Err(_) => {
                background_terminated = status.is_some();
                #[cfg(unix)]
                group.kill();
                #[cfg(windows)]
                {
                    let _ = child.start_kill();
                    let _ = child.inner_mut().kill().await;
                }
                #[cfg(not(windows))]
                let _ = child.kill().await;
                match tokio::time::timeout(PIPE_GRACE, &mut outputs).await {
                    Ok(joined) => Some(joined),
                    Err(_) => {
                        outputs.abort();
                        None
                    }
                }
            }
        };
        // The shell exited and every process still alive has let go of our
        // pipes: those are deliberate background jobs (`nohup cmd > log &`,
        // daemons). Leave them running instead of killing the group on drop.
        // Timeouts, cancellation (the future is dropped before this point) and
        // pipe holders above still end the whole group.
        #[cfg(unix)]
        if status.is_some() && !background_terminated {
            group.release();
        }
        let (stdout, stderr) = match joined {
            Some(joined) => joined??,
            None => (String::new(), "[无法读取剩余输出]".to_owned()),
        };
        match status {
            Some(status) => {
                let mut result = json!({"exit_code":status.code(),"timed_out":false,"stdout":stdout,"stderr":stderr});
                if background_terminated {
                    result["note"] = json!(
                        "命令已结束；仍占用输出的后台进程已被终止。要让后台任务继续运行，请把它的输出重定向到文件，例如 nohup cmd > cmd.log 2>&1 &"
                    );
                }
                Ok(result)
            }
            None => Ok(
                json!({"exit_code":null,"timed_out":true,"stdout":stdout,"stderr":stderr,"error":format!("命令超过 {secs} 秒，已终止（含其子进程）。耗时更久的任务请调大 timeout_secs（最多 {MAX_COMMAND_TIMEOUT_SECS}），或用 nohup cmd > cmd.log 2>&1 & 放到后台再轮询日志") }),
            ),
        }
    }
}

/// Matches `.git` the way case-insensitive (macOS, Windows) file systems do, including
/// Windows' trailing dot/space trimming, alternate data streams and the 8.3 short name.
/// Workspace path validation shared by file tools and `view_image`.
pub fn resolve_in(root: &Path, path: &str, writing: bool) -> Result<PathBuf> {
    let mut relative = Path::new(path);
    if relative.is_absolute() {
        // Models often pass absolute paths taken from the task text or from
        // command output (`/app/src/main.c`). Inside the workspace they name the
        // same file as the relative form, so accept them; everything outside
        // stays off limits for file tools. See docs/articles/06.
        relative = relative.strip_prefix(root).map_err(|_| {
            anyhow::anyhow!(
                "绝对路径必须位于工作区 {} 内；工作区外的文件请用 run_command 读写",
                root.display()
            )
        })?;
    }
    let mut result = root.to_path_buf();
    for component in relative.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => {
                if writing {
                    ensure!(!is_git_dir_name(part), "禁止修改 .git");
                }
                result.push(part);
                match std::fs::symlink_metadata(&result) {
                    Ok(metadata) => {
                        ensure!(!metadata.file_type().is_symlink(), "禁止符号链接路径")
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            _ => bail!("路径不能包含 .. 或根目录"),
        }
    }
    ensure!(result.starts_with(root), "路径越出工作目录");
    Ok(result)
}

fn is_git_dir_name(part: &std::ffi::OsStr) -> bool {
    let Some(name) = part.to_str() else {
        return false;
    };
    let name = name.split(':').next().unwrap_or(name);
    let name = name.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    name == ".git" || name == "git~1"
}

pub(crate) async fn capture(mut reader: impl AsyncRead + Unpin) -> std::io::Result<String> {
    let mut output = Vec::new();
    let mut buffer = [0; 8192];
    let mut truncated = false;
    loop {
        let n = reader.read(&mut buffer).await?;
        if n == 0 {
            break;
        }
        let keep = n.min(MAX_OUTPUT.saturating_sub(output.len()));
        output.extend_from_slice(&buffer[..keep]);
        truncated |= keep < n;
    }
    let mut text = String::from_utf8_lossy(&output).into_owned();
    if truncated {
        text.push_str("\n[输出已截断]");
    }
    Ok(text)
}

#[cfg(unix)]
pub(crate) struct ProcessGroup(pub(crate) i32);
#[cfg(unix)]
impl ProcessGroup {
    /// Stop owning the group: dropping it no longer kills the processes.
    pub(crate) fn release(self) {
        std::mem::forget(self);
    }

    pub(crate) fn kill(&self) {
        // Only this child's dedicated process group is targeted.
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
    }
}
#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.kill();
    }
}
