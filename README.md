# Mako

用 Rust 编写的 coding agent，采用单仓库 Cargo workspace，提供 SDK、无界面 Runtime、TUI 和 CLI。默认模型是 **Qwen4-Max**，通过配置接入其他支持 OpenAI Chat Completions 和 Function Calling 的国产模型。

已实现模型 → 工具执行 → 结果回传 → 再次决策的任务循环，支持单次任务、多轮聊天、全屏终端界面、JSONL 子进程接口和会话恢复。项目面向本地开发者，当前版本为 0.4.0。未来 GUI 使用 Go + MyGo，通过子进程接口复用 Rust Runtime。

产品名称与命令现统一为 **Mako**。Rust workspace 包为 `mako-sdk`、`mako-runtime`、`mako-tui` 和 `mako`。旧项目 `.han-agent/`、保存的系统凭证与会话仍可读取；新配置写入 `.mako/`，源码目录里的 `./han-agent` 作为兼容入口。GitHub 仓库地址保持不变。

## 安装（无需 Rust）

当前发行版仅支持 **macOS Apple Silicon（M 系列芯片，macOS 11+）**。从 [Mako 官网](https://mako-code.cgj9m4xyjr.chatgpt.site) 公开下载安装包，无需 GitHub 登录或 Rust；官网提供安装步骤、版本说明和 SHA-256 校验文件。

代码仓库继续保持私有。已获得仓库访问权并授权 GitHub CLI 的用户，也可以使用安装脚本：

```sh
installer=$(mktemp)
gh release download --repo BiuBiuHu/codingAgent --pattern install.sh --output "$installer" --clobber && sh "$installer"
rm -f "$installer"
# 新终端中启动
mako
# 检查 / 升级
mako update --check
mako update
```

浏览器手动下载、自定义目录、固定版本、回滚和平台要求见 [安装与升级](docs/installation.md)。安装和更新都校验 SHA-256，普通启动不进行编译。独立 GUI 仍是后续计划。

## 源码开发与快速开始

日常启动使用已经构建的程序，不调用 Cargo，也不需要每次编译：

```sh
./mako
# 指定工作区；编码和测试所需权限在界面中批准
./mako tui --workspace /absolute/path/to/repo
```

本机 `dist/mako` 是可直接运行的 macOS 程序（构建产物不入 Git）。首次从源码克隆、更换机器或更新源码后，执行一次 `./scripts/build.sh`；之后直接启动。只有构建/开发需要 Rust 1.85+ 和 Python 3，日常启动不需要 Rust/Python。发行包默认在 Apple Silicon Mac 本地构建，再上传 GitHub Release，无需运行 Actions。命令工具在 macOS 使用 Unix sh。

也可以选择安装到 Cargo 的全局 bin 目录（安装一次，之后直接运行）：

```sh
cargo install --path apps/mako --locked
export DASHSCOPE_API_KEY='你的百炼 API Key'

# 默认只读，可先用于理解项目
mako run --workspace /absolute/path/to/repo '分析项目结构，找出测试入口'

# 允许实际修改文件
mako run --workspace /absolute/path/to/repo --allow-write \
  '修复 README 中的示例与实际函数签名不一致的问题'

# 允许修改文件并运行测试
mako run --workspace /absolute/path/to/repo --allow-write --allow-shell \
  --session /absolute/path/to/task.session.json \
  '定位并修复单元测试失败的问题，运行相关测试并说明修改'
```

`--allow-write` 开启写文件和精确编辑。`--allow-shell` 单独授予完整用户级命令执行能力，命令本身也可以修改文件。**shell 没有操作系统沙箱，工作目录不限制命令的文件访问范围。** `run` / `chat` 和默认 `serve` 不开放这两项能力；TUI 默认在操作前询问。

百炼的业务空间、地域、按量计费和套餐可能使用不同入口。内置默认入口为 `https://dashscope.aliyuncs.com/compatible-mode/v1`；如控制台要求业务空间专属入口，使用：

```sh
mako run --base-url 'https://你的WorkspaceId.cn-beijing.maas.aliyuncs.com/compatible-mode/v1' \
  --workspace /absolute/path/to/repo '说明这个项目如何启动'
```

这里填写 API 的 base URL，程序会追加 `/chat/completions`，不要填写完整请求地址。API Key 必须属于对应的地域和计费入口。

没有 API Key 时，可运行完全本地的演示：

```sh
python3 examples/offline_demo.py
```

演示启动本机模拟模型服务，让真实 Rust CLI 读取一个有错误的 Python 文件、修改它、执行断言并输出结果。临时项目在演示结束时清理，不调用外部模型。

## 0.3 编码工作台

默认以对话时间线展示工具操作与结果。命令输出包括 stdout、stderr、退出码和超时；非零退出码显示失败。F4 切换工具侧栏，F5 查看工具详情；窄屏自动保留完整对话宽度。模型支持流式增量文本，接口不支持时可在 provider 配置中设置 `streaming = false`。

TUI 每次启动默认创建新会话，并保存到当前工作区的 `.mako/`；保留上次选择的模型。恢复历史会话需显式指定 `--session PATH --resume`。API Key 仍只使用系统凭证库/环境变量，权限仅保存在当前 Runtime 内存。`/new` 创建新会话并保留旧文件；`/search TEXT` 搜索、`/export result.md` 导出。CLI 显式 provider/model/session 参数优先于工作区偏好。

输入支持 Ctrl+J / Alt+Enter 换行、多行编辑、↑↓ 光标/单行历史、Ctrl+U 清空、Ctrl+Z 撤销、Ctrl+R 重做；过长粘贴会明确拒绝并保留原草稿。输入 `/` 发现命令，Tab 补全，F1 帮助，Ctrl+End 返回最新。`/status` 查看模型、工作区、API endpoint 和凭证来源，`/permissions reset` 撤销会话授权。

项目级 `AGENTS.md` / `agent.md`、skills、rules 和 subagents 已实现。使用 `/project`、`/skills`、`/rules`、`/agents` 查看已加载来源，`/reload` 重新加载，`/skill NAME TASK` 或 `$NAME TASK` 激活技能，`/agent NAME TASK` 运行子代理。目录与配置示例见 [项目定制](docs/project-customization.md)。

## TUI 与无界面 Runtime

```sh
# 全屏 TUI：无环境变量时，先在界面输入 API Key
mako tui --workspace /absolute/path/to/repo

# MyGo 等宿主通过 stdin/stdout JSONL 控制并响应权限审批，不启动终端界面
mako serve --workspace /absolute/path/to/repo --ask-permissions

# 开发命令，仅调试源码时使用；日常使用上面的 ./mako
cargo run -- tui --workspace /absolute/path/to/repo
```

TUI 启动时优先读取环境变量，其次读取系统凭证库；都没有时显示遮罩输入页。按 Enter 将 Key 保存到系统凭证库，下次启动自动读取。macOS 使用 Keychain，Windows 使用 Credential Manager，Linux 使用桌面 Secret Service。凭证按厂商与 API base URL 分开保存，不写入项目、配置、会话或环境变量。保存失败会留在设置页并提示；Ctrl+R 可明确选择仅本次使用。输入仅做格式检查，实际鉴权结果在发送任务后显示。

| 操作 | 入口 |
| --- | --- |
| 切换厂商 / 模型 ID | F2 或 `/model`；↑↓ 选厂商，直接编辑模型 ID，Ctrl+U 清空 |
| 操作前权限审批 | 写文件 / 执行命令前自动弹出；1/2/3 选择，Enter 确认；Esc 拒绝 |
| 更新并保存 API Key | F3 或 `/key`；启动时也可用 `--configure-key` |
| 启动时选择模型 | `./mako tui --select-model` |
| 滚动对话 / 工具记录 | 鼠标滚轮；或 Tab 切换区域后 PgUp / PgDn |
| 回到最新消息 | Ctrl+End；草稿为空时也可用 End |
| 查看帮助 | F1 / `/help`（本地面板，Esc 关闭，不调用模型） |
| 多行、发送、取消、退出 | Shift+Enter / 粘贴、Enter、Ctrl+C / Esc、Ctrl+Q |

TUI 默认提供交互式权限审批，无需退出或重启。弹窗显示实际工具名、工作区和完整参数（可滚动），支持仅本次允许、本次会话允许同类操作、拒绝，默认选中拒绝。会话允许只保存在当前进程内，写文件与 Shell 分开授权；重启或恢复会话后重新询问。审批期间 Ctrl+C 取消任务，Ctrl+Q 清理后退出。已有 `--allow-write` / `--allow-shell` 参数仍可预授权并跳过对应询问。

切换模型或更新 Key 只允许在任务空闲时进行，已有对话和工具结果保留；旧 provider 的推理/密文扩展会清除，避免跨模型误用。取消面板保持原配置。手动更新的 Key 立即用于本次运行；下一次启动若有环境变量，它仍优先于已保存值。默认启动会记住当前工作区的模型，开启新会话；显式 `--session PATH --resume` 恢复历史并校验文件的 provider/model。

对话区渲染 Markdown 标题、粗体、列表、行内代码和有背景区分的代码块；长内容按终端宽度换行。阅读历史时新答案不会把视口拉走，End 返回最新。输入区固定，终端大小变化时重新排版。目前未提供完整 GFM 表格/图片渲染或代码语言级着色。部分终端无法区分 Shift+Enter，可粘贴多行任务。

TUI 需要真实交互终端；脚本使用 `run` 或 `serve`。退出会等待任务取消和清理，并恢复终端状态。

`serve` 与 TUI 使用同一 Rust Runtime；MyGo GUI 尚未实现窗口。本轮已实现跨语言接入需要的命令、事件和传输接口，详见 [多包架构](docs/architecture.md) 和 [JSONL 协议](docs/runtime-protocol.md)。

## 多轮对话与恢复

```sh
mako chat --workspace /absolute/path/to/repo --allow-write \
  --session /absolute/path/to/chat.session.json

mako chat --workspace /absolute/path/to/repo --allow-write \
  --session /absolute/path/to/chat.session.json --resume
```

输入 `/exit` 退出，`/help` 查看帮助。单次任务也可以使用 `--resume --session ...`，附加“继续”等任务说明。

会话以 JSON 原子保存，校验 provider、模型、工作目录和工具调用配对。每个完整工具批次后保存一次，最终回答后再保存一次。恢复时使用本次启动的权限，不沿用旧权限。文件包含任务、工具输出、读取的代码及模型扩展字段，请保存在合适的位置。

通过 Runtime 取消任务时，会为已返回工具批次中的中止项和未执行项补齐取消结果后保存会话。强制杀进程、断电或崩溃时，已完成的修改仍可能未记录到检查点。恢复前应检查实际文件状态；程序不提供事务回滚或“恰好一次”执行。多个进程不要共用一个会话文件。

## 厂商与配置

```sh
mako providers
mako init --path mako.toml
mako --config mako.toml run --provider deepseek \
  --workspace /absolute/path/to/repo '检查错误处理逻辑'
```

CLI 优先读取配置指定的环境变量，也可复用 TUI 保存的系统凭证。TUI 支持设置页输入、保存和更新。Key 不写入配置文件。配置必须用 `--config` 显式加载，不自动信任待分析仓库中的配置。

| provider | 内置模型示例 | API Key 环境变量 |
| --- | --- | --- |
| `qwen`（默认） | `qwen4-max`；可选 `qwen3.8-max`、`qwen3.7-plus`、`qwen3.8-flash`、`qwen3.7-flash` | `DASHSCOPE_API_KEY` |
| `deepseek` | `deepseek-flash`、`deepseek-v4-pro` | `DEEPSEEK_API_KEY` |
| `glm` | `glm-5.4`；可选 `glm-5.3`、`glm-5.3-flash`、`glm-5.3-flashx`、`glm-5.2`、`glm-4.7` | `ZAI_API_KEY` |
| `kimi` | `kimi-k3.1-pro`、`kimi-k3.1-pro-highspeed`、`kimi-k3` | `MOONSHOT_API_KEY` |
| `minimax` | `MiniMax-M4`、`MiniMax-M3.1-Flash`、`MiniMax-M3` | `MINIMAX_API_KEY` |

F2 模型面板用 ↑ / ↓ 选择厂商和模型，也可直接编辑模型 ID。每个 provider 可配置 `models = ["model-a", "model-b"]` 扩展选择列表；当前配置的 `model` 始终可选。五家官方入口的内置列表核实于 2026-12-11，只列出可用于聊天与工具调用的型号，来源见文末；自定义网关使用其配置列表，不自动套用官方模型 ID。Kimi 默认值已从官方下线的 `kimi-k2.5` 更新为 `kimi-k3.1-pro`；已有偏好中的模型仍保留，可用 F2 重新选择。

模型 ID 及可用权限以厂商当前文档和账户为准。已用本地协议测试验证五组预设；**尚未用真实厂商凭证完成线上联调**。可使用 `--model`、`--base-url` 覆盖入口或模型，也可在 TOML 中添加任意新 provider：

```toml
default_provider = "my-provider"
max_steps = 30
timeout_secs = 180
max_context_bytes = 2000000
max_context_tokens = 128000

[providers.my-provider]
base_url = "https://your-gateway.example/v1"
model = "your-tool-capable-model"
api_key_env = "MY_MODEL_API_KEY"

[providers.my-provider.extra_body]
max_tokens = 8192
```

加载配置时，提供的 `providers` 表替换内置 provider 列表。完整示例见 `examples/mako.example.toml`。

### Qwen4-Max 专项适配

默认请求带有：

```toml
[providers.qwen.extra_body]
enable_thinking = true
preserve_thinking = true
thinking_display = "summarized"
thinking_budget = 8192
max_completion_tokens = 32768
```

默认预算在推理和输出之间保留空间。需要更长推理可调整这两个预算及 `timeout_secs`，两者不是 token 费用上限。若关闭思考，设置 `enable_thinking = false`，并移除 `thinking_display`、`thinking_budget`、`preserve_thinking`，按实际模型支持配置。

`reasoning_content`、`encrypted_content`、`reasoning_details` 等消息扩展字段会在后续请求与会话文件中保留，不混入最终回答。对 Qwen4-Max，摘要模式的历史密文需要原样回传。

`extra_body` 支持厂商特有的思考参数和采样参数，但不能覆盖 agent 管理的 `messages`、`tools`、`model`、`tool_choice`、`stream`、`n`。首版使用非流式调用，不自动设置 temperature，以便让厂商使用适合该模型的默认值。

## 工具

| 工具 | 行为 |
| --- | --- |
| `list_files` | 列出文件，默认深度 8，最多 500 个；遵循 `.gitignore`，跳过隐藏文件和常见构建目录 |
| `read_file` | UTF-8 文本读取，带行号，支持起始行和最多 400 行分页 |
| `grep` | 正则搜索文件内容（Rust regex 语法，线性时间，无回溯爆炸）；支持 `glob` 文件过滤、忽略大小写、`literal` 字面量、0–10 行上下文，输出匹配行 / 文件列表 / 按文件计数，默认最多 100 条；无法读取的条目跳过并计入 `skipped`。取代原 `search`（仍可执行以兼容旧配置），见 [grep / glob 技术方案](docs/grep-glob/04-engineering/technical-design.md) |
| `glob` | 按模式找文件（如 `**/*.rs`；不含 `/` 的模式按文件名匹配），按修改时间从新到旧，默认最多 200 个 |
| `write_file` | 原子创建/覆盖文件，自动创建父目录 |
| `edit_file` | 旧文本必须唯一匹配后才写入，避免误改多处 |
| `run_command` | 工作目录中运行 shell，返回退出码/stdout/stderr，超时 1–120 秒 |

文件工具拒绝绝对路径、`..`、符号链接路径；写入拒绝 `.git` 路径和硬链接目标，保留已有文件权限，新文件按 umask 创建（通常 0644）。文本文件上限 2 MiB，读取与命令输出有截断上限。搜索有文件数量和累计字节预算。目录扫描跳过隐藏文件，显式 `read_file` 仍可读取工作区内的隐藏文本文件。

路径校验适用于可信、没有并发恶意文件替换的本地工作区，不是 OS 安全隔离。Unix 下 shell 超时或取消会清理专用进程组，Windows 使用 Job Object；主动脱离进程组的程序不在该保证范围内。命令本身结束后，仍占用输出管道的后台进程最多再等 2 秒，随后被终止，结果仍按正常退出返回并附 `note`。超时结果保留已产生的输出。`.git` 写保护按不区分大小写匹配，并覆盖 Windows 的尾随点/空格、数据流和 8.3 短名写法。

## 脚本使用与错误处理

```sh
mako run --workspace /absolute/path/to/repo --json '找出测试入口'

# stdin 输入多行任务
cat task.txt | mako run --workspace /absolute/path/to/repo -
```

`--json` 将结果 `{text, steps, usage}` 写入 stdout，状态和工具日志写入 stderr。失败返回退出码 1，Ctrl-C 返回 130。模型工具参数错误会作为失败工具结果回传，让模型修正。

HTTP 429 与 5xx 最多请求三次，使用有上限的 Retry-After/退避；鉴权错误和格式错误直接失败。错误响应会遮蔽当前 API Key。截断输出、内容过滤和非正常结束不会执行该轮工具调用。工具 ID 必须非空、唯一，单轮最多 32 个，按返回顺序串行执行以保持读写依赖。

`max_steps` 限制模型调用轮数（默认 30）。`max_context_tokens`（默认 128000）是上下文 token 预算：以厂商返回的 `prompt_tokens` 为准、新消息按字节 ÷ 3 估算，达到 80% 时自动压缩（先裁剪旧工具输出，仍超限再由当前模型生成摘要，保留最近约 30% 原文）。压缩前的完整会话归档为 `<会话文件>.compact-N.json`。也可以用 `/compact [重点]` 手动压缩（TUI 与 chat 均可）。每个任务最多自动压缩 3 次；`max_context_bytes` 是最后的字节硬上限，超过时报错。设计说明见 [上下文压缩技术方案](docs/context-compaction/04-engineering/technical-design.md)。

多步骤任务中，模型会用 `update_todos` 维护待办清单（TUI 显示 ☐ / ▶ / ☑，清单随会话保存，压缩后不丢失）。`/plan [任务]` 进入计划模式：只能读和搜索，写文件、命令和子代理都被隐藏且在执行前拦截；模型调研后用 `present_plan` 提交计划，`/approve [补充说明]` 批准并开始执行，`/plan off` 退出。设计说明见 [待办清单与计划模式技术方案](docs/todos-plan-mode/04-engineering/technical-design.md)。

`/init [重点]` 让模型调研项目（README、构建清单、CI、已有的 AI 规则文件），生成或改进根目录指令文件：已有 `AGENTS.md`/`CLAUDE.md` 等生效文件时就地改进，否则新建 `AGENTS.md`。写入走正常的权限与审批，成功后自动重新加载。设计说明见 [/init 技术方案](docs/init-command/04-engineering/technical-design.md)。

任务执行中可以继续输入并按 Enter **插话**：消息在下一步（下一次调用模型前）送达，不中断当前任务；模型已经答完时会多跑一轮来回应。任务被取消或失败时，未送达的插话会放回输入框。`serve` 宿主使用 `steer` 命令。设计说明见 [运行中插话技术方案](docs/mid-run-steering/04-engineering/technical-design.md)。

状态栏常驻显示上下文占用（如 `上下文 23% · 29k/128k`，接近压缩阈值变黄、达到阈值变红），数字与自动压缩的判断依据一致，优先使用厂商返回的 prompt token。`/context` 查看明细：system 提示、工具定义、各类消息的估算占用，以及最大的 5 条工具结果。设计说明见 [上下文占用技术方案](docs/context-usage/04-engineering/technical-design.md)。当前不包含 MCP、沙箱或自动 Git 回滚。

## 结构与扩展

```text
Cargo.toml                     workspace、版本与公共依赖
crates/mako-sdk/           模型协议、配置、厂商适配、工具接口和实现
crates/mako-runtime/       任务循环、会话、取消控制、命令和事件契约
crates/mako-tui/           Ratatui 终端前端
apps/mako/                 CLI 启动和 JSONL sidecar
apps/mako-gui/             MyGo 接入规划，GUI 窗口尚未实现
```

SDK 和 Runtime 不依赖终端 UI。自定义工具实现 `ToolExecutor`，自定义前端通过 `RuntimeHandle` 提交任务和订阅事件。Runtime 同时只执行一个任务，使用 run_id 防止过期取消。事件有 sequence，可通过快照恢复当前状态；任务事件与模型增量文本均通过 Runtime 事件传递。

不需要 TUI 时，可运行 `cargo build -p mako --no-default-features --release --locked`。各包可独立构建和测试，详见架构文档。

新增 OpenAI 兼容厂商只需添加配置；不同协议可实现 `ModelProvider::complete`，转为公共 `Message/Completion` 类型后复用任务循环。原生 Anthropic/Responses 协议尚未实现。

## 开发验证

为控制 Actions 用量，所有工作流仅手动触发，push / PR 不自动运行。构建和验收仅针对 macOS Apple Silicon，默认在本机执行：

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

本地发版：在干净的候选提交上执行 `./scripts/release_local.sh`，生成 `dist/release-<版本>/` 中的五个文件（压缩包、独立二进制、安装脚本、manifest、摘要）。脚本执行格式、Clippy、workspace 测试和安装验收，不上传、不自动发布；提交与发布步骤见[发布方案](docs/cli-distribution/06-ops/release-plan.md)。

自动化测试使用本地模拟 HTTP 服务和临时目录，不需要真实 API Key。包含真实 CLI 到 HTTP 到文件修改的集成测试、思考密文回传、多工具结果配对、429 重试/401 脱敏、权限拒绝、路径越界、符号链接/硬链接、唯一替换、忽略规则、进程超时清理和会话恢复。

## TUI 场景验收

本轮记录见 [tui-usability](docs/tui-usability/04-engineering/evidence-manifest.md)。可复现实测脚本（macOS，使用专用原生 Keychain 假凭证，结束时删除）：

```sh
uv venv work/qa-venv
uv pip install --python work/qa-venv/bin/python pyte
./scripts/build.sh
work/qa-venv/bin/python scripts/acceptance_tui.py --binary ./mako
```

脚本会在 `work/tui-acceptance/workspace/index.html` 创建页面，保留终端快照与脱敏请求证据。模型响应由本地 fixture 提供，不请求真实厂商 API；Rust 任务循环、文件工具、shell、鼠标/键盘、系统 Keychain 和进程重启均使用真实实现。

P1 功能的 PTY 验收（Linux/macOS，本地 fixture，无需 Key）：

```sh
for s in planning init steering context approvals workbench; do
  work/qa-venv/bin/python scripts/acceptance_$s.py --binary target/release/mako
done
```

## 真实模型冒烟测试

以上测试都使用假模型。`scripts/smoke_real_model.py` 用 release 二进制调用真实厂商，在临时工作区跑 7 个场景：简单问答、读取文件里的随机口令、找函数定义、精确修改、多步骤待办、计划模式不改文件、`/compact` 归档。硬检查只看实际效果（文件内容、会话结构、归档），模型是否用了 `grep`、待办清单等新能力只记为警告。会产生少量 API 费用。

```sh
export DASHSCOPE_API_KEY=...        # 或 DEEPSEEK_API_KEY / ZAI_API_KEY / MOONSHOT_API_KEY / MINIMAX_API_KEY
python3 scripts/smoke_real_model.py --binary target/release/mako --provider qwen [--model ID] [--only read,edit]
python3 scripts/smoke_real_model.py --binary target/release/mako --self-test   # 只验证脚本本身，不花钱
```

报告写入 `work/smoke-report.json`；退出码 0 表示全部硬检查通过，1 表示有失败，2 表示缺少 Key 等准备问题。GitHub 上可以手动触发 `Real model smoke test` workflow（需要在仓库 Secrets 中配置对应 Key）。设计说明见 [真实模型冒烟测试技术方案](docs/real-model-smoke/04-engineering/technical-design.md)。

## 官方接口依据

模型列表核实日期：2026-12-11。具体模型可用性、计费与配额以各自控制台为准。切换 Qwen3.7/3.8 时不发送 Qwen4-Max 专用的 `thinking_display` 摘要参数，其余思考控制保留。

- [Qwen 模型列表](https://help.aliyun.com/zh/model-studio/models)
- [Qwen Chat Completions 参数](https://help.aliyun.com/zh/model-studio/qwen-api-via-openai-chat-completions)
- [DeepSeek 当前模型](https://api-docs.deepseek.com/quick_start/pricing)
- [Kimi 当前模型与下线说明](https://platform.kimi.com/docs/models)
- [MiniMax OpenAI 兼容接口与模型](https://platform.minimax.cn/docs/api-reference/text-openai-api)
- [智谱模型概览](https://docs.bigmodel.cn/cn/guide/start/model-overview)

- [Qwen4-Max 模型与参数](https://help.aliyun.cn/zh/model-studio/qwen4-max)
- [百炼 Chat Completions 兼容接口](https://help.aliyun.com/zh/model-studio/compatibility-of-openai-with-dashscope)
- [Qwen4 推理摘要与加密回传](https://help.aliyun.com/en/model-studio/cot-summary)
- [DeepSeek 工具调用](https://api-docs.deepseek.com/guides/tool_calls/)
- [智谱 OpenAI 兼容接口](https://docs.bigmodel.cn/cn/guide/develop/openai/introduction)
- [Kimi 官方 API 排障与国内外入口](https://www.kimi.com/help/kimi-api/api-troubleshooting)
- [MiniMax 官方 Agent 配置与 OpenAI 入口](https://github.com/MiniMax-AI/Mini-Agent/blob/main/mini_agent/config/config-example.yaml)

MIT License。
