# API Key 凭证管理与模型切换：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版：按 0.7.0 main 分支代码补写，覆盖按厂商+地址隔离的 Key、系统凭证库、Key 来源优先级、F2/F3 设置页、运行中切换模型、工作区偏好 |

## 1. 一句话结论

API Key 由**宿主**（`apps/mako`）负责，SDK 和 Runtime 只在构造 `OpenAiCompatible` 时拿到一个字符串，从不读取或保存它。Key 的来源按优先级是：本进程已输入的 → 环境变量 → 系统凭证库（macOS 钥匙串 / Windows 凭据管理器 / Linux Secret Service）→ 在 TUI 里输入。凭证库条目以 **`厂商名|API 地址`** 为账号隔离，所以同一厂商的不同工作空间地址、不同厂商之间互不影响。F2 切换模型时，宿主拿到新 Key、构造新 provider，调用 `RuntimeHandle::switch_model`，Runtime 保留通用对话、清除旧模型的私有思考字段并先保存会话再生效。

## 2. 要解决的问题

1. 用户会用多家厂商，每家一个 Key；同一家也可能有多个地址（如百炼的工作空间专属地址），对应不同 Key。
2. Key 不能出现在配置文件、会话文件、日志、错误信息、事件流里。
3. 不想每次启动都设置环境变量，但 CI 和脚本又需要环境变量。
4. 凭证库可能被锁住（钥匙串未解锁、Linux 无 Secret Service），不能因此完全无法使用。
5. 对话中途想换模型（比如便宜模型调研、强模型实现），不能丢上下文。

## 3. 分层职责

```mermaid
flowchart TD
  subgraph host["apps/mako（宿主）"]
    SECRETS["secrets.rs<br/>SecretStore / NativeStore / resolve_key"]
    UI["ui.rs<br/>key_for() / launch() / settings 回调"]
    PREF["preferences.rs<br/>.mako/ui.json"]
  end
  subgraph tui["mako-tui"]
    CRED["credentials.rs<br/>Key 输入页、锁定恢复页"]
    MODELS["models.rs<br/>模型选择页"]
  end
  subgraph runtime["mako-runtime"]
    SWITCH["RuntimeHandle::switch_model"]
  end
  subgraph sdk["mako-sdk"]
    OAI["OpenAiCompatible::new(config, api_key, timeout)"]
  end
  UI --> SECRETS
  UI --> CRED
  UI --> MODELS
  UI --> PREF
  UI -->|"构造"| OAI
  UI -->|"Box&lt;dyn ModelProvider&gt;"| SWITCH
```

**为什么凭证放在宿主而不是 SDK？** SDK 会被 GUI sidecar、测试、未来的嵌入方使用，它们各有自己的凭证来源（GUI 可能用自己的安全存储，CI 用环境变量）。如果 SDK 内置了 keyring，所有使用方都被迫依赖系统凭证库，Linux 无桌面环境时甚至无法编译运行。TUI 也不直接访问凭证库：它通过宿主传入的 `settings` 回调和 `save` 闭包工作（`run_configurable` 的泛型参数 `F`），所以 `mako-tui` 不依赖 `keyring`。

## 4. Key 解析

### 4.1 `resolve_key`（`apps/mako/src/secrets.rs`）

```text
环境变量（provider.api_key_env，如 DASHSCOPE_API_KEY）非空？ → 用它
否则 → NativeStore.load(provider, endpoint)
```

环境变量优先，因为它是“本次运行的显式意图”：CI、临时测试另一个 Key 时不用动凭证库。`run`/`chat`/`serve` 用这个函数，找不到就报错“请设置 X 或运行 TUI 保存 API Key”。

### 4.2 账号命名：`provider|endpoint`

```rust
fn account(provider: &str, endpoint: &str) -> String {
    format!("{provider}|{}", endpoint.trim_end_matches('/'))
}
keyring::Entry::new("han-agent.api-key", &account(..))
```

- 带上 endpoint：百炼默认地址和工作空间专属地址的 Key 不同；用户把 `qwen` 指向自建网关时，也不会把阿里云的 Key 发给网关。**防止 Key 被发到错误的服务器**是这个设计最重要的理由。
- 去掉末尾 `/`：`https://x/v1` 和 `https://x/v1/` 视为同一地址。
- 服务名保留旧产品名 `han-agent.api-key`：改名为 Mako 后，用户已经保存的 Key 和 macOS 钥匙串的访问授权（ACL）都能继续使用。改服务名会让所有用户重新输入 Key 并重新授权钥匙串弹窗。

