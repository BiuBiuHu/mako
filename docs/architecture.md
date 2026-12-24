# 多包架构与 MyGo 接入

采用单仓库、Cargo workspace 管理 Rust 多包。各功能的详细技术方案见 [技术文档索引](README.md)。

```text
mako/
├── Cargo.toml                      # workspace、统一版本和依赖
├── crates/
│   ├── mako-sdk/               # Rust：模型、配置、工具契约与默认实现
│   ├── mako-runtime/           # Rust：执行、会话、控制、事件
│   └── mako-tui/               # Rust：Ratatui + Crossterm
├── apps/
│   ├── mako/                   # Rust：run/chat/tui/serve 启动入口
│   └── mako-gui/               # MyGo 方向与接入约定，GUI 尚未实现
├── docs/
└── examples/
```

## 依赖边界

```mermaid
flowchart TD
  CLI["CLI：Rust / Clap"] --> RT["Runtime：Rust"]
  TUI["TUI：Rust / Ratatui"] --> RT
  GO["未来 GUI：Go / MyGo"] -. "私有 stdin/stdout JSONL" .-> SIDE["mako serve：Rust"]
  SIDE --> RT
  RT --> SDK["SDK：Rust"]
  SDK --> MODEL["Qwen4-Max 与其他模型"]
  SDK --> TOOLS["文件、搜索、shell 工具"]
```

SDK 和 Runtime 不依赖 TUI、Clap、MyGo，不向 stdout/stderr 打印业务进度。终端日志、全屏绘制和 IPC 输出分别由各自前端处理。

### SDK

公开 `ModelProvider`、`Message`、`Completion`、`Config`、`ProviderConfig`、`ToolExecutor`、`WorkspaceTools` 和 `Permissions`。OpenAI 兼容和 Anthropic 兼容的厂商只需要改配置；其他协议实现 `ModelProvider`。自定义工具集合实现 `ToolExecutor`，Runtime 不绑定默认文件工具。

当前配置、HTTP 适配器、文件工具仍在同一 SDK crate 内，便于首版使用。如果后续需要更小的依赖集，可再将模型厂商和工具实现拆为插件 crate，公共 trait 保持在 SDK。

### Runtime

`Agent` 实现模型与工具循环，`Session` 实现会话校验与持久化。`RuntimeHandle` 提供前端一致使用的入口：

| 接口 | 职责 |
| --- | --- |
| `submit(prompt)` | 启动任务，返回 `run_id`；同一 Runtime 同时只执行一个任务，忙时明确拒绝 |
| `subscribe()` | 订阅有序事件，多个前端可以分别读取 |
| `watch()` / `snapshot()` | 获取当前状态、序列号、最终结果与最近错误 |
| `switch_model(provider, name, model)` | 空闲时替换 provider，保存会话身份、保留通用历史并清除 opaque 扩展 |
| `cancel(run_id)` | 取消对应任务；旧 run_id 不会取消新任务 |
| `shutdown().await` | 禁止新任务，取消进行中的执行，等待会话和进程清理 |
| `dispatch(RuntimeCommand)` | 可序列化的命令入口，复用于 JSONL 或其他未来传输 |

事件包含任务开始、模型轮次开始、工具开始/结束、完成、失败、取消、关闭。每条事件携带 `run_id` 和 Runtime 内递增的 `sequence`。

事件缓冲区保存最近 256 条。慢消费者不会阻塞执行；发生滞后时客户端读取快照恢复当前状态。快照用于状态恢复，不是完整事件历史，也不包含完整聊天记录。正文和思考内容通过 `ModelTextDelta`、`ReasoningDelta` 事件实时推送；不支持流式的 provider 由默认实现返回完整 Completion。只有收到正常结束标识才执行工具，流中断时自动重试整轮，仍失败才报错。

执行取消时，正在等待的模型/工具 future 会被取消。对已返回的整组工具调用，Runtime 为中止和未执行项补齐失败结果后保存会话，使工具 ID 保持成对。已经产生的文件或外部副作用不回滚。Unix shell 的进程组清理由 SDK 工具负责。

所有前端 handle 被释放时，当前任务收到取消信号。需要确定性等待清理的宿主应主动调用 `shutdown`。自定义 provider/tool 发生 panic 时 Runtime 转为关闭状态，避免永远处于忙碌；需要创建新的 Runtime。

### 权限审批

`RuntimeHandle::new_interactive(agent)` 启用内存中的审批控制器；默认 `new` 保留预授权 CLI 行为。模型可见写入/Shell schema，运行时在副作用前根据 `ToolExecutor::required_permission` 阻塞，生成带 run/id 的审批请求。TUI / JSONL 宿主展示完整参数并调用 `approve`；批准后仅对该调用使用 `execute_approved`，SDK 路径、符号链接、.git 等校验继续生效。会话授权按 Write/Shell/Mcp/Web capability 分开，仅保存在 Runtime 内存中。MCP 工具由 `mako_sdk::McpTools` 包装 `WorkspaceTools` 提供，见 [MCP 技术方案](mcp/04-engineering/technical-design.md)。

```mermaid
sequenceDiagram
    participant UI as TUI / GUI宿主
    participant RT as Rust Runtime
    participant SDK as WorkspaceTools
    RT->>UI: event + snapshot.pending_approval（异步，含工具/参数/工作区/IDs）
    UI->>RT: approve(run_id, approval_id, decision)（可信进程内/私有stdio）
    alt 允许且任务未取消
        RT->>SDK: execute_approved（异步，原始参数与现有路径校验）
        SDK-->>RT: 工具结果
    else 拒绝或取消
        RT->>RT: 补齐 denied/cancelled 工具结果；不执行待审批操作
    end
    RT-->>UI: progress / 任务终态（异步）
```

