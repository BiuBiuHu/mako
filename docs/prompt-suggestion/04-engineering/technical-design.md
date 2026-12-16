# 下一句建议（输入框预测用户输入）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-16 | 初版：每轮结束后用当前模型预测用户下一句，灰字显示在输入框，Tab / → 采用；`/suggest`、`prompt_suggestions` 配置、`MAKO_PROMPT_SUGGESTIONS` 开关，默认关闭 |

## 1. 结论

任务结束、输入框空着的时候，Mako 会在输入框里用灰色斜体显示一句“你接下来可能想说的话”，比如“运行测试确认一下”。

- **Tab 或 →**：把这句话放进输入框（不会直接发送），可以改，然后 Enter 发送。
- **直接打字或 Esc**：建议消失。
- **开关**：`/suggest on|off`（本次运行）；配置文件 `prompt_suggestions = true` 或环境变量 `MAKO_PROMPT_SUGGESTIONS=1`（长期）。**默认关闭**，因为每条建议都是一次额外的模型请求。

一句话实现：**任务完成后，Runtime 把“刚才那次模型请求的完整对话 + 模型的回答 + 一条‘请预测用户下一句’的指令”发给同一个模型。前面的部分和上一次请求逐字相同，所以厂商的提示词缓存能命中几乎全部输入，这次请求主要花的是缓存读取和几十个输出 token。**

调研时比较过的做法（2026-12）：

| 工具 | 做法 |
|---|---|
| Claude Code | prompt suggestions：回答结束后用同一模型发一个后台短请求，复用对话的提示缓存，灰字显示，Tab / → 采用；缓存冷、出错、计划模式时跳过；可在设置里关掉 |
| Codex CLI | 没有模型预测；历史持久化、Ctrl+R 搜索、`@` 文件、`/` 菜单 |
| Qwen Code | 有同类的提示建议设计文档（Prompt Suggestion / NES） |
| Gemini CLI | 实验性的“边打字边补全”开关 |

用户在调研后选择了“只做模型预测下一句”（不做历史持久化、`@` 文件等本地补全）。

## 2. 问题

### 2.1 为什么要做

编码任务里很多下一步是可以预料的：改完代码要跑测试，测试过了要提交，修完一个问题接着修下一个。把这句话提前准备好，用户按一下 Tab 就能继续，少打字，也提醒用户“还有这一步”。

### 2.2 难点

1. **钱**。这是用户没有主动要求的请求。如果每条建议都要把几万 token 的上下文按原价再算一遍，代价就太高了。所以关键是**让它命中提示词缓存**，并且默认关闭。
2. **缓存前缀必须逐字一致**。厂商的前缀缓存（DashScope 隐式缓存、DeepSeek 磁盘缓存等）要求从第一个 token 起完全相同。system 提示、消息、工具定义、甚至“历史思考内容是否拼回提示词”的参数，只要有一处不同，后面就全部失效。
3. **不能打扰用户**。建议到达时用户可能已经在打字、已经提交了新任务、切换了会话或模型。迟到的建议绝不能出现在错误的地方，也不能覆盖用户的草稿。
4. **模型会“答非所问”**。让模型扮演用户并不稳定：它可能用助手口吻回答（“好的，我来运行测试”）、输出一整段、调用工具、或者返回 Markdown。这些都不能放进输入框。
5. **不能误发**。建议是模型猜的，必须由用户确认才能发送。

## 3. 架构与数据流

### 3.1 组件关系

