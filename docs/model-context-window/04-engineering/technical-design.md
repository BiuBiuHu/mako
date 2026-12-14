# 按模型的上下文窗口、DeepSeek 图片输入与提示词中的模型名：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-14 | 初版：上下文预算跟随模型窗口、内置窗口表、`context_window` 配置项、未配置时字节上限随预算放大；`deepseek-flash` 开启图片输入；系统提示词写入当前模型 |

## 1. 一句话结论

Mako 以前对所有模型都用同一个 128k 的上下文预算。现在预算**跟着当前模型走**：优先用用户显式配置，其次查内置的官方窗口表（DeepSeek、通义、智谱、Kimi、MiniMax 的当前模型大多是 1M），都没有时才退回 128k。顺带修了两处同样“跟不上模型”的地方：`deepseek-flash` 官方支持图片但 Mako 不认，系统提示词里没有模型名导致模型答不出“你是什么模型”。

## 2. 要解决的问题

用户用 `deepseek/deepseek-flash` 时，状态栏显示 `2k/128k`，但 DeepSeek 官方文档写的是 1M 上下文、384K 最大输出（[模型与价格](https://api-docs.deepseek.com/quick_start/pricing)，2026-12-14 核对）。这带来三个后果：

1. **过早压缩**：自动压缩在预算的 80% 触发，也就是约 102k token。对一个 1M 窗口的模型，这意味着还剩九成空间时就开始把旧对话变成摘要，白白丢掉细节。
2. **显示错误**：状态栏和 `/context` 的分母是 128k，用户会误以为模型窗口很小。
3. **全局配置无法兼顾**：唯一的办法是在配置里把 `max_context_tokens` 改成 1000000。但它是全局的，切到窗口更小的模型（例如 `glm-4.7` 只有 200k）时就会把超长请求发出去，直接报错。

另外两个相关问题：

4. `deepseek-flash`（当前为 DeepSeek-V4.1-Flash-1214）官方支持图片输入，但不在 `VISION_MODELS` 列表里，Mako 把图片替换成文字占位，也不提供 `view_image` 工具。
5. 用户问“你用的是什么模型”，模型只能回答“系统没有告诉我”。因为系统提示词只写了 `You are Mako, a coding agent`。

关于“模型 ID 是不是太旧”：DeepSeek 用的是滚动别名。`deepseek-flash` 今天（2026-12-14）起指向 DeepSeek-V4.1-Flash-1214，官方[更新日志](https://api-docs.deepseek.com/updates)明确说“直接使用 deepseek-flash 即可访问最新模型”。所以模型 ID 不需要改，需要改的是围绕模型的这些元数据。

## 3. 架构与数据流

### 3.1 预算从哪里来

```
                     ┌───────────────────────────────┐
 mako.toml           │ Config.max_context_tokens      │  Option<usize>，全局显式覆盖
 （可选）             │ ProviderConfig.context_window  │  Option<usize>，单个厂商显式声明
                     └──────────────┬────────────────┘
                                    │
 config.rs 内置表 CONTEXT_WINDOWS ──┤ ProviderConfig::context_window()
 （仅官方 endpoint 生效）            │   = context_window 字段 ?? 官方表[model]
                                    ▼
                     ┌───────────────────────────────┐
                     │ trait ModelProvider            │
                     │   fn context_window() -> Option│  OpenAiCompatible 转发到配置
                     └──────────────┬────────────────┘
                                    ▼
                     ┌───────────────────────────────┐
                     │ Agent::context_budget()        │
                     │   = max_context_tokens 覆盖     │
                     │   ?? provider.context_window() │
                     │   ?? DEFAULT (128k)            │
                     └──┬──────────┬──────────┬──────┘
                        ▼          ▼          ▼
               compact_threshold  context_usage  context_byte_budget
               （80% 触发压缩）   （状态栏/context） （请求字节硬上限）
```

优先级从高到低：

| 来源 | 作用范围 | 典型用途 |
|---|---|---|
| `max_context_tokens`（全局） | 所有厂商、所有模型 | 想省钱，主动把预算压小；测试脚本 |
| `providers.X.context_window` | 该厂商当前选择的模型 | 内置表没有的新模型、自建网关 |
| 内置表 `CONTEXT_WINDOWS` | 官方 endpoint 上的已知模型 | 默认情况，开箱即用 |
| `DEFAULT_MAX_CONTEXT_TOKENS` = 128k | 兜底 | 未知模型、第三方网关 |

### 3.2 切换模型时

`/model` 走 `RuntimeHandle::switch_model` → `Agent::switch_model`，后者把 `self.provider` 换成新的 provider 对象。`context_budget()` 每次使用时现算，**不缓存**，所以切换后下一次 `context_usage()`（`control.rs` 在切换后立刻调用并写入快照）就已经是新模型的窗口，状态栏分母随之变化。

### 3.3 系统提示词里的模型名

```
Agent::new(provider_name, model)
   └─ system = "You are Mako ... Workspace: …\n" + model_line(provider, model) + "\n…"
        ├─ session.messages[0]   （发给模型的那份）
        └─ base_system           （/new、refresh_system、子代理、队友都从它派生）

Agent::switch_model(name, model)
   ├─ old = model_line(旧 provider, 旧 model)
   ├─ new = model_line(name, model)
   ├─ session.messages[0].content.replace(old, new)
   └─ base_system.replace(old, new)
```

`model_line` 生成一整行固定格式的文本：`Underlying model: deepseek/deepseek-flash, called through the deepseek API. When asked which model you are, say so.`

## 4. 关键代码路径

| 位置 | 作用 |
|---|---|
| `crates/mako-sdk/src/config.rs` `CONTEXT_WINDOWS` | 内置官方窗口表，注释里写明核对日期和来源 |
| `config.rs` `ProviderConfig::context_window()` | 显式字段优先；否则仅当 `official_model_choices()` 非空（即官方 host）时查表 |
| `config.rs` `Config::max_context_tokens: Option<usize>` | 由 `usize` 改为 `Option`，未写时不再等于 128k，而是“跟随模型” |
| `config.rs` `VISION_MODELS` | 加入 `deepseek-flash` |
| `crates/mako-sdk/src/provider.rs` `ModelProvider::context_window()` | trait 默认 `None`；`OpenAiCompatible` 转发配置 |
| `crates/mako-runtime/src/agent.rs` `Agent::context_budget()` | 三级回退，见 3.1 |
| `agent.rs` `Agent::context_byte_budget()`、`set_max_context_bytes` | 显式字节上限优先，否则 `max(2MB, 预算 × 4)`，见 5.3 |
| `agent.rs` `model_line()`、`Agent::new`、`Agent::switch_model` | 模型名写入和替换 |
| `crates/mako-runtime/src/agent/compaction.rs` | `compact_threshold`、摘要尾部预算改用 `context_budget()` |
| `crates/mako-runtime/src/agent/usage.rs` | `ContextUsage.max_tokens` 改用 `context_budget()` |
| `config.rs` `Config::max_context_bytes: Option<usize>`、`DEFAULT_MAX_CONTEXT_BYTES` | 字节上限同样区分“没写”和“写了” |
| `apps/mako/src/main.rs` `build_agent` | 把配置的字节上限原样传给 `set_max_context_bytes`；只有写了 `max_context_tokens` 才调用 `set_max_context_tokens` |

## 5. 设计决策与取舍

### 5.1 为什么用内置表，而不是向厂商查询

OpenAI 兼容接口的 `/models` 返回的只有模型 ID，各家都不返回窗口大小；即使将来返回，也会让启动多一次网络请求、离线时退化。内置表的代价是**需要随厂商更新**。这和已有的 `QWEN_MODELS` 等模型目录是同一种维护方式（同一组官方页面，同一次核对），并且有两层兜底：用户可以用 `context_window` 自己声明；表里没有的模型退回保守的 128k，最坏情况只是压缩得早，不会让请求失败。

### 5.2 为什么只对官方 endpoint 查表

同一个模型 ID 在第三方网关上可能被限制成更小的窗口。如果按 ID 无条件查表，用户经网关调用 `deepseek-flash` 时可能把 900k 的请求发过去然后报错。所以 `context_window()` 先检查 `official_model_choices()` 是否非空，这个函数本来就按 host 判断是不是官方地址。网关用户需要的话写 `context_window`。

### 5.3 为什么字节上限要跟着放大

`max_context_bytes`（以前默认固定 2,000,000）是压缩之后的最后一道硬上限。token 估算是 `字节 / 3`，1M 预算的压缩阈值 800k token 约等于 2.4MB，比 2MB 还大。如果不放大，对话会在**压缩之前**先撞上字节上限，报“上下文超过本地字节预算”，大窗口等于没开。

现在的规则和 token 预算一样分“显式”和“自动”：

- 配置里写了 `max_context_bytes`：按写的值固定，用户明确要的限制不被覆盖（`protocol.rs::local_context_budget_stops_before_making_model_request` 依赖这一点）。
- 没写：取 `max(2,000,000, 预算 × 4)`。4 比估算用的 3 多留一些余量，且仍然是有限值，估算失效时依旧能拦住失控的请求。

所以 `Config.max_context_bytes` 也改成了 `Option<usize>`，`Agent` 内部同样存 `Option`，由 `Agent::set_max_context_bytes` 设置；`Agent::new` 的参数仍是显式上限（测试用它构造小上限）。测试 `large_window_is_not_cut_off_by_the_default_byte_guard` 在旧逻辑下会失败（已验证）。

放弃的方案：

- 直接把默认 `max_context_bytes` 调到 4MB。这会让 128k 的模型也失去这道保护，而且下次出现更大的窗口时还要再改。
- 无条件取 `max(配置值, 预算 × 4)`。实现最简单，但用户显式写的小上限会被悄悄放大，违背配置的意义。

### 5.4 为什么全局 `max_context_tokens` 的优先级最高

写了这一项的用户表达的是“我只想用这么多”，通常是为了控制费用或延迟，或者测试脚本需要很小的预算来触发压缩（`scripts/acceptance_context.py`、`scripts/smoke_real_model.py` 都依赖这一点）。如果让模型窗口压过它，这些用法都会失效。代价是：照着旧版示例配置写了 `max_context_tokens = 128000` 的用户，升级后仍然是 128k。示例文件已改为注释掉这一行并说明含义；这类用户删掉这一行即可。`max_context_bytes = 2000000` 同理（旧示例里也写了），想用 1M 窗口需要一并删掉。

为了区分“没写”和“写了 128000”，字段改成了 `Option<usize>`。配置序列化时 `None` 会被省略，TUI 保存配置不会把默认值写回文件，避免“一保存就锁死成 128k”。

### 5.5 1M 预算的成本

预算变大后，自动压缩会晚很多触发，单次请求的输入 token 会更多。DeepSeek 等厂商有前缀缓存，长对话的重复部分计费较低，但仍然比 128k 时更贵、首字更慢。这是用户选择“按官方窗口”带来的预期变化；想控制成本时用全局 `max_context_tokens` 压低即可，`/compact` 也随时可用。

### 5.6 模型名为什么用固定的一整行并做字符串替换

系统提示词有好几个派生路径：`refresh_system` 从 `base_system` 重建并追加项目指令，`enable_approvals` 直接改 `messages[0]`，`/new` 用 `base_system` 重置，子代理和队友克隆 `base_system`。如果把模型名做成某个路径动态拼接，就要改所有路径。把它放进 `base_system` 里，所有派生路径自动带上；切换时对 `messages[0]` 和 `base_system` 各做一次精确的整行替换即可。用一整行（而不是只替换模型 ID）是为了避免误伤：模型 ID 可能恰好出现在项目指令或其他文字里。

放弃的方案：每轮请求前临时插入一条 system 消息。这会破坏厂商的前缀缓存（每轮第一条消息之后多了变化的内容），也会让会话文件和实际请求不一致。

恢复会话（`--resume`）时，`set_session` 用当前进程新生成的 `messages[0]` 替换存档里的，所以模型名总是当前的。

### 5.7 图片支持

`deepseek-flash` 官方标注支持图片输入，`deepseek-v4-pro` 不支持。只把 `deepseek-flash` 加入 `VISION_MODELS`。其他厂商的多模态模型（Kimi K3、MiniMax、GLM-5.3-Flash 等文档也写了多模态）本次没有核对其 OpenAI 兼容接口的图片格式，暂不加入；用户可以用 `vision_models` 自行开启。

## 6. 边界与已知限制

- 内置表会过时。新模型上线后需要更新 `CONTEXT_WINDOWS`，或由用户写 `context_window`。表中没有的 `kimi-k3.1-pro-highspeed`（官方页面未写窗口）按 128k 处理。
- `glm-4.7` 官方按输入长度分档计价，最高档为 `[32K, 200K)`，因此记为 200k。
- 预算仍是估算值（`字节 / 3` 加上一次请求厂商返回的真实 token 数），与厂商实际分词会有偏差，见上下文占用方案。
- 预算只决定**何时压缩**，不限制单次输出长度。
- 模型名来自配置里的模型 ID，是别名时（如 `deepseek-flash`）模型看到的也是别名，不包含具体版本号 `V4.1-Flash-1214`。

## 7. 测试

| 测试 | 覆盖内容 |
|---|---|
| `mako-sdk` `config::tests::context_window_comes_from_override_then_official_table` | 官方表查找、`glm-4.7` 为 200k、未知模型和第三方网关返回 `None`、显式 `context_window` 优先且校验下限、每个内置默认模型都有窗口 |
| `config::tests::max_context_tokens_defaults_and_is_validated` | token 预算未写时为 `None` 且不被序列化，写了就生效，过小报错；字节上限同理 |
| `config::tests::deepseek_flash_accepts_images` | `deepseek-flash` 支持图片，`deepseek-v4-pro` 不支持 |
| `mako-runtime` `tests/model_context.rs::budget_follows_the_model_window_and_switches_with_it` | 1M 窗口 → 预算 1M、压缩阈值 800k；切到未知模型退回 128k；切到 200k 模型随之变化 |
| `model_context.rs::explicit_budget_overrides_every_model_window` | 显式预算在切换模型后仍然生效 |
| `model_context.rs::large_window_is_not_cut_off_by_the_default_byte_guard` | 未配置字节上限时，2.2MB 的对话在 1M 预算下能正常发出（旧逻辑会被 2MB 拦下）；显式配置 2MB 时仍按配置拦下 |
| `model_context.rs::system_prompt_names_the_current_model_after_a_switch` | 请求里的系统提示词包含当前模型，切换后只剩新模型的一行 |
| 既有 `tests/compaction.rs`、`tests/context_usage.rs` | 通过 `set_max_context_tokens` 固定小预算，验证压缩与占用统计不受影响 |
