# Runtime 子进程 JSONL 协议 v1

`mako serve` 是供 MyGo 等本机宿主使用的无界面执行入口。每个子进程有一个 Runtime 和一份会话，API Key 优先通过环境变量传入，也可读取 TUI 在系统凭证库保存的同厂商、同 endpoint 条目。命令与事件使用 UTF-8 JSON，一行一个对象。stdout 仅输出协议，诊断信息使用 stderr。

```sh
mako serve --workspace /absolute/path/to/repo --allow-write \
  --session /absolute/path/to/gui.session.json
```

默认由启动参数预授权；需要交互审批时使用 `serve --ask-permissions`，客户端必须响应下述 `approve` 命令，否则任务保持等待。`--allow-shell` 仍是完整用户级命令执行。`--allow-mcp` 预授权 MCP 外部工具（见 [MCP 服务器](mcp.md)）。此接口不提供网络监听、多用户隔离或认证；由父进程持有私有 stdin/stdout。

## 启动握手

```json
{"type":"ready","protocol_version":1,"snapshot":{"status":"idle","run_id":0,"sequence":0,"last_result":null,"last_error":null}}
```

启动配置或凭证缺失时，进程退出并在 stderr 给出错误，不发送 ready。宿主应先等待 ready 并检查版本，再启用发送按钮。

## 请求和响应

请求使用 1–128 字节的非空字符串 `id`。请求行最长 1,000,000 字节；超长或无效 UTF-8 终止连接并触发 Runtime 清理。普通 JSON/命令格式错误返回失败响应，连接继续使用。宿主应自行使用唯一请求 ID 配对，服务端不提供重复请求去重。

提交任务：

```json
{"id":"req-1","command":{"type":"submit","prompt":"分析项目结构"}}
```

```json
{"type":"response","id":"req-1","ok":true,"result":{"type":"started","run_id":1}}
```

同一 Runtime 已有任务时，新提交返回 `ok:false`。宿主可以继续编辑输入，在当前任务结束后再发下一条。

取消：

```json
{"id":"req-2","command":{"type":"cancel","run_id":1}}
```

```json
{"type":"response","id":"req-2","ok":true,"result":{"type":"cancellation_requested","accepted":true}}
```

这是取消请求的确认。宿主仍需等待该 run_id 的终止事件。旧任务或已终止任务的取消返回 `accepted:false`。

读取当前状态：

```json
{"id":"req-3","command":{"type":"snapshot"}}
```

响应的 `result` 形状为 `{"type":"snapshot","snapshot":{...}}`。

停止子进程：

```json
{"id":"req-4","command":{"type":"shutdown"}}
```

清理完成后响应 `{"type":"response","id":"req-4","ok":true,"result":{"type":"stopped"}}`，再输出尚未发送的终止事件并退出。stdin EOF 也会取消任务、保存会话并关闭 Runtime。已发生的副作用不回滚。

## 交互审批（可选能力）

启用 `--ask-permissions` 后，写文件和命令调用在实际执行前产生 `progress` / `approval_requested` 事件，其 `request` 包含 `run_id`、递增的 `approval_id`、`call_id`、`tool_name`、`workspace`、`permission`（`write` / `shell` / `mcp`）以及原始完整 `arguments` JSON 字符串。宿主显示实际参数与授权范围，再提交用户决定；聊天文字不能授权。

```json
{"id":"approve-1","command":{"type":"approve","run_id":1,"approval_id":1,"decision":"allow_once"}}
```

决定可为 `allow_once`（仅此调用）、`allow_session`（本 Runtime 生命周期内所有同类操作）或 `deny`。响应 `result` 为 `{"type":"approval_submitted","accepted":true}`；旧 run/id、重复答复、已取消或关闭的请求返回 `accepted:false`。之后产生 `approval_resolved`，携带 `approval_id` 和 `decision`，取消时 decision 为 null。授权确认和工具完成是不同事件，宿主仍需等待任务终态。

`snapshot` 新增 `approvals_enabled`、`permissions`（write/shell/mcp 当前会话权限）与 `pending_approval`（同完整 request 或 null），供滞后/断线状态恢复；客户端不可仅依赖广播事件渲染审批。权限不写入会话文件，重启后失效。拒绝不会执行工具，同一任务内相同工具及相同参数不重复询问；新任务可以再次申请。取消、stdin EOF、shutdown 都会解除审批等待并补齐工具结果配对。

该扩展保持协议 v1 的默认非交互行为；旧客户端继续默认启动，新客户端显式启用能力。此边界是可信本机父进程的能力控制，持有 stdio 即可回答审批；不提供网络认证或 OS 沙箱。自定义 ToolExecutor 要参与审批需实现 required_permission、approval_definitions 和 execute_approved；默认实现沿用原有工具行为。