```text
┌──────────── mako-tui ────────────┐        ┌────────────── mako-runtime ───────────────┐
│ View                             │        │ RuntimeHandle (control.rs)                │
│  ├─ suggestion_edits: Option<u64>│ events │  ├─ State.suggestion: Option<Token>        │
│  └─ Editor                       │◀───────│  ├─ snapshot.prompt_suggestions            │
│      ├─ suggestion: Option<Str>  │        │  ├─ suggest_plain: AtomicBool             │
│      └─ edits: u64               │        │  └─ suggest_next() 后台任务               │
│ commands.rs  /suggest ──────────────────▶ │       │                                   │
│ 键盘 Tab/→/Esc/打字 ── dismiss ─────────▶ │       ▼                                   │
└──────────────────────────────────┘        │ Agent::suggestion_request() (suggestion.rs)│
                                            │  └─ SuggestionRequest::run()              │
                                            └──────────────────┬────────────────────────┘
                                                               ▼
                                            ┌──────────── mako-sdk ─────────────┐
                                            │ ModelProvider::complete_with_options│
                                            │ RequestOptions{disable_thinking,    │
                                            │   max_output_tokens,                │
                                            │   keep_thinking_history}            │
                                            └─────────────────────────────────────┘
```

### 3.2 一次建议的时序

```text
用户          TUI(View/Editor)           RuntimeHandle                Agent / Provider
 │ Enter "修登录 bug" │                        │                              │
 │──────────────────▶│ submit ───────────────▶│ start(): cancel_suggestion   │
 │                   │                        │  run_with_control ──────────▶│ 主请求（流式）
 │                   │◀── Completed ──────────│◀─────────────────────────────│
 │                   │ suggestion_edits=edits │ suggest? → suggestion_request│（持有 agent 锁时克隆）
 │                   │                        │ State.suggestion = token     │
 │                   │                        │ spawn suggest_next ─────────▶│ 建议请求（非流式）
 │   （阅读回答）     │                        │                              │ 同一前缀 + 指令
 │                   │                        │◀─────── "运行测试确认一下" ───│
 │                   │                        │ 加 state 锁：token 未取消？   │
 │                   │◀── PromptSuggestion ───│   且无新任务？→ emit         │
 │                   │ edits 未变？→ 灰字显示  │                              │
 │ Tab               │ accept_suggestion：    │                              │
 │──────────────────▶│ 放进输入框，不发送      │                              │
 │ Enter             │ submit("运行测试确认一下")                             │
```

如果用户在建议到达前就开始打字：TUI 在按键后发现 `editor.edits` 变了，调用 `runtime.dismiss_suggestion()` 取消请求（HTTP 连接被丢弃，节省剩余输出），即使响应已经在路上，`suggest_next` 也会因为 token 已取消而不发事件；就算事件已经发出，TUI 也会因为 `edits` 不等而不显示。

### 3.3 建议请求长什么样

```text
主请求（第 N 次）:  [system] [user1] [assistant1] ... [userN]                 + tools
建议请求:           [system] [user1] [assistant1] ... [userN] [assistantN] [SUGGESTION 指令] + 同一份 tools
                    └─────────── 与主请求逐字相同（缓存命中）──────────┘ └─ 新增，约 200 token ─┘
```

`assistantN` 是主请求的回答，它在下一次主请求里本来也会出现。所以建议请求和“下一次主请求”共享的前缀更长，不会破坏后续主请求的缓存。

## 4. 关键代码路径

### 4.1 构造请求：`crates/mako-runtime/src/agent/suggestion.rs`

- `Agent::suggestion_request()`：判断是否适合出建议，并克隆出请求所需的全部数据（`SuggestionRequest`：`Arc<dyn ModelProvider>`、消息、工具定义）。不出建议的情况：
  - 计划模式（下一步应该是 `/approve` 或对计划提意见，猜一句话没有意义）；
  - 最后一条消息不是有正文、无工具调用的 assistant 回答。