### 4.3 错误不回显

凭证库的错误可能携带原始字节，代码统一替换为固定文案（“系统凭证库读取失败。请解锁钥匙串/凭据管理器/Secret Service 后重试，或设置环境变量”），**从不把底层错误内容打印出来**。

### 4.4 平台后端

`apps/mako/Cargo.toml` 按目标平台选择 `keyring` 特性：macOS `apple-native`、Windows `windows-native`、Linux `sync-secret-service + crypto-rust + vendored`（不依赖系统 OpenSSL/dbus 开发包，便于静态发布）。其它平台编译时直接返回“尚未接入”。

## 5. TUI 中的 Key 流程：`key_for`

位置：`apps/mako/src/ui.rs`

```mermaid
flowchart TD
  A["key_for(name, provider, keys, force)"] --> B{"force（F3 / --configure-key）？"}
  B -->|否| C{"本进程缓存 keys 里有 name|endpoint？"}
  C -->|有| R1["返回缓存（含来源说明）"]
  C -->|无| D["load_credential：环境变量 → 凭证库"]
  D -->|成功| R2["缓存并返回，来源=环境变量/系统凭证库"]
  D -->|凭证库出错| E["credential_recovery 页：重试 / 输入 Key / 取消"]
  E -->|重试| D
  E -->|取消| R3["返回 None，不启动"]
  D -->|没有记录| F
  E -->|输入 Key| F
  B -->|是| F["prompt_api_key_persisted：输入页"]
  F -->|Enter| G["NativeStore.save → 来源=系统凭证库（本次更新）"]
  F -->|Ctrl+R| H["不保存 → 来源=仅本次使用"]
  G --> R4["缓存并返回"]
  H --> R4
```

要点：

- **本进程缓存**（`Keys = Arc<Mutex<BTreeMap<id, (key, source)>>>`）：在几个模型之间来回切换时，不会反复访问凭证库（每次访问 macOS 钥匙串都可能弹窗）。
- **锁定时可恢复**：凭证库报错不等于“没有 Key”。旧版本在钥匙串锁定时会直接要求输入新 Key，用户输入后**覆盖**了原本好好的 Key。现在给出“重试 / 输入新 Key / 取消”三个选择，测试 `locked_store_can_retry_or_cancel_without_replacing_a_key`。
- **保存失败可降级**：保存到凭证库失败时，输入页内提示重试，或按 Ctrl+R 显式选择“仅本次使用”。
- **来源可见**：`runtime.connection_info(source, endpoint)` 把来源和 API 地址放进快照，状态栏和 `/status` 显示“凭证来源：环境变量 · API：https://…”，用户能确认 Key 和地址的对应关系。

### 5.1 输入页的防泄露细节（`crates/mako-tui/src/credentials.rs`）

- 渲染时只画 `*`（最多 64 个），**原始字符从不交给渲染器**，即使是一帧。
- 长度上限 4096 字符，超长时拒绝而不是截断（截断后保存的是错误的 Key，用户很难察觉）。
- 只接受可见 ASCII（`0x21..=0x7e`），粘贴时带进来的空格、换行会被拒绝并提示。
- 页面只检查格式，不发请求验证；连接结果在发送第一个任务时显示。这避免了“验证请求”本身成为额外的网络调用和等待。

## 6. 模型切换

### 6.1 选择器（F2 / `/model`，`crates/mako-tui/src/models.rs`）

候选列表 = 每个 provider 的 `model_choices()`（用户配置的 `models` 或官方目录 + 当前模型，去重，见模型接入方案第 7 节）。也可以输入列表外的模型 ID（1..256 位可见 ASCII）。

### 6.2 宿主的 settings 回调

`launch` 里的 `settings` 闭包：

```text
（运行中？TUI 的 configure() 已拒绝：“请先完成或取消当前任务”）
选择 → provider 配置复制一份并改 model → validate()
key_for(新 provider)                       ← 可能弹出输入页
OpenAiCompatible::new(...)                 ← 构造失败则什么都不变
runtime.switch_model(Box::new(client), name, model)
runtime.connection_info(...)
providers 缓存更新；写 .mako/ui.json 偏好
```

设置页是全屏的另一个界面，返回后 `configure()` 重新进入 raw mode、alternate screen、启用鼠标和括号粘贴，并清屏，避免终端状态错乱（早期“切页后输入失效”的问题）。

### 6.3 Runtime 侧：`Agent::switch_model`

