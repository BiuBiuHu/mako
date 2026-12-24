# 千问 Token Plan 接入：技术方案

## 1. 一句话结论

新增内置 provider `qwen-token-plan`：地址 `https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1`，Key 读环境变量 `QIANWEN_TOKEN_PLAN_API_KEY`，默认模型 `qwen4-max`。它和按量付费的 `qwen` 共用同一套 OpenAI 兼容协议和 DashScope 思考参数，区别只在**域名、Key、模型目录**三处，所以实现上只改了 `crates/mako-sdk/src/config.rs`，没有新增协议代码。

```bash
export QIANWEN_TOKEN_PLAN_API_KEY=sk-sp-...   # 团队版放团队 Key，地址相同
mako tui --provider qwen-token-plan
mako run --provider qwen-token-plan --model glm-5.4 "..."
```

## 2. 要解决的问题

千问 Token Plan 是订阅制套餐（个人版 / 团队版），用 Credits 计量，适合长期评测和日常编码。它和按量付费有几处不同（来源：[千问 AI 平台 · Qwen Code 接入](https://platform.qianwenai.com/docs/developer-guides/clients-and-developer-tools/qwen-code)、[Codex 接入](https://platform.qianwenai.com/docs/developer-guides/clients-and-developer-tools/codex)）：

| 项 | 按量付费（`qwen`） | Token Plan（`qwen-token-plan`） |
|---|---|---|
| 地址 | `dashscope.aliyuncs.com/compatible-mode/v1` | `token-plan.maas.qianwenaiapi.com/compatible-mode/v1` |
| Key | `sk-...`，`DASHSCOPE_API_KEY` | `sk-sp-...`，官方示例用 `QIANWEN_TOKEN_PLAN_API_KEY` |
| Key 是否通用 | — | **不通用**，填错端点直接 401 |
| 模型 | 只有千问 | 千问 + DeepSeek + GLM（团队版还有 Kimi、MiniMax），另有 `auto` 自动路由 |
| 额度 | 按 token 扣费 | 月度额度，用完 429；限流也是 429 |

在 0.9.1 之前，用户只能手写 TOML 把 `qwen` 指向 Token Plan 地址。这样有三个问题：

1. **F2 模型选择器为空**：内置模型目录按域名识别（见 [model-provider 方案 §7](../../model-provider/04-engineering/technical-design.md)），新域名不在白名单里，选择器只剩当前模型。
2. **上下文窗口退回 128k**：`context_window()` 同样只对官方域名查表，`qwen4-max` 本来有 1M 窗口，会被过早压缩。
3. **思考开关失效**：摘要请求需要关思考（`disable_thinking`），原逻辑用 `official_model_choices() == QWEN_MODELS` 判断是不是 DashScope；新域名判断失败后走“未知网关”分支，只有配置里写了 `enable_thinking` 才会被关掉。

## 3. 架构与数据流

协议层完全不变，变的只是 `ProviderConfig` 上几个“按域名推断”的方法：

```
Config::default()                       用户 TOML（可选）
   └─ providers["qwen-token-plan"]          └─ [providers.qwen-token-plan]
            │
            ▼
ProviderConfig.base_url ──host──▶ official_model_choices()
                                     ├─ "dashscope.aliyuncs.com"           → QWEN_MODELS
                                     ├─ "*.cn-beijing.maas.aliyuncs.com"   → QWEN_MODELS
                                     ├─ TOKEN_PLAN_HOST                    → TOKEN_PLAN_MODELS   ← 新增
                                     └─ 其他官方 / 未知                     → … / []
            │
            ├─ model_choices()          F2 选择器列表
            ├─ context_window()         上下文预算（Token Plan 只对 qwen* 查表）
            ├─ dashscope()              ← 新增：QWEN_MODELS 或 TOKEN_PLAN_MODELS
            │     ├─ disable_thinking()       摘要时 enable_thinking=false
            │     └─ omit_thinking_display()  非 qwen4 去掉 thinking_display
            ▼
OpenAiCompatible::request_body_with()  （provider.rs，未改）
```

一次请求的数据流和 `qwen` 完全一致：`extra_body`（`enable_thinking`、`preserve_thinking`、`thinking_display`、`thinking_budget`、`max_completion_tokens`）合并进请求体 → 按模型去掉 `thinking_display` → 需要时关思考、改输出上限 → POST `/chat/completions`。

## 4. 关键代码路径

全部在 `crates/mako-sdk/src/config.rs`：

- `TOKEN_PLAN_HOST`、`TOKEN_PLAN_MODELS`：域名常量和模型目录。目录只收文本对话模型；`qwen-image-*`、`qwen-audio-*`、`wan*`、`happyhorse-*` 走的是图片/语音/视频接口，Chat Completions 用不了，不列。`auto` 放在最后，评测时默认用确定的 `qwen4-max`。
- `Config::default()`：新增一行预设，`extra_body` 与 `qwen` 共用（`"qwen" | "qwen-token-plan"` 分支）。
- `ProviderConfig::official_model_choices()`：`TOKEN_PLAN_HOST => TOKEN_PLAN_MODELS`。按**精确 host** 匹配，`token-plan.maas.qianwenaiapi.com.example.org` 这类仿冒域名不会命中。
- `ProviderConfig::dashscope()`（新）：把“是不是阿里 DashScope 兼容端点”抽成一个方法，`disable_thinking()` 和 `omit_thinking_display()` 都改用它。DashScope 对它托管的所有模型（包括 DeepSeek、GLM）都用 `enable_thinking` 开关思考，所以 Token Plan 上切到 DeepSeek 等模型时关思考仍然用 `enable_thinking=false`，而不是厂商官方的 `thinking.type`。例外是 `glm-5.4`、`glm-5.3`：真实接口对它们的 `enable_thinking=false` 返回 HTTP 400（"restricted to True"），所以 `disable_thinking()` 先查 `DASHSCOPE_ALWAYS_THINKING` 列表，命中就不改请求体并返回 `false`，摘要照常带思考完成。
- `ProviderConfig::omit_thinking_display()`：从“`qwen3.*` 才去掉”改成“DashScope 上非 `qwen4*` 都去掉”。`thinking_display` 是 Qwen4-Max 的扩展参数，Token Plan 上的 DeepSeek/GLM 同样不认识它。
- `ProviderConfig::context_window()`：Token Plan 上只有 `qwen*` 模型查内置窗口表；其他厂商模型在 Token Plan 上的窗口没有公开文档，返回 `None`，由 runtime 用默认 128k 预算（小了只是提前压缩，大了会请求失败）。

其他改动：`apps/mako/src/main.rs` 的 `providers` 命令把名字列宽从 10 调到 16，免得 `qwen-token-plan` 把后面的列挤歪；`examples/mako.example.toml` 增加示例段；`scripts/smoke_real_model.py` 的 `KEY_ENV` 增加映射，可以直接 `--provider qwen-token-plan` 跑真实冒烟。

## 5. 决策与取舍

**为什么是新 provider，而不是让 `qwen` 自动识别 Key 前缀？** 两种 Key 不通用，地址也不同。如果 `qwen` 根据 `sk-sp-` 自动切地址，就是在协议层藏了一个隐式分支，排查 401 时更难看懂；独立 provider 在 `mako providers`、F2 选择器、TUI 凭证保存（按 provider + base_url 存储）里都是清楚的一行。

**为什么 Key 变量叫 `QIANWEN_TOKEN_PLAN_API_KEY`？** 这是官方接入文档里用的名字，用户照着官方文档配好的环境变量可以直接用。团队版官方示例用 `QIANWEN_TOKEN_PLAN_TEAM_API_KEY`，但地址相同，没必要再加一个预设：把团队 Key 放进同一个变量，或者在 TOML 里改 `api_key_env` 即可。

**为什么只接 OpenAI 兼容端点，不接 `/apps/anthropic`？** Mako 目前只有 OpenAI Chat Completions 一种协议实现（`OpenAiCompatible`）。Anthropic Messages 协议的消息结构、工具调用、思考块、流式事件都不同，需要一个新的 `ModelProvider` 实现，工作量和风险都远大于本次改动；而两个端点背后是同一批模型、同一份额度，先走兼容端点不损失能力。

**为什么默认模型是 `qwen4-max` 而不是 `auto`？** 评测要可复现。`auto` 由平台选模型，同一个任务两次可能落到不同模型，窗口和能力都不确定；需要时可以在 F2 里手动选。

**放弃的方案：把 Token Plan 的其他厂商模型也套用官方窗口表。** 例如 `deepseek-v4-pro` 官方是 1M，但托管方可能限制更小，填大了会直接请求失败，所以保守处理。

## 6. 边界与已知限制

- 不支持 Anthropic 协议端点（见上）。
- `preserve_thinking`、`thinking_budget` 是 DashScope 千问参数，切到 Token Plan 上的 DeepSeek/GLM 时依然会发送。2026-12-15 用真实 Key 验证：`glm-5.4`、`deepseek-v4-pro` 带着这些参数完整跑通冒烟测试，没有 400。
- 2026-12-15 真实接口探测 `enable_thinking=false`：`glm-5.4`、`glm-5.3` 返回 400，`glm-5.2`、`deepseek-v4-pro`、`deepseek-v4.1-flash`、`qwen3.8-max`、`auto` 正常。前两个只能带思考做摘要；以后新增的 GLM 模型如果同样报错，要加进 `DASHSCOPE_ALWAYS_THINKING`。
- 额度耗尽和限流都是 429，目前和普通 429 一样走重试，不区分提示。
- `deepseek-v4.1-flash` 是否支持图片输入，文档没有说明，暂按不支持处理（可用 `vision_models` 打开）。

## 7. 测试

| 测试 | 覆盖的需求 |
|---|---|
| `config::…::token_plan_is_a_dashscope_endpoint_with_its_own_key_and_catalog` | 独立 Key 变量、与 `qwen` 相同的思考参数、目录只含文本模型、`qwen4-max` 1M 窗口和图片输入、DeepSeek 上用 `enable_thinking=false` 关思考、GLM-5.4 不发关思考参数、非千问模型窗口未知、`thinking_display` 只给 qwen4 |
| `config::…::all_official_catalogs_have_current_defaults_and_allow_custom_overrides` | 默认模型排第一；用户 `models` 覆盖目录；换成非官方域名时目录消失 |
| `config::…::example_config_keeps_model_choices_when_serialized` | 示例 TOML（含新段）可加载、可校验 |
| `apps/mako/tests/protocol.rs::each_provider_preset_uses_the_shared_protocol_with_its_own_model` | 目录里每个模型都能经本地假服务器完成一次请求 |
| `apps/mako/tests/protocol.rs::model_choices_keep_catalog_metadata_out_of_api_requests_and_use_supported_parameters` | Token Plan 每个模型的请求体参数正确 |
| `scripts/smoke_real_model.py --provider qwen-token-plan` | 真实接口冒烟（需要 Key，手动运行） |