- 消息用 `self.session.messages.clone()` 原样复制，工具定义用 `self.tool_definitions()`，和 `model_loop()` 里主请求用的是**同一个函数**，保证一致。最后追加 `SUGGESTION_PROMPT` 作为 user 消息。
- `SUGGESTION_PROMPT`：要求模型以用户身份、用用户的语言、一行（中文 ≤40 字 / 其它 ≤15 词）、优先给具体的下一步、不调用工具、不解释；没有明显下一步就回 `NONE`。
- `SuggestionRequest::run(cancellation, plain)`：
  - `RequestOptions { disable_thinking: true, max_output_tokens: Some(2048), keep_thinking_history: !plain }`；
  - `tokio::select!` 同时等三件事：取消、30 秒超时（`SUGGESTION_TIMEOUT`）、模型返回；
  - 如果厂商对“关思考但保留历史思考”组合报 HTTP 400，就把 `plain` 置为 true 并去掉 `keep_thinking_history` 重试一次（见 5.3）；
  - 返回带工具调用的结果直接丢弃；正文交给 `clean_suggestion()`。
- `clean_suggestion()`：只取第一行，去掉引号（含中文引号「」“”），过滤空、超过 80 字、`NONE`/`无`、助手口吻开头（`ASSISTANT_VOICE`：好的、我来、让我、你可以、Let me、Sure……）、以 `/ # - * > [` 开头的命令或 Markdown。

### 4.2 SDK：`RequestOptions::keep_thinking_history`（`crates/mako-sdk/src/provider.rs`）

`request_body_with()` 里，`disable_thinking` 会调用 `ProviderConfig::disable_thinking()`。对 DashScope（千问），它设置 `enable_thinking: false`，并删除 `thinking_budget`、`preserve_thinking`、`thinking_display`。压缩摘要请求需要这样（摘要请求是独立的新对话，与缓存无关）。

