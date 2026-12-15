# 模型 ID 没过时，过时的是模型周围的“元数据”：从 deepseek-flash 的 `2k/128k` 说起

> 对应修复：[PR #35](https://github.com/BiuBiuHu/mako/pull/35)（2026-12-14）
> 技术方案：[model-context-window](../model-context-window/04-engineering/technical-design.md)
> 关键词：滚动别名、上下文窗口、自动压缩阈值、`Option` 区分“没写”和“写了”、系统提示词

## 1. 现象

用 `deepseek/deepseek-flash` 跑 Mako，状态栏显示 `2k/128k`。但 DeepSeek 官方文档写的是 **1M 上下文、384K 最大输出**（[模型与价格](https://api-docs.deepseek.com/quick_start/pricing)，2026-12-14 核对）。

同时冒出来两个看起来不相关的问题：

- `deepseek-flash` 官方支持图片输入，Mako 却把图片替换成文字占位，也不提供 `view_image` 工具。
- 问模型“你是什么模型”，它只能回答“系统没有告诉我”。

第一反应往往是：**是不是模型 ID 太旧了？**

## 2. 先排除最显眼的嫌疑：模型 ID

DeepSeek 用的是**滚动别名**。`deepseek-flash` 从 2026-12-14 起指向 DeepSeek-V4.1-Flash-1214，官方[更新日志](https://api-docs.deepseek.com/updates)明确说“直接使用 deepseek-flash 即可访问最新模型”。

也就是说，请求已经打到最新模型了，ID 一个字都不用改。真正“没跟上”的，是 Mako 里**围绕模型的元数据**：

| 元数据 | 修复前 | 实际 |
|---|---|---|
| 上下文窗口 | 所有模型统一 128k | DeepSeek、通义、智谱、Kimi、MiniMax 当前模型大多 1M，`glm-4.7` 是 200k |
| 是否支持图片 | `VISION_MODELS` 里没有 `deepseek-flash` | 官方支持（`deepseek-v4-pro` 不支持） |
| 模型名 | 系统提示词只写 `You are Mako, a coding agent` | 模型不知道自己是谁 |

> 经验一：遇到“模型表现不对”，先区分是**请求发错了**（ID、参数）还是**本地对模型的认知错了**（窗口、能力、提示词）。滚动别名让前者几乎不会出错，后者却需要人维护。

## 3. 根因：一个全局常量冒充了“模型属性”

修复前，128k 是全局配置 `max_context_tokens` 的默认值。它同时决定两件事：

```
max_context_tokens (128k)
  ├─ 自动压缩阈值：80% ≈ 102k token 就开始把旧对话变成摘要
  └─ 状态栏 / /context 的分母
```

对 1M 窗口的模型，这意味着：

1. **过早压缩**：还剩九成空间时就开始丢细节。
2. **显示错误**：用户以为窗口很小。
3. **全局配置无法兼顾**：把它改成 1000000，切到 `glm-4.7`（200k）时就会发出超长请求直接报错。

窗口大小本来是**模型的属性**，却被做成了**全局的配置**。这才是根因。

## 4. 方案：预算跟着模型走

### 4.1 四级来源，按优先级回退

```
Agent::context_budget()
  = 全局 max_context_tokens（用户显式写了才有）
  ?? provider.context_window()
       = providers.X.context_window（单个厂商显式声明）
       ?? 内置官方窗口表 CONTEXT_WINDOWS（仅官方 endpoint）
  ?? DEFAULT_MAX_CONTEXT_TOKENS = 128k（兜底）
```

对应代码（`crates/mako-runtime/src/agent.rs`）：

```rust
pub(crate) fn context_budget(&self) -> usize {
    self.max_context_tokens
        .or_else(|| self.provider.context_window())
        .unwrap_or(mako_sdk::config::DEFAULT_MAX_CONTEXT_TOKENS)
}
```

它**每次使用时现算、不缓存**。所以 `/model` 切换模型后，不需要任何额外的“同步”代码，下一次 `context_usage()` 就是新模型的窗口。

> 经验二：能现算的派生值就不要缓存。缓存意味着要在每个修改点记得更新它。

### 4.2 为什么是内置表，而不是问厂商

OpenAI 兼容接口的 `/models` 只返回模型 ID，各家都不返回窗口大小；就算将来返回，也会让启动多一次网络请求、离线时退化。内置表的代价是要随厂商更新，这和 Mako 已有的 `QWEN_MODELS` 等模型目录是同一种维护方式。兜底有两层：用户可以写 `context_window`；表里没有的模型退回 128k，最坏情况只是压缩得早，不会让请求失败。

### 4.3 为什么只对官方 endpoint 查表

同一个模型 ID 在第三方网关上可能被限制成更小的窗口。如果无条件按 ID 查表，用户经网关调用 `deepseek-flash` 时可能把 900k 的请求发过去然后报错。所以 `ProviderConfig::context_window()` 先看 `official_model_choices()` 是否非空（这个函数本来就按 host 判断是不是官方地址）。

> 经验三：同一个名字在不同地方可能代表不同的东西。查表前先确认“这张表在这里成立”。

### 4.4 一个藏得很深的连带问题：字节上限

只改 token 预算还不够。Mako 还有一道 `max_context_bytes`（以前固定 2,000,000）作为最后的硬上限。token 估算是 `字节 ÷ 3`，1M 预算的压缩阈值 800k token ≈ 2.4MB，**比 2MB 还大**。不处理的话，对话会在压缩之前先撞上字节上限，大窗口等于没开。

规则改成和 token 预算一样分“显式”和“自动”：

- 配置里写了 `max_context_bytes`：按写的值，用户明确要的限制不被覆盖；
- 没写：取 `max(2,000,000, 预算 × 4)`。4 比估算用的 3 多留余量，又仍是有限值。

放弃的两个方案很值得对比：

| 方案 | 为什么不选 |
|---|---|
| 默认值直接调到 4MB | 128k 的模型也失去保护，下次出更大的窗口还要再改 |
| 无条件取 `max(配置值, 预算 × 4)` | 用户显式写的小上限被悄悄放大，违背配置的意义 |

测试 `large_window_is_not_cut_off_by_the_default_byte_guard` 在旧逻辑下会失败，这正是这个连带问题的证据。

### 4.5 `usize` 改成 `Option<usize>`：区分“没写”和“写了 128000”

旧代码里 `max_context_tokens: usize`，默认 128000。这样就分不清用户是**没写**还是**明确写了 128000**。改成 `Option<usize>` 之后：

- `None` 表示“跟随模型”；
- 序列化时 `None` 被省略，TUI 保存配置不会把默认值写回文件，避免“一保存就锁死成 128k”。

全局 `max_context_tokens` 被放在**最高优先级**，因为写了它的人表达的是“我只想用这么多”（控制费用、测试脚本需要小预算触发压缩）。代价是照着旧版示例写过 `max_context_tokens = 128000` 的用户升级后仍是 128k，需要删掉这一行；示例文件已改为注释掉并说明。

> 经验四：配置项的默认值一旦被“物化”成一个具体数字，就丢失了“用户没表态”这个信息。用 `Option` 把它保留下来。

### 4.6 模型名：为什么是一整行固定文本 + 字符串替换

系统提示词有好几个派生路径：`refresh_system`、`enable_approvals`、`/new`、子代理和队友都从 `base_system` 派生。如果把模型名放在某条路径里动态拼接，就要改所有路径。现在的做法是在 `Agent::new` 里把下面这一行写进 `base_system`：

```rust
pub(crate) fn model_line(provider: &str, model: &str) -> String {
    format!(
        "Underlying model: {provider}/{model}, called through the {provider} API. When asked which model you are, say so."
    )
}
```

切换模型时，对 `messages[0]` 和 `base_system` 各做一次**整行**替换。用整行而不是只替换模型 ID，是为了不误伤项目指令里恰好出现的同名字符串。

放弃的方案是“每轮请求前临时插入一条 system 消息”：它会破坏厂商的前缀缓存（每轮开头多了变化的内容），还会让会话文件和实际请求不一致。

### 4.7 图片

只把 `deepseek-flash` 加进 `VISION_MODELS`。其他厂商的多模态模型这次没有核对其 OpenAI 兼容接口的图片格式，不贸然加入，用户可以用 `vision_models` 自行开启。

## 5. 验证

- `crates/mako-runtime/tests/model_context.rs` 4 个测试：1M 窗口 → 压缩阈值 800k；切到未知模型退回 128k；切到 200k 模型随之变化；显式预算切换后仍生效；2.2MB 对话在 1M 预算下能发出；切换后系统提示词只剩新模型的一行。
- `config.rs` 测试：官方表查找、第三方网关返回 `None`、`deepseek-flash` 支持图片而 `deepseek-v4-pro` 不支持。
- 没有用真实 DeepSeek Key 冒烟（云端会话没有 Key）。

## 6. 留下的限制

- 内置表会过时。`kimi-k3.1-pro-highspeed` 官方没写窗口，按 128k 处理。
- 预算变大后压缩触发更晚，长对话单次请求更贵、首字更慢。想控制成本就用全局 `max_context_tokens` 压低。
- 模型看到的是别名 `deepseek-flash`，不知道具体版本号 `V4.1-Flash-1214`。

## 7. 可以带走的经验

1. 先分清“请求错了”还是“本地认知错了”。滚动别名下，ID 通常没问题。
2. 模型属性（窗口、能力）不该做成全局配置。
3. 修一个上限时，顺着数据流检查**所有**相关上限，字节上限就是这样被发现的。
4. 用 `Option` 区分“没写”和“写了默认值”。
5. 能现算的值不缓存；提示词里需要替换的内容做成可精确匹配的整行。