## 事件

```json
{"type":"event","event":{"sequence":1,"run_id":1,"event":{"type":"started","prompt":"分析项目结构"}}}
{"type":"event","event":{"sequence":2,"run_id":1,"event":{"type":"progress","event":{"type":"step_started","step":1}}}}
{"type":"event","event":{"sequence":3,"run_id":1,"event":{"type":"progress","event":{"type":"tool_started","call_id":"call-1","name":"list_files"}}}}
{"type":"event","event":{"sequence":4,"run_id":1,"event":{"type":"progress","event":{"type":"tool_finished","call_id":"call-1","name":"list_files","result":{"ok":true,"result":{"files":["Cargo.toml"],"truncated":false}}}}}}
{"type":"event","event":{"sequence":5,"run_id":1,"event":{"type":"completed","result":{"text":"项目结构分析完成","steps":2,"usage":[]}}}}
```

上下文被压缩时（自动触发或 `/compact [重点]`）产生 `progress` / `context_compacted` 事件，`report` 包含 `before_tokens`、`after_tokens`（估算值）、`pruned_tool_results`、`summarized_messages` 和 `manual`。这是新增事件，`protocol_version` 仍为 1，宿主应忽略不认识的事件类型。提交 `{"type":"submit","prompt":"/compact 重点"}` 即可手动压缩，结果文本在 `completed` 中返回。

待办与计划模式（同样是新增事件，`protocol_version` 仍为 1）：

- `progress` / `todos_updated`：`todos` 是完整清单，每项为 `{"content":"…","status":"pending|in_progress|completed"}`。
- `progress` / `plan_mode_changed`：`enabled` 为布尔值。
- `progress` / `plan_proposed`：`plan` 为计划正文；随后的 `completed` 中 `result.text` 也是同一份计划。

用 `submit` 提交 `/plan`、`/plan 任务`、`/plan off`、`/approve [补充说明]` 控制计划模式。`/plan`、`/plan off` 以及不在计划模式时的 `/approve` 不调用模型，直接以 `steps: 0` 的 `completed` 返回说明文字。

运行中插话：任务执行期间可发送 `{"id":"req-3","command":{"type":"steer","run_id":1,"prompt":"也检查 README"}}`，响应 `{"type":"steering_queued"}`。消息在下一个步骤边界（下一次调用模型前）作为用户消息加入对话；如果模型此时已给出最终回答，任务会多跑一轮来回应。`run_id` 必须是正在执行的任务，每个任务最多排队 8 条、每条 16 KiB。相关事件：`progress` / `steering_queued {text}`、`steering_delivered {text}`；任务结束时仍未送达的消息以 `steering_dropped {texts}` 交还宿主（在终止事件之前发出）。新增命令与事件，`protocol_version` 仍为 1。

图片输入：`submit` 可带可选字段 `images`（图片文件路径数组，绝对路径或相对工作区），例如 `{"type":"submit","prompt":"这个报错是什么意思","images":["shot.png"]}`。当前模型不支持图片、文件不存在或不是 PNG / JPEG / GIF / WebP、单张超过 5 MiB、超过 8 张时直接返回错误，不启动任务。`started` 事件的 `prompt` 末尾会附上 `[图片] 名称 大小` 行；快照新增 `supports_images`。会话 JSON 的用户消息里用 `mako_images` 字段保存图片引用，图片字节在 `.mako/images/`。新增字段，`protocol_version` 仍为 1。详见 [图片输入技术方案](image-input/04-engineering/technical-design.md)。

用 `submit` 提交 `/code` 或 `/code off` 切换 Code Mode，也可用 `serve --code-mode` 启动。快照的 `code_mode` 字段表示当前状态，切换时发送 `code_mode_changed` 进度事件。脚本中的工具调用与直接调用共用审批和团队文件占用检查。

目标模式（`/goal`）：用类型化命令 `{"type":"goal","action":{...}}` 控制，`action.kind` 为 `set`（带 `objective`，可选 `limits: {"max_turns":N,"token_budget":N}`）、`resume`（可选 `limits`）、`pause`、`clear`、`status`。`set` / `resume` 响应 `started {run_id}`，整个目标（多轮）是同一个 run；`pause` 在当前轮结束后生效，`cancel` 立即中断并把目标置为 `paused`；`status` 响应 `{"type":"goal","goal":{...}|null}`。事件：`progress` / `goal_updated {goal}`（每轮开始、状态变化、清除时 `goal` 为 null）、`progress` / `goal_turn_finished {turn,text}`（某轮结束且目标继续时）。快照和 `completed.result` 新增可选字段 `goal`，字段为 `objective`、`status`（`active|paused|complete|blocked|budget_limited`）、`turns`、`total_turns`、`max_turns`、`tokens_used`、`token_budget`、`elapsed_secs`、`note`。`submit` 提交 `/goal …` 文本不会被解析，只是普通消息。新增命令与事件，`protocol_version` 仍为 1。详见 [目标模式技术方案](goal-mode/04-engineering/technical-design.md)。