建议请求不一样：`preserve_thinking` 决定厂商是否把历史 assistant 消息里的 `reasoning_content` 拼回提示词（[百炼深度思考文档](https://help.aliyun.com/zh/model-studio/deep-thinking)）。主请求带着 `preserve_thinking: true`，如果建议请求删掉它，提示词从第一条带思考内容的回答开始就不同了，缓存只能命中 system 和第一条用户消息。所以 `keep_thinking_history: true` 时，关完思考后再把配置里的 `preserve_thinking` 原值放回去。配置里没有这个参数的厂商（DeepSeek、GLM 等）什么也不加。

### 4.3 调度与丢弃：`crates/mako-runtime/src/control.rs`

- `State.suggestion: Option<CancellationToken>`：当前在途的建议请求。`State::cancel_suggestion()` 取消并清空它。
- 调用 `cancel_suggestion()` 的地方（都持有 `state` 锁）：`start()`（新任务）、`change_session()`（`/new`、`/resume`）、`switch_model()`、`shutdown()`、`set_prompt_suggestions(false)`、`dismiss_suggestion()`。
- `start()` 的执行任务里，任务成功结束、发出 `Completed` 之后：
  ```rust
  let suggest = state.snapshot.prompt_suggestions && !goal_run && !result.paused && result.steps > 0;
  ```
  目标模式自己会继续推进，暂停的任务按 Enter 就能继续，`/compact` 这类没有模型回合的（`steps == 0`）都不出建议。满足条件就在**仍持有 agent 锁**时调用 `agent.suggestion_request()` 克隆数据，然后 `tokio::spawn(suggest_next(...))`，token 取自 `lifetime.child_token()`（最后一个句柄被丢弃时也会一起取消）。
- `suggest_next()`：等 `request.run()` 返回后**加 state 锁**，检查 `token.is_cancelled() || state.active.is_some() || state.closed`，任一成立就静默返回；否则发出 `RuntimeEvent::PromptSuggestion { text, usage }`。因为取消也是在 state 锁里做的，“检查”和“发事件”之间不可能插进一个新任务，不会出现迟到的建议落到新任务上的竞态。
- 失败（网络错误、超时、被过滤）一律静默：用户没有要求这次请求，不应该看到它的报错。
- `suggest_plain: AtomicBool`：记住当前厂商不接受 `keep_thinking_history`；`switch_model()` 时重置。
- `set_prompt_suggestions(enabled)` 写入 `snapshot.prompt_suggestions` 并广播快照，`/status` 由此显示开关状态。

### 4.4 事件：`crates/mako-runtime/src/events.rs`

- `RuntimeEvent::PromptSuggestion { text, usage }`：JSONL 里是 `{"type":"prompt_suggestion",...}`。不是 `Progress`，因为它发生在任务结束之后，不属于任何进行中的任务。
- `RuntimeSnapshot.prompt_suggestions: bool`（`#[serde(default)]`，旧宿主兼容）。

### 4.5 输入框：`crates/mako-tui/src/editor.rs`

- `Editor.suggestion: Option<String>`、`Editor.edits: u64`（每次按键、粘贴、采用建议都 +1）。
- `set_suggestion()`：只有输入框为空且没有附图时才接受。
- `accept_suggestion()`：输入框为空时把建议插入，**不发送**。
- `key()`：开头先处理 Tab / → 采用；其它任何键都会先清掉建议再交给 `tui-textarea`。`insert()`（粘贴）、`clear()` 也清掉建议。
- `draw()`：有建议时把它设为 `tui-textarea` 的 placeholder（灰色斜体）。placeholder 本来就只在内容为空时显示，正好符合“打字即消失”。同时边框标题变成“Tab / → 采用建议 · 直接输入忽略”。

### 4.6 TUI 事件循环：`crates/mako-tui/src/lib.rs`

- `View.suggestion_edits`：`Completed` 时记录当时的 `editor.edits`；`Started` 时清空并撤掉建议。
- 收到 `PromptSuggestion`：只有 `suggestion_edits == Some(editor.edits)`（任务结束后用户一个键都没按）且不是暂停状态时才显示。这比“输入框现在是空的”更严格：用户打了字又删光，建议也不会冒出来。
- 同时在工具侧栏（F4）记一行用量：`下一句建议：输入 3030 tokens（缓存命中 99%），输出 7 tokens`（`suggestion_cost()`，缓存字段用 `PromptCache::from_usage` 解析，见 [cache-hit-rate](../../cache-hit-rate/04-engineering/technical-design.md)）。
- 按键分派：`Tab | Right` 在有建议且输入为空时优先于“补全斜杠命令”和“切换工具侧栏焦点”；`Esc` 有建议时只撤掉建议，不再往下走到“取消任务”。落到 `editor.key()` 的按键之后，如果 `edits` 变了就调用 `runtime.dismiss_suggestion()`。

### 4.7 开关：`commands.rs`、`config.rs`、`apps/mako/src/ui.rs`

- `/suggest [on|off]`（`commands::execute`）：不带参数显示当前状态；任务运行中也可以用（`allowed_while_running`）。打开时的说明里写清楚了费用和用法。
- `Config.prompt_suggestions: bool`（默认 false）；`Config::prompt_suggestions_enabled()`：环境变量 `MAKO_PROMPT_SUGGESTIONS`（`1/true/on/yes`、`0/false/off/no`，其它值忽略）优先于配置。
- `ui::launch()` 创建 Runtime 后调用 `runtime.set_prompt_suggestions(config.prompt_suggestions_enabled())`。只有 TUI 会打开它；`mako run`、`mako serve` 默认关闭。

## 5. 决策与取舍

### 5.1 用同一个模型、同一前缀，而不是另起一个便宜小模型

另起一个小模型（比如 flash）看似便宜，但它没有这段对话的缓存，必须把上下文按原价完整发一遍；只发最后几条消息又会丢掉任务背景，建议质量差。复用当前模型和当前前缀，输入几乎全走缓存，实际更便宜，质量也最好。Claude Code 也是这么做的。

代价：缓存是否命中、命中价多少完全取决于厂商。缓存冷（例如对话很短、隔了很久、厂商没开隐式缓存）时这次请求按原价计。这就是默认关闭、并在侧栏显示每次用量的原因。

### 5.2 关掉思考

思考 token 按输出价计费，而且很慢（千问预设的 `thinking_budget` 是 8192）。预测一句话不需要深度推理。所以建议请求关思考，输出上限 2048（留给 Kimi K3、MiniMax-M4 这类关不掉思考的模型）。

### 5.3 关思考但保留 `preserve_thinking`，被拒绝时退回一次

`enable_thinking` 只影响生成部分的模板，不改变历史的渲染方式；`preserve_thinking` 却决定历史思考是否进入提示词，所以必须保留（4.2）。百炼文档只演示了它和 `enable_thinking: true` 一起使用，没说明能否和 `false` 搭配。为了不让默认厂商上的功能“静默失效”，实现了一次性退回：收到 HTTP 400 就去掉 `preserve_thinking` 重试，并记住（`suggest_plain`），之后这个运行期间直接发不带它的版本（缓存命中会变差，但功能可用）。切换模型时重置。

### 5.4 非流式请求

建议只有一行，不需要边生成边显示；非流式（`complete_with_options`）代码最简单，也能直接复用 `RequestOptions`。`stream` 字段不影响提示词，不影响缓存。

### 5.5 Tab 只放进输入框，不直接发送

Claude Code 社区里有不少“Enter 直接执行了建议，误操作”的反馈。Mako 让 Tab / → 只是填入，用户必须再按 Enter。空输入框按 Enter 维持原有含义（继续暂停的任务），不和建议冲突。

### 5.6 用 `edits` 计数判断“用户动过输入框”

只看“输入框是否为空”不够：用户打了几个字又删掉，晚到的建议会突然冒出来，像是覆盖了用户的意图。计数器单调递增，任何编辑都会让它变化，判断简单可靠。

### 5.7 迟到结果在 Runtime 和 TUI 两层都拦截

Runtime 层（token + state 锁）保证建议不会跨任务、跨会话、跨模型；TUI 层（`edits`）保证不会打扰正在输入的用户。两层各管各的语义，`serve` 协议的其它宿主也能直接得到 Runtime 层的保证。

### 5.8 开关放在配置文件 / 环境变量，而不是 `.mako/ui.json`

`.mako/ui.json` 的 `Preferences` 用了 `deny_unknown_fields`，加字段会让旧版本读不了新文件（降级时整个偏好文件报错）。而且这是“要不要多花钱”的用户级决定，不是某个工作区的偏好。`Config` 本来就有类似的全局开关（`web`、`mcp_servers`），放在这里一致。

### 5.9 没做的

- **边打字边补全**（Copilot 式）：每次停顿都要调云端模型，延迟 0.3–1 秒以上，费用随按键次数增长，国内厂商也没有保证可用的便宜补全模型。
- **本地补全**（历史持久化、Ctrl+R、`@` 文件、`/` 菜单）：调研时作为推荐方案提出，用户这次没有选。
- **“连续不用就少出”**：Claude Code 在用户连续多次不用建议后降低频率。Mako 暂时没做，用户可以 `/suggest off`。
- **缓存冷时跳过**：Mako 在发请求前无法知道缓存是否还热（厂商只在响应里报告），所以没做预判，改为在侧栏显示每次的命中率，让用户自己判断。

## 6. 边界与已知限制

1. **没有在真实模型上验证过**。开发时 Token Plan 当月额度已用完（2027-01-16 重置），云端也没有其它厂商的 Key。建议的质量、千问是否接受 `enable_thinking: false` + `preserve_thinking: true`、实际缓存命中率，都需要用真实 Key 跑一次确认。验证方法：开启 `/suggest on`，跑两三轮，F4 看侧栏的“下一句建议：输入 N tokens（缓存命中 X%）”。
2. 待办清单写在 system 提示里（见 cache-hit-rate 方案的限制 3），`update_todos` 之后的那一轮建议请求和主请求一样会大面积缓存失效。
3. 建议请求的 usage 不计入 `/context` 的会话累计和 `/goal --tokens` 预算，只在侧栏显示。
4. 子代理、团队成员不出建议；团队模式下，主代理等待队友期间不会结束任务，也就不会出建议。
5. 过滤规则是启发式的：用户口吻但内容不合适（比如重复刚才的问题）的建议仍可能出现。
6. `serve` JSONL 协议有事件，但没有开关命令；GUI 宿主目前只能通过 Rust API `set_prompt_suggestions` 打开。

## 7. 测试

测试名就是需求清单：

| 测试 | 位置 | 验证什么 |
|---|---|---|
| `keeps_short_user_voice_lines` | `mako-runtime/src/agent/suggestion.rs` | 去引号（含中文引号）、只取第一行 |
| `drops_none_assistant_voice_and_markup` | 同上 | 空、`NONE`、`无`、助手口吻、斜杠命令、Markdown、超长都被丢弃 |
| `suggestion_reuses_the_main_request_prefix_and_is_emitted` | `mako-runtime/tests/prompt_suggestion.rs` | 建议请求 = 主请求的全部消息（JSON 逐字相同）+ 回答 + 指令；工具定义相同；关思考、保留历史思考、限输出；事件带 usage |
| `suggestions_are_off_by_default` | 同上 | 默认不发建议请求 |
| `assistant_voice_replies_are_not_shown` | 同上 | 被过滤的建议不发事件 |
| `a_new_run_or_dismissal_drops_the_pending_suggestion` | 同上 | 在途建议遇到新任务、`dismiss_suggestion()` 后不再发出；关闭后不再请求 |
| `a_rejected_history_setting_falls_back_once_and_is_remembered` | 同上 | HTTP 400 时退回不带 `preserve_thinking` 重试一次，之后直接用退回版本 |
| `suggestion_requests_turn_thinking_off_but_keep_the_history_format` | `mako-sdk/src/provider.rs` | 千问请求体：`enable_thinking: false`、保留 `preserve_thinking`、去掉 `thinking_budget`；摘要请求照旧删掉；DeepSeek 不加字段 |
| `prompt_suggestion_switch_parses_env_values` | `mako-sdk/src/config.rs` | 环境变量取值解析、TOML 字段、默认关闭 |
| `suggestion_is_accepted_with_tab_or_right_and_dropped_by_typing` | `mako-tui/src/editor.rs` | 灰字和 Tab 提示渲染；Tab、→ 填入不发送；打字后删光不复现；已有草稿时不接受建议 |

**PTY 验收**：`scripts/acceptance_prompt_suggestion.py` 启动本机假服务器（主请求按 SSE 流式返回，建议请求按非流式 JSON 返回），设置 `MAKO_PROMPT_SUGGESTIONS=1`，在伪终端里运行真实的 `mako` 二进制：

1. 第一轮回答后，假服务器收到建议请求，脚本核对它的 `messages` 前缀与主请求逐字相同、`tools` 相同；输入框出现灰字“运行测试确认一下”和“Tab / → 采用建议”；
2. F4 侧栏出现“下一句建议：输入 3030 tokens（缓存命中 99%）”；
3. 按 Tab：输入框填入建议，假服务器没有收到新请求；按 Enter：下一次主请求的最后一条用户消息正是这句话；
4. 第二条建议故意延迟 1.5 秒，用户先打一个字：建议不显示，并且假服务器观察到这次连接被客户端断开（请求被取消）；
5. `/suggest off` 后再提问：只有主请求，没有建议请求。

运行：

```bash
python3 -m venv work/qa-venv && work/qa-venv/bin/pip install pyte
cargo build --release
work/qa-venv/bin/python scripts/acceptance_prompt_suggestion.py --binary target/release/mako
```

证据（每一步的屏幕文本、ANSI 原始输出、单元格颜色）写在 `work/prompt-suggestion-acceptance/`。