```rust
let mut session = self.session.clone();
for message in &mut session.messages { message.extra.clear(); }   // 清除厂商私有字段
session.provider = name; session.model = model;
session.validate()?;
if let Some(path) = &self.session_path { session.save(path)?; }  // 先落盘
self.provider = provider; self.session = session;                // 再生效
```

- **保留 `content`、`tool_calls`、`tool` 结果**：这些是 OpenAI 兼容格式的通用部分，任何模型都能读懂，所以切换后对话可以继续。
- **清空 `extra`**：Qwen 的 `reasoning_content`、其它厂商的签名字段，发给别的厂商可能被拒绝或被误解。代价是新模型看不到旧模型的思考过程，只看到结论和工具记录。即使模型 ID 不变（只是换了 Key），也清空，因为签名可能与账号绑定。
- **先保存再提交**：保存失败时内存状态不变，会话文件和内存始终一致（测试 `failed_session_save_does_not_commit_model_replacement`）。
- 快照更新 provider/model/supports_images/context，发出 `ModelChanged` 事件，TUI 提示“已切换模型：…；保留对话上下文”。

### 6.4 工作区偏好：`.mako/ui.json`

`apps/mako/src/preferences.rs`：`{provider, model, session}`。下次在同一工作区启动 TUI 时，如果没有显式指定 `--provider/--model`，就沿用上次的选择。

- 不含 Key、不含权限，可以安全地被提交到仓库（但通常没必要）。
- 读写都走 `WorkspaceTools`（路径校验、原子写入），≤ 4 KiB，模型 ID 格式校验。
- 偏好损坏时不阻止启动，只提示“工作区模型偏好不可用”。
- 兼容旧路径 `.han-agent/ui.json`。

## 7. 关键设计决策

| 决策 | 原因 | 放弃的方案 |
|---|---|---|
| Key 按 `厂商|地址` 隔离 | Key 绝不能发到与保存时不同的服务器 | 只按厂商：改了 base_url 的用户会把 Key 发给网关 |
| 环境变量优先于凭证库 | 显式意图优先；CI 友好 | 凭证库优先：临时换 Key 要先删凭证 |
| 凭证库锁定时不覆盖 | 区分“读不到”和“不存在” | 读失败就要求输入：可能覆盖正确的 Key |
| 配置文件不存 Key | 配置文件常被提交、分享 | `api_key = "..."` 字段：最常见的泄露途径 |
| 切换模型保留通用对话、清私有字段 | 平衡上下文连续性与跨厂商兼容 | 切换即新会话：丢上下文；全部保留：跨厂商请求失败 |
| 运行中禁止切换 | 正在进行的请求属于旧 provider，中途替换语义不清 | 下一轮生效：用户难以判断何时生效 |

## 8. 边界与已知限制

- 不支持 OAuth/订阅登录，只支持 API Key。
- 配置文件入口：`--config`，否则用户级 `~/.mako/config.toml`（`MAKO_HOME` 可改），见 [custom-providers](../../custom-providers/04-engineering/technical-design.md)。凭证仍只在环境变量和系统凭证库，配置文件不存 Key。
- Linux 无 Secret Service（如纯 SSH 服务器、CI 容器）时只能用环境变量或“仅本次使用”；`scripts/acceptance_tui.py` 在云端环境因此失败，属于环境问题。
- 没有 Key 有效性预检。

## 9. 测试

- `apps/mako/src/secrets.rs`：`credentials_are_scoped_to_provider_and_endpoint_and_can_be_replaced`；macOS 上 `native_keychain_roundtrip`（`#[ignore]`，需手动运行）
- `apps/mako/src/ui.rs`：`locked_store_can_retry_or_cancel_without_replacing_a_key`
- `crates/mako-runtime/tests/runtime.rs`：`model_switch_preserves_conversation_and_removes_old_thinking_and_updates_session`、`model_switch_cannot_mutate_a_busy_runtime`、`failed_session_save_does_not_commit_model_replacement`
- `apps/mako/tests/protocol.rs`：`retries_rate_limit_but_does_not_retry_auth_failures_or_leak_key`、`each_provider_preset_uses_the_shared_protocol_with_its_own_model`
- PTY：`scripts/acceptance_tui.py`、`scripts/acceptance_launch.py`

## 10. 延伸阅读

- [模型接入与流式](../../model-provider/04-engineering/technical-design.md)：`ProviderConfig`、模型目录、Key 脱敏
- [会话持久化](../../session-persistence/04-engineering/technical-design.md)：为什么恢复会话要求模型一致
- [TUI 架构与交互](../../tui-architecture/04-engineering/technical-design.md)：设置页如何与主界面切换