上下文占用：`{"id":"req-4","command":{"type":"context"}}` 返回 `{"type":"context","usage":{...}}`，字段包括 `estimated_tokens`（与自动压缩判断相同的数字）、`max_tokens`、`compact_at`、`provider_prompt_tokens`（厂商上次报告，可能为 null）、分项估算 `system_tokens` / `tool_definition_tokens` / `user_tokens` / `assistant_tokens` / `tool_result_tokens`、`messages`，以及最多 5 条 `largest_tool_results {name, summary, tokens}`。`cache` 是提示词缓存统计（见 [cache-hit-rate](cache-hit-rate/04-engineering/technical-design.md)）：`last`（上一次请求的 `{prompt_tokens, cached_tokens, cache_write_tokens}`，厂商没报告缓存字段时为 null）、`requests`（报告过缓存字段的请求数）和累计的 `prompt_tokens` / `cached_tokens` / `cache_write_tokens`。运行中每次模型返回和自动压缩后产生 `progress` / `context_usage {usage}` 事件；快照新增可选字段 `context`。任务运行中 `context` 命令返回最近一次的值。

团队模式（agent team，新增命令文本、事件与快照字段，`protocol_version` 仍为 1）：用 `submit` 提交 `/team`、`/team 任务`、`/team status`、`/team off`；`serve --team` 启动即开启。`/team`、`/team off`、`/team status` 不调用模型，以 `steps: 0` 的 `completed` 返回说明文字。事件：`progress` / `team_mode_changed {enabled}`；`team_updated {team}`（完整团队状态：`members[] {name, agent?, status: idle|working|stopped}`、`tasks[] {id, title, details?, status, assignee?, depends_on?}`）；`team_message {from, to, text}`（成员消息，`to` 为 `lead` 的是队友汇报）；`teammate_activity {name, text}`（队友工具活动）。队友的审批请求照常以 `approval_requested` 发出，`request.actor` 为队友名；多个队友的审批排队，任一时刻最多一个待处理。快照新增 `team_mode` 与 `team`。详见 [Agent Team 技术方案](agent-team/04-engineering/technical-design.md)。

下一句建议（新增事件与快照字段，`protocol_version` 仍为 1）：宿主调用 `RuntimeHandle::set_prompt_suggestions(true)` 后，每个普通任务 `completed` 之后 Runtime 可能再发一条 `{"type":"prompt_suggestion","text":"运行测试确认一下","usage":{...}}`，`text` 是模型预测的用户下一句话，`usage` 是这次额外请求的用量。新任务开始、切换会话或模型时，未完成的建议会被丢弃，不会再发出。快照新增 `prompt_suggestions`（是否开启）。`serve` 默认关闭，JSONL v1 暂无开关命令。详见 [下一句建议技术方案](prompt-suggestion/04-engineering/technical-design.md)。

终止类型为 `completed`、`failed`、`cancelled`；Runtime 关闭时还有 `closed` 事件。终止事件只表示任务生命周期，工具执行成功或命令退出码应读取 `tool_finished.result`。模型 token 级文本增量尚未实现。

事件和请求响应可能交错；用请求 id 配对响应，用 run_id 归属任务，不要假设二者的固定先后。`sequence` 在一个子进程内递增，进程重启后从头开始。

事件广播缓冲区为 1024 条（团队模式下多个队友会同时产生事件）。读取落后时，服务端发出：

```json
{"type":"snapshot","reason":"lagged","skipped":12,"snapshot":{"status":"completed","run_id":1,"sequence":300,"last_result":{"text":"完成","steps":30,"usage":[]},"last_error":null}}
```

宿主应以快照同步状态。它不恢复丢失的工具日志。snapshot/事件带有序列号；收到快照后，可以忽略序列号不大于快照 sequence 的旧事件。终止结果也可主动请求 snapshot 获取。

## MyGo 宿主实现约定

