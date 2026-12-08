# 多包架构与 MyGo 接入

采用单仓库、Cargo workspace 管理 Rust 多包。当前版本 0.2.0。

```text
han-agent/
├── Cargo.toml                      # workspace、统一版本和依赖
├── crates/
│   ├── han-agent-sdk/               # Rust：模型、配置、工具契约与默认实现
│   ├── han-agent-runtime/           # Rust：执行、会话、控制、事件
│   └── han-agent-tui/               # Rust：Ratatui + Crossterm
├── apps/
│   ├── han-agent/                   # Rust：run/chat/tui/serve 启动入口
│   └── han-agent-gui/               # MyGo 方向与接入约定，GUI 尚未实现
├── docs/
└── examples/
```

## 依赖边界

```mermaid
flowchart TD
  CLI["CLI：Rust / Clap"] --> RT["Runtime：Rust"]
  TUI["TUI：Rust / Ratatui"] --> RT
  GO["未来 GUI：Go / MyGo"] -. "私有 stdin/stdout JSONL" .-> SIDE["han-agent serve：Rust"]
  SIDE --> RT
  RT --> SDK["SDK：Rust"]
  SDK --> MODEL["Qwen4-Max 与其他模型"]
  SDK --> TOOLS["文件、搜索、shell 工具"]
```

SDK 和 Runtime 不依赖 TUI、Clap、MyGo，不向 stdout/stderr 打印业务进度。终端日志、全屏绘制和 IPC 输出分别由各自前端处理。

### SDK

公开 `ModelProvider`、`Message`、`Completion`、`Config`、`ProviderConfig`、`ToolExecutor`、`WorkspaceTools` 和 `Permissions`。新增 OpenAI 兼容厂商主要改配置；不同协议实现 `ModelProvider`。自定义工具集合实现 `ToolExecutor`，Runtime 不绑定默认文件工具。

当前配置、HTTP 适配器、文件工具仍在同一 SDK crate 内，便于首版使用。如果后续需要更小的依赖集，可再将模型厂商和工具实现拆为插件 crate，公共 trait 保持在 SDK。

### Runtime

`Agent` 实现模型与工具循环，`Session` 实现会话校验与持久化。`RuntimeHandle` 提供前端一致使用的入口：

| 接口 | 职责 |
| --- | --- |
| `submit(prompt)` | 启动任务，返回 `run_id`；同一 Runtime 同时只执行一个任务，忙时明确拒绝 |
| `subscribe()` | 订阅有序事件，多个前端可以分别读取 |
| `watch()` / `snapshot()` | 获取当前状态、序列号、最终结果与最近错误 |
| `cancel(run_id)` | 取消对应任务；旧 run_id 不会取消新任务 |
| `shutdown().await` | 禁止新任务，取消进行中的执行，等待会话和进程清理 |
| `dispatch(RuntimeCommand)` | 可序列化的命令入口，复用于 JSONL 或其他未来传输 |

事件包含任务开始、模型轮次开始、工具开始/结束、完成、失败、取消、关闭。每条事件携带 `run_id` 和 Runtime 内递增的 `sequence`。

事件缓冲区保存最近 256 条。慢消费者不会阻塞执行；发生滞后时客户端读取快照恢复当前状态。快照用于状态恢复，不是完整事件历史，也不包含完整聊天记录。任务运行过程中的文字 token 流目前尚未实现，模型回复仍为非流式。

执行取消时，正在等待的模型/工具 future 会被取消。对已返回的整组工具调用，Runtime 为中止和未执行项补齐失败结果后保存会话，使工具 ID 保持成对。已经产生的文件或外部副作用不回滚。Unix shell 的进程组清理由 SDK 工具负责。

所有前端 handle 被释放时，当前任务收到取消信号。需要确定性等待清理的宿主应主动调用 `shutdown`。自定义 provider/tool 发生 panic 时 Runtime 转为关闭状态，避免永远处于忙碌；需要创建新的 Runtime。

### TUI

`han-agent-tui` 是独立库，只依赖 Runtime 的控制与事件契约。提供会话级 API Key 设置页（缺少环境变量时显示，`--configure-key` 可强制重设）、对话区、工具记录区、输入区、状态展示、滚动、Unicode 输入和取消/退出。设置页使用遮罩显示，通过内存参数将凭证传给启动入口，不写入会话/配置/环境变量；CLI 与 serve 的环境变量方式保持可用。进入和退出时管理终端 raw mode 与 alternate screen；测试使用 Ratatui TestBackend。

`han-agent` 默认开启 `tui` feature。只需要无界面执行或 MyGo sidecar 时，可以：

```sh
cargo build -p han-agent --no-default-features --release --locked
```

SDK、Runtime 也可以单独构建，不会引入 Ratatui/Crossterm：

```sh
cargo check -p han-agent-sdk --locked
cargo check -p han-agent-runtime --locked
```

## Rust 宿主嵌入示例

```rust,no_run
use han_agent_sdk::{Config, OpenAiCompatible, Permissions, WorkspaceTools};
use han_agent_runtime::{Agent, RuntimeEvent, RuntimeHandle};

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