审批状态同步进快照，防止丢广播导致 UI 无法继续；取消和宿主释放解除等待。授权不由模型回复或会话文件授予。TUI 只返回决定，不执行文件/命令。此功能不新增云服务、网络监听或 GUI 窗口。

### TUI

`mako-tui` 是独立库，依赖 Runtime 控制/事件契约和终端渲染组件。通过宿主提供的设置回调处理 F2/`/model` 与 F3/`/key`；UI 不读取环境变量或 OS 凭证库，也不直接构造 SDK provider。CLI 宿主负责读取/保存系统凭证和创建 provider，再调用 Runtime 的空闲切换方法。

对话使用 tui-markdown（Ratatui 0.29 兼容版本），在 adapter 中调整代码块外框；样式在 CJK 换行时保留。渲染结果按内容/宽度缓存，支持鼠标滚轮、键盘翻页、独立工具滚动和历史阅读锚点；输入区固定。当前未实现完整 GFM 表格/图片或语言级语法着色。系统凭证保存失败在面板内重试，用户可显式选择仅本次使用。终端用单一非阻塞轮询入口读取事件，避免多 EventStream 切页后输入失效。进入/退出/返回设置页时清屏并恢复鼠标/raw/alternate-screen 状态。

凭证通过 keyring 原生后端存入 macOS Keychain、Windows Credential Manager 或 Linux Secret Service，按 provider+endpoint 隔离；SDK/Runtime 不拥有凭证存储，消息与会话不写 Key。命令行环境变量优先，当前进程的显式手动更新可覆盖它。

日常入口 `./mako` 只 exec `dist/mako`，不会运行 Cargo；`scripts/build.sh` 单独构建并原子替换本机可执行文件。

`mako` 默认开启 `tui` feature。只需要无界面执行或 MyGo sidecar 时，可以：

```sh
cargo build -p mako --no-default-features --release --locked
```

SDK、Runtime 也可以单独构建，不会引入 Ratatui/Crossterm：

```sh
cargo check -p mako-sdk --locked
cargo check -p mako-runtime --locked
```

## Rust 宿主嵌入示例

```rust,no_run
use mako_sdk::{Config, OpenAiCompatible, Permissions, WorkspaceTools};
use mako_runtime::{Agent, RuntimeEvent, RuntimeHandle};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
let config = Config::default();
let provider_config = config.select("qwen")?;
let api_key = std::env::var(&provider_config.api_key_env)?;
let model = provider_config.model.clone();
let provider = OpenAiCompatible::new(provider_config, api_key, config.timeout_secs)?;
let tools = WorkspaceTools::new(std::path::Path::new("."), Permissions::default())?;
let agent = Agent::new(Box::new(provider), tools, "qwen", &model,
                       config.max_steps, config.max_context_bytes);
let runtime = RuntimeHandle::new(agent);
let mut events = runtime.subscribe(); // 先订阅，再提交
runtime.submit("分析项目结构")?;
while let Ok(event) = events.recv().await {
    match event.event {
        RuntimeEvent::Completed { result } => {
            // 将 result.text 交给宿主 UI。
            break;
        }
        RuntimeEvent::Failed { .. } | RuntimeEvent::Cancelled => break,
        _ => {}
    }
}
runtime.shutdown().await;
Ok(())
}
```

上面的示例省略了滞后恢复、宿主生命周期和错误展示；生产前端应显式处理这些情况。

## MyGo GUI 方向

MyGo 是 Go 框架，因此 GUI 使用 Go，agent 的 SDK、Runtime、模型适配与工具执行继续使用 Rust。两者通过私有子进程 stdio 连接，不要求把 Rust 核心改写成 Go，也不需要在本机启动 HTTP 监听端口。

当前已实现 sidecar 协议，详见 [JSONL 协议](runtime-protocol.md)。GUI 的下一阶段是 MyGo 原生窗口、工作区选择、对话与运行记录、取消按钮和进程生命周期管理。此轮未构建 MyGo 桌面窗口或安装包。

官方资料：[MyGo](https://github.com/egoist/mygo)、[MyGo 原生 UI](https://mygo.run/zh/docs/ui)、[Ratatui 0.29](https://docs.rs/ratatui/0.29.0/ratatui/)。


## 0.3 项目上下文与编码工作台

SDK 的 ProjectContext 发现并解析工作区指令、规则、skills 与 agents，拒绝符号链接和越界、限制文件大小；元数据与正文指纹绑定，修改后需要 /reload。Runtime 将带来源/作用域的项目指令放入系统上下文，只给模型技能目录，activate_skill 才读取正文。项目声明不能更改宿主权限。

run_subagent 创建独立会话、共享当前 provider client 和取消/审批控制器，模型和工具权限都由宿主限定；默认只读，支持 tools/disallowedTools 收紧，每任务最多 4 次委派、子任务最多 8 轮且禁止递归。子代理的每个工具调用仍经过父级审批。UI 接收子代理与模型文本事件，显示工具真实结果、作用主体和退出状态。

Runtime 增加 transcript / project / reload_project / new_session / revoke_permissions / export_history 供宿主复用；transcript 过滤系统与推理扩展，保留用户/assistant/工具事实。模型对话记录仍采用 Session v1。新会话更换保存路径，保留旧文件。TUI 宿主负责工作区 .mako/ui.json 偏好、自动会话路径与系统凭证来源，SDK/Runtime 不读取系统钥匙串。