1. Go 使用 `exec.Command` 的参数数组启动 `mako serve`，不要拼接 shell 字符串。工作区、预授权权限和会话在启动参数中指定；交互宿主使用 --ask-permissions 并处理审批请求。
2. API Key 通过子进程环境变量传入，不放到命令行参数或消息日志里。
3. stdout 解码、stderr 排空都放在独立 goroutine。使用 `json.Decoder` 或配置足够大行缓冲的 Scanner；默认 Scanner 64 KiB 上限可能截断合法工具结果。
4. 使用串行写入队列或互斥锁保护 stdin，避免并发 JSON 写入交叉。不要在 MyGo UI 线程阻塞等待模型。
5. 根据 ready/response/event/snapshot 分类。运行时禁用重复提交，保留编辑能力；使用 run_id 发送取消。
6. 通过 MyGo 主线程调度机制更新 UI。Rust Runtime 不操作 Go UI 状态。
7. 退出时发送 shutdown，持续读取两条输出流直到进程退出；异常情况下可关闭 stdin，必要时最后终止子进程。重新启动后使用原工作区和 `--session ... --resume` 恢复。

`RuntimeCommand`、`RuntimeReply`、`EventEnvelope` 的 Rust 类型位于 `crates/mako-runtime/src/events.rs`，这是协议的代码依据。协议有新增字段时宿主应允许不认识的输出字段；遇到不支持的 protocol_version 应明确拒绝连接。

## 模型身份兼容性

快照新增 `provider`、`model`，事件新增 `model_changed`。宿主应容忍新增字段/事件。Rust 原生宿主可调用 `RuntimeHandle::switch_model`；当前 JSONL v1 未增加接收明文 Key 的动态切换命令，MyGo 的模型切换桥接留待 GUI 阶段实现。


## 0.3 加法扩展

新增命令：`history`（result: history/messages，role=tool:NAME 表示工具结果 JSON）、`project`（result: project/context，含路径/元数据/诊断，不含技能正文）、`reload_project`、`new_session`、`revoke_permissions`（后三者 result: updated）。状态修改要求 Runtime 空闲。旧命令保持不变，客户端应忽略未知新增事件类型/字段。

新增进度事件 `model_text_delta {text}`、`subagent_started {name}`、`subagent_finished {name,success}`；`tool_started` 新增 arguments。RuntimeEvent 新增 notice {message} 与 session_reset。snapshot 新增 workspace、phase、session_path、credential_source、endpoint、notice。CLI sidecar 的凭证元数据为空；TUI 宿主填充这些字段。审批 request 新增可空 actor 标识子代理。

提交 `prompt:"/agent NAME TASK"` 会直接运行项目子代理；`prompt:"/skill NAME TASK"` 显式加载技能（`$` 开头的文本按普通消息处理）；`{"type":"continue"}` 不追加用户消息，从当前会话状态继续上一任务（轮数上限暂停、失败或取消之后），普通模型可调用 activate_skill/run_subagent。history 只用于 UI 还原，不含 system 或 provider 推理/签名；完整 Session 原文件仍由宿主保管。默认 CLI 不启用审批时，子代理也不能增加已有启动权限。

成功委派的子任务模型轮次和 usage 合并到主任务 RunResult，避免只统计父模型调用。父任务和子任务预算分别受限。


## 0.5.0 可见思考进度

流式服务提供 `reasoning_content` 或 `reasoning` 时，Runtime 发出 progress / reasoning_delta，携带 `text` 字段；正文仍使用 model_text_delta。新增事件不改变请求、工具或会话存储格式。客户端可按需显示或忽略 reasoning_delta，旧 provider 的默认实现仍仅产生正文进度。

### 0.9.x：模型连接中断自动重试

新增进度事件 `model_retry {attempt, max_attempts, delay_secs, error}`：模型连接在回复完整之前断开（请求发不出去、响应体中途断开、流在 `[DONE]` 前被关闭）时，Runtime 会在 `delay_secs` 秒后用同一份对话重发，最多 `max_attempts` 次。中断的那次回复不写入会话、其中的工具调用不执行；客户端应把已经显示的半截思考/正文标为作废。重试用完仍失败时照常发出 `failed`。`continue`（`/retry`）遇到已暂停的目标时改为恢复目标（等同 `/goal resume`）。设计见 `docs/stream-resilience/04-engineering/technical-design.md`。

### 0.11.x：Hooks 提示

新增进度事件 `hook_notice {event, message}`：生命周期 hook 有需要告诉用户的内容时发出，包括 hook 输出的 `systemMessage`、执行失败或超时（已忽略）、Stop / SubagentStop hook 要求继续工作的原因。被 PreToolUse hook 阻止的工具调用仍以 `tool_finished` 返回，结果含 `blocked_by_hook: true`；PostToolUse hook 的反馈出现在工具结果的 `hook_feedback` / `hook_context` 字段。`serve` 只能用 `--trust-project-hooks` 启用项目 hooks。设计见 `docs/hooks/04-engineering/technical-design.md`。
