# 接入 magpie 本机模型网关：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-16 | 初版：内置 `magpie` 供应商；从 magpie 的 settings.json 读网关端口；本机网关免密钥（`magpie-mako`）；从 `/v1/models` 目录取模型列表、上下文窗口和图片能力；请求带 `User-Agent: Mako/<版本>` |

## 1. 一句话结论

[magpie](https://github.com/yetone/magpie) 是一个开源工具，在本机 `127.0.0.1:3425` 开一个模型网关，把用户在 magpie 里加的所有模型（API Key、订阅账号、本地模型、路由组）都放到这一个 OpenAI 兼容端点后面。Mako 现在内置一个名为 `magpie` 的供应商：**不用配置文件、不用填 Key**，启动时向网关要模型目录，用目录里的模型 ID、上下文窗口和图片能力填好这个供应商，之后的对话请求和其他 OpenAI 兼容厂商走完全相同的代码。

```bash
mako tui --provider magpie                   # TUI，用 magpie 目录里的第一个模型
mako run --provider magpie --model claude/claude-opus-5-5 "解释这个仓库"
```

## 2. 要解决的问题

magpie 自己的文档（`docs/integrating.md`）给第三方 agent 列了三个接入层级：

| 层级 | 做法 | 需要改 magpie 吗 |
|---|---|---|
| 1. 直接调用网关 | agent 加一个指向网关的供应商 | 不需要 |
| 2. 在 magpie 的 Agents 页有一行 | 给 magpie 仓库提 PR 写 Go 适配器，由 magpie 改 agent 的配置文件 | 需要 |
| 3. 插件 | 给 magpie 加新的模型来源 | 不需要 |

本次只做第 1 层（用户在线程里选定的范围）。不改之前，Mako 用 magpie 要自己写一份 TOML：

```toml
[providers.magpie]
base_url = "http://127.0.0.1:3425/v1"
model = "deepseek/deepseek-v4-pro"
api_key_env = "MAGPIE_API_KEY"
```

这能跑，但有四个问题：

1. **要知道端口**：magpie 的端口可以在它的 settings.json 里改。
2. **要填 Key**：本机网关其实接受任何 Key，但 Mako 找不到 Key 就弹窗要用户输入，还会写进系统凭证库。
3. **要知道模型 ID**：magpie 的模型 ID 是 `供应商/模型`（如 `claude/claude-opus-5-5`）或路由组名（`group/daily-coding`），因人而异，Mako 没有内置表可查；F2 模型面板里也只有配置里写的那一个。
4. **上下文窗口不对**：网关不是官方 endpoint，Mako 的内置窗口表不生效，所有模型都退回 128k 默认值，1M 的模型白白早压缩，200k 以下的模型反而可能超长。

## 3. 架构与数据流

### 3.1 组件

```
                 ┌──────────────────────── Mako ────────────────────────┐
  settings.json  │ magpie::local_base_url()  ──► Config::default()      │
  (port, 只读)  ─┼─►   内置 providers.magpie（model = "default" 占位）    │
                 │                                                      │
                 │ apps/mako  main.rs::prepare_magpie (run/chat/serve)  │
                 │            ui.rs::refresh_gateways  (TUI 启动、F2)   │
                 │                │                                     │
                 │                ▼                                     │
                 │ magpie::refresh(base, model)                         │
                 │    ├─ gateway_key()  MAGPIE_API_KEY 或 magpie-mako   │
                 │    ├─ fetch_catalog()  GET /v1/models   (3 秒超时)   │
                 │    └─ apply()  填 model / models / context_window /  │
                 │                vision_models                         │
                 │                │                                     │
                 │                ▼                                     │
                 │ OpenAiCompatible（不变） POST /v1/chat/completions   │
                 └────────────────┬─────────────────────────────────────┘
                                  ▼
                     magpie 网关 127.0.0.1:3425 ──► 各厂商 / 订阅 / 本地模型
```

### 3.2 什么算“magpie 网关”

`magpie::is_gateway(p)` 的判断只有一条：`p.api_key_env == "MAGPIE_API_KEY"`。

- 内置预设就是这样标记的；
- 用户自己在 TOML 里写的供应商只要也用这个环境变量名，就自动得到同样的待遇（目录、免密钥），名字、端口随意；
- 不靠端口或 host 判断，因为 magpie 的端口可改，也可以部署在局域网另一台机器上。

### 3.3 启动时（`run` / `chat` / `serve`）

`apps/mako/src/main.rs::prepare_magpie` 在 `Config::load` 之后、`build_agent` 之前执行：

1. 算出本次用的供应商名（`--provider` 或 `default_provider`），不是网关就直接返回，**不发任何请求**；
2. 用 `--base-url`（如果有）覆盖地址，调用 `magpie::refresh(base, --model)`；
3. 成功：把填好的供应商写回 `config.providers`，后面 `select_provider` 和 `build_agent` 照常；
4. 失败：如果模型还是占位符 `default` 且用户没给 `--model`，就没有模型可用，直接报错（“连不上 magpie 网关 …：请先启动 magpie（应用或 magpie serve）”）；否则只在 stderr 打一行警告，按配置继续——用户明确指定了模型时，目录只是锦上添花。

`build_agent` 里取 Key 的顺序变成：调用方传入的 Key → `magpie::gateway_key()` → 环境变量/系统凭证库。

### 3.4 TUI

`apps/mako/src/ui.rs`：

- **启动**：`launch` 先保存一份未修改的配置 `base`，然后 `refresh_gateways` 刷新所有网关供应商（不只是当前选中的，这样 F2 面板里就有 magpie 的全部模型）。只有“选中的就是 magpie、模型是占位符、没有 `--model`、也没要打开选择面板”时，刷新失败才是致命错误；其余情况保持原样，面板里仍能选别的厂商。
- **选择模型（启动面板和 F2）**：打开 F2 面板前再刷新一次目录，magpie 里新加的模型不用重启就能看到；选中 magpie 的模型后，用 `base` 中的原始配置和选中的模型 ID 再 `refresh` 一次，让上下文窗口和图片能力对应新模型。
- **取 Key**：`key_for` 在非强制模式下先问 `gateway_key()`，有就直接返回，凭证来源显示为“magpie 网关”。按“重新输入 Key”（强制模式）仍走原来的输入框，供远程网关使用。

### 3.5 `apply`：目录怎么变成供应商配置

输入：原始配置 `base`、要用的模型（可空）、目录。

| 字段 | 规则 |
|---|---|
| `model` | 指定了就用指定的；是占位符 `default` 就取目录第一个；目录为空则报错“magpie 里还没有可用的对话模型”。指定的 ID 不在目录里也照发（magpie 接受裸 ID） |
| `models` | 用户在 TOML 里写了 `models` 就保留，否则用目录全部 ID（最多 100 个，与 `ProviderConfig::validate` 上限一致） |
| `context_window` | 用户配置的优先；否则用目录里该模型的 `context_window`，小于 4096 的视为无效丢弃；都没有就是 `None`，走全局 128k 默认 |
| `vision_models` | 用户配置的优先；否则目录说该模型的 `modalities` 含 `image` 时设为 `[该模型]` |

**每次都从 `base` 算起**，而不是在上次的结果上改。否则从 1M 的模型切到目录里没写窗口的模型时，会错误地沿用 1M。

### 3.6 端口与 Key

- 端口：`$XDG_CONFIG_HOME/magpie/settings.json`，否则 `~/.config/magpie/settings.json`（Windows 为用户目录下同一路径）的 `port` 字段；读不到或不合法用 3425。**只读，从不写**——magpie 文档明确要求第三方不要写它的文件。
- Key：`MAGPIE_API_KEY` 非空就用它（局域网共享时的网关密钥）；否则网关在本机（`localhost`/`127.0.0.1`/`[::1]`）时用 `magpie-mako`；都不满足返回 `None`，回到普通的凭证流程。magpie 规定本机请求接受任意 Key，并用 `magpie-<应用名>` 在用量统计和路由规则里标识调用方，所以 Mako 的调用会显示为 `mako`。
- `User-Agent: Mako/<版本>`：`provider.rs` 里新增常量 `USER_AGENT`，所有模型请求都带上。对其他厂商无害，对 magpie 是 Key 之外的第二个身份标识。

## 4. 关键代码路径

| 位置 | 作用 |
|---|---|
| `crates/mako-sdk/src/magpie.rs` | 新模块：常量、`local_base_url`、`is_gateway`、`gateway_key`、`CatalogModel`、`parse_catalog`、`fetch_catalog`、`apply`、`refresh` |
| `crates/mako-sdk/src/config.rs::Config::default` | 预设列表后 `chain` 一个 `magpie` 条目，地址来自 `local_base_url()` |
| `crates/mako-sdk/src/provider.rs` | `USER_AGENT` 常量，`OpenAiCompatible::new` 设置 `user_agent` |
| `apps/mako/src/main.rs::prepare_magpie` | 非交互命令启动时刷新目录；`build_agent` 取 Key 时先问 `gateway_key` |
| `apps/mako/src/ui.rs::refresh_gateways` | TUI 启动和 F2 打开面板时刷新所有网关供应商 |
| `apps/mako/src/ui.rs::launch` / `settings` 闭包 | 选中 magpie 模型后按新模型重新 `refresh` |
| `apps/mako/src/ui.rs::key_for` | 本机网关不弹 Key 输入框 |

## 5. 设计决策与取舍

### 5.1 为什么做成内置供应商，而不是只写文档教用户配

内置后，装了 magpie 的用户 `mako tui --provider magpie` 就能用，F2 面板里也直接出现 magpie 的模型。代价只是 `mako providers` 和 `mako init` 生成的模板里多一行。另一个方案“检测到 magpie 在运行就自动切过去”会悄悄改变用户的默认厂商，magpie 自己的接入指南也建议“作为一个额外供应商放在用户已有的供应商旁边，而不是替换它们”，所以没有这样做。

### 5.2 为什么模型列表在运行时向网关要，而不是像其他厂商那样内置

其他厂商的模型表是厂商定的，内置表可以定期更新；magpie 的目录是**用户自己的**（加了哪些 Key、开了哪些订阅、建了哪些路由组），不可能内置。magpie 文档也明确建议“从 `/v1/models` 列，而不是自带列表”。网关在本机，请求很快；3 秒超时保证 magpie 没开时不会卡住启动。

### 5.3 为什么用占位模型 `default`，而不是要求用户必须指定模型

`ProviderConfig` 要求 `model` 非空，预设又不知道用户有哪些模型。占位符让“不写配置直接用”成为可能：有目录就取第一个，没有目录就报一个说清原因的错误。另一种做法是给 `ProviderConfig.model` 改成可空，但会影响所有厂商的校验和序列化，不值得。

### 5.4 为什么用 `api_key_env` 作为“是不是 magpie”的标记

没有给 `ProviderConfig` 加新字段（例如 `kind = "magpie"`）。原因：

- `ProviderConfig` 用了 `deny_unknown_fields`，新字段会让旧版本 Mako 读新配置时报错；
- 同时有另一项工作（自定义模型供应商）在给 `ProviderConfig` 加字段，少动结构体可以减少冲突；
- `MAGPIE_API_KEY` 这个名字本身就说明了是 magpie，语义清楚，用户自定义条目也容易照抄。

### 5.5 为什么本机网关不写系统凭证库

本机 magpie 接受任何 Key，`magpie-mako` 不是秘密。写进凭证库只会多一次系统授权弹窗（Linux 上没有 Secret Service 时还会失败），没有任何安全收益。

### 5.6 为什么失败时大多只警告、不报错

目录只决定模型列表和窗口大小，不影响请求本身能否发出。用户明确给了 `--model` 时，目录拉不到也应该让请求照常发出去，由真正的请求结果（成功，或连接失败）说话。只有“没有任何模型可用”这一种情况必须当场报错。

### 5.7 为什么只用 Chat Completions，不用 magpie 的 Anthropic / Responses 端点

Mako 目前只实现了 OpenAI Chat Completions 协议。magpie 会把 Chat Completions 翻译给任何厂商（包括 Anthropic、Gemini），流式、工具调用和思考内容都包括在内，所以一个协议就够了。

## 6. 边界与已知限制

- **思考强度**：magpie 用各协议自己的字段传思考强度（Chat Completions 是 `reasoning_effort`）。Mako 目前不给 magpie 发这个字段，模型用 magpie 侧的默认值；需要时可在 TOML 的 `extra_body` 里写 `reasoning_effort = "high"`。
- **`max_output_tokens`**：目录里有，但 Mako 目前没有按模型设置输出上限的通用机制，暂未使用。
- **`X-Magpie-Session`**：magpie 支持用这个请求头把一次对话的请求归到一起（路由组可查询选中了哪个模型），本次未接入。
- **远程网关**：局域网 / 反向代理的 magpie 需要 HTTPS（Mako 只允许本机 HTTP）和 `MAGPIE_API_KEY`，需用户自己写 TOML 条目，地址不会自动发现。
- **`MAGPIE_ADDR`**：magpie 可以用这个环境变量改监听地址，Mako 不读它，只读 settings.json 的 `port`。
- **第 2 层接入**（magpie Agents 页上的 Mako 一行）需要给 magpie 仓库提 PR，不在本次范围。

## 7. 测试

| 测试 | 覆盖 |
|---|---|
| `magpie::tests::preset_points_at_the_local_gateway_without_a_key` | 预设地址、占位模型、Key 优先级（环境变量 / 本机默认 / 远程无 Key / 非网关） |
| `magpie::tests::port_comes_from_magpies_settings` | settings.json 的数字和字符串端口、0、越界、坏 JSON |
| `magpie::tests::catalog_fills_models_window_and_vision` | 用 magpie 文档格式的目录：占位符取第一个、窗口、两种 `modalities` 写法、未知窗口和过小窗口、裸 ID |
| `magpie::tests::user_settings_win_over_the_catalog` | 用户的 `models`、`context_window`、`vision_models` 优先 |
| `magpie::tests::empty_catalog_with_placeholder_is_an_error` | 空目录、非法响应 |
| `config::context_budget_tests::...` | 原有“每个内置厂商都有已知窗口”的断言排除 magpie（它的窗口来自目录） |
| `scripts/acceptance_magpie.py` | 真二进制 + 假 magpie 网关（端口写在临时 `XDG_CONFIG_HOME` 的 settings.json 里），无配置文件、无 Key：① `run` 用目录第一个模型，请求带 `Bearer magpie-mako` 和 `Mako/` UA；② `--model` 原样发送，`MAGPIE_API_KEY` 优先；③ 网关没开时报错并提示启动 magpie；④ TUI 不弹 Key 框、状态栏显示 1000k 窗口、F2 面板列出目录里的全部模型、切到 claude 模型后窗口变为 200k |

运行：

```bash
cargo test -p mako-sdk magpie
cargo build --release
work/qa-venv/bin/python scripts/acceptance_magpie.py --binary target/release/mako
```
