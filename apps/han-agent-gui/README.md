# Han Agent GUI（MyGo 接入规划）

桌面 GUI 方向已确定为 Go + MyGo；此目录目前只保存接入约定，尚未实现桌面窗口，不属于 Cargo workspace 的 crate。

Rust SDK、Runtime、TUI、CLI 位于同仓库的其他包。未来这里增加独立 `go.mod` 和 MyGo 应用，通过 `han-agent serve` 子进程复用 Rust Runtime。

接入入口：

- [多包架构](../../docs/architecture.md)
- [Runtime JSONL 协议与 Go 宿主约定](../../docs/runtime-protocol.md)

计划的首个桌面版本包含工作区选择、厂商配置、聊天、工具执行记录、任务取消和会话恢复。布局与系统 UI 由 MyGo 管理，模型适配、工具权限、任务执行和会话持久化继续由 Rust 管理。

桌面打包时，Go/MyGo 主程序和匹配当前 OS/架构的 Rust `han-agent` sidecar 一起分发；无需 TUI 的 sidecar 可以使用 `cargo build -p han-agent --no-default-features --release --locked` 构建。此轮没有创建 Go module、下载 MyGo 依赖或生成桌面安装包。

官方资料：[MyGo 项目](https://github.com/egoist/mygo)、[原生 UI](https://mygo.run/zh/docs/ui)。
