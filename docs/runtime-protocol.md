# Runtime 子进程 JSONL 协议 v1

`han-agent serve` 是供 MyGo 等本机宿主使用的无界面执行入口。每个子进程有一个 Runtime 和一份会话，API Key 优先通过环境变量传入，也可读取 TUI 在系统凭证库保存的同厂商、同 endpoint 条目。命令与事件使用 UTF-8 JSON，一行一个对象。stdout 仅输出协议，诊断信息使用 stderr。

```sh
han-agent serve --workspace /absolute/path/to/repo --allow-write \
  --session /absolute/path/to/gui.session.json
```

权限只由启动参数决定，协议不能临时开启写入或 shell。`--allow-shell` 仍是完整用户级命令执行。此接口不提供网络监听、多用户隔离或认证；由父进程持有私有 stdin/stdout。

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

## 事件

```json
{"type":"event","event":{"sequence":1,"run_id":1,"event":{"type":"started","prompt":"分析项目结构"}}}
{"type":"event","event":{"sequence":2,"run_id":1,"event":{"type":"progress","event":{"type":"step_started","step":1}}}}
{"type":"event","event":{"sequence":3,"run_id":1,"event":{"type":"progress","event":{"type":"tool_started","call_id":"call-1","name":"list_files"}}}}
{"type":"event","event":{"sequence":4,"run_id":1,"event":{"type":"progress","event":{"type":"tool_finished","call_id":"call-1","name":"list_files","result":{"ok":true,"result":{"files":["Cargo.toml"],"truncated":false}}}}}}
{"type":"event","event":{"sequence":5,"run_id":1,"event":{"type":"completed","result":{"text":"项目结构分析完成","steps":2,"usage":[]}}}}
```

终止类型为 `completed`、`failed`、`cancelled`；Runtime 关闭时还有 `closed` 事件。终止事件只表示任务生命周期，工具执行成功或命令退出码应读取 `tool_finished.result`。模型 token 级文本增量尚未实现。

事件和请求响应可能交错；用请求 id 配对响应，用 run_id 归属任务，不要假设二者的固定先后。`sequence` 在一个子进程内递增，进程重启后从头开始。

事件广播缓冲区为 256 条。读取落后时，服务端发出：

```json
{"type":"snapshot","reason":"lagged","skipped":12,"snapshot":{"status":"completed","run_id":1,"sequence":300,"last_result":{"text":"完成","steps":30,"usage":[]},"last_error":null}}
```

宿主应以快照同步状态。它不恢复丢失的工具日志。snapshot/事件带有序列号；收到快照后，可以忽略序列号不大于快照 sequence 的旧事件。终止结果也可主动请求 snapshot 获取。

## MyGo 宿主实现约定

1. Go 使用 `exec.Command` 的参数数组启动 `han-agent serve`，不要拼接 shell 字符串。工作区、权限和会话在启动参数中指定。
2. API Key 通过子进程环境变量传入，不放到命令行参数或消息日志里。
3. stdout 解码、stderr 排空都放在独立 goroutine。使用 `json.Decoder` 或配置足够大行缓冲的 Scanner；默认 Scanner 64 KiB 上限可能截断合法工具结果。
4. 使用串行写入队列或互斥锁保护 stdin，避免并发 JSON 写入交叉。不要在 MyGo UI 线程阻塞等待模型。
5. 根据 ready/response/event/snapshot 分类。运行时禁用重复提交，保留编辑能力；使用 run_id 发送取消。
6. 通过 MyGo 主线程调度机制更新 UI。Rust Runtime 不操作 Go UI 状态。
7. 退出时发送 shutdown，持续读取两条输出流直到进程退出；异常情况下可关闭 stdin，必要时最后终止子进程。重新启动后使用原工作区和 `--session ... --resume` 恢复。

`RuntimeCommand`、`RuntimeReply`、`EventEnvelope` 的 Rust 类型位于 `crates/han-agent-runtime/src/events.rs`，这是协议的代码依据。协议有新增字段时宿主应允许不认识的输出字段；遇到不支持的 protocol_version 应明确拒绝连接。

## 模型身份兼容性

快照新增 `provider`、`model`，事件新增 `model_changed`。宿主应容忍新增字段/事件。Rust 原生宿主可调用 `RuntimeHandle::switch_model`；当前 JSONL v1 未增加接收明文 Key 的动态切换命令，MyGo 的模型切换桥接留待 GUI 阶段实现。
