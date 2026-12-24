# 图片多模态输入：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-13 | 初版：消息图片附件、OpenAI 兼容 `image_url` 序列化、`view_image` 工具、TUI 粘贴/拖入/剪贴板附图、`run --image`、模型视觉能力判断 |
| v1.0 | 2026-12-24 | 补充关键代码路径与测试对照 |

## 1. 结论

Mako 支持把图片交给支持视觉的模型（默认的 `qwen4-max` 就支持文本 + 图片输入）：

- **用户附图**：TUI 里按 Ctrl+V（Windows Terminal 下用 Alt+V）粘贴剪贴板截图；把图片文件拖进终端或粘贴图片路径会自动变成附件；也可以用 `/image 路径`。附件显示在输入框标题上，空输入框按 Backspace 删除最后一张。非交互模式用 `mako run --image a.png "..."`，`serve` 协议的 `submit` 命令新增可选 `images` 字段。
- **模型看图**：新增只读工具 `view_image { path }`，模型可以自己打开工作区里的截图、设计稿、报错图片。
- **发送格式**：请求时把带图片的消息展开成 OpenAI 兼容的 content parts：`[{type:text}, {type:image_url, image_url:{url:"data:image/png;base64,..."}}]`。
- **能力判断**：只有声明支持视觉的模型才会附图、才会看到 `view_image` 工具；不支持的模型收到的是文字占位，不会因为一张图片让整个会话从此报 400。

## 2. 背景与问题

此前消息内容只有字符串（`content: Option<String>`），`read_file` 遇到图片直接报“文件不是 UTF-8 文本”，TUI 的粘贴只处理文本。用户想让 Agent 看报错截图、UI 设计稿、图表时，只能用文字描述。主流 coding agent（Claude Code、Codex）都支持粘贴截图和由模型读取图片文件。

## 3. 目标与非目标

**目标**

1. 用户在 TUI、`run`、`serve` 三种宿主里都能把图片随消息发出。
2. 模型能通过工具主动读取工作区图片。
3. 会话保存/恢复后图片仍然可用，而会话 JSON 不会因为图片暴涨。
4. 切到不支持视觉的模型后会话仍然能继续。
5. 改动集中，不重写已有的文本处理（压缩、历史、导出、token 估算）。

**非目标**

- 图片生成、图片编辑、视频、音频。
- 在本地缩放或重新编码图片（不引入图像处理库，见 4.6）。
- 子代理看图：子代理是短小的代码探索任务，暂不提供 `view_image`。
- 运行中插话附图：插话仍然只支持文字（见 4.8）。

## 4. 关键决策与理由

### 4.1 消息结构：加一个图片附件字段，而不是把 `content` 改成枚举

| 方案 | 问题 |
|---|---|
| A. 把 `content` 改成 `Text(String) \| Parts(Vec<Part>)` | 运行时、TUI、压缩、历史导出、token 估算、测试里有几十处直接读 `content` 字符串，全都要改；与并行开发的其他功能（MCP）冲突面大；会话文件格式也会变 |
| **B. `Message` 新增 `images: Vec<ImageRef>`，`content` 仍是文字（选用）** | 所有按文字处理消息的代码无需改动；只在发请求的那一刻把文字 + 图片展开成 content parts |

字段在 JSON 里名为 `mako_images`，带前缀是为了不和厂商响应里可能出现的 `images` 字段（例如部分网关对图片生成模型返回的字段）撞名；它永远不会原样发给模型 API，`request_body` 会把它转换掉。

### 4.2 图片存储：会话里只存引用，字节存成内容寻址文件

| 方案 | 问题 |
|---|---|
| A. base64 直接写进会话 JSON | 一张截图就是几 MB：会话文件有 16 MiB 上限，运行时还有 `max_context_bytes`（默认 2 MB）的本地字节预算，几张图就会把会话撑爆；每次 checkpoint 都要重写这些字节 |
| B. 只记录用户给的原始路径 | 剪贴板截图没有路径；原文件之后可能被改动或删除，恢复会话时看到的不是当时那张图 |
| **C. 复制到 `<工作区>/.mako/images/<sha256>.<ext>`，会话只存 `{media_type, sha256, name, bytes, path}`（选用）** | 会话 JSON 保持很小；同一张图只存一份；读取时校验 sha256，文件被篡改或丢失时降级为文字占位而不是发错图 |

没有保存会话的一次性运行（`run` 不带 `--session`）不写盘，图片字节只留在内存里（`ImageRef` 内部有一个不序列化的缓存）。图片目录和会话目录放在同一个 `.mako/` 下，用户清理会话时一起清理即可。

### 4.3 发请求时再展开为 `image_url` data URL

OpenAI 兼容接口（百炼、Kimi、GLM 等）都接受 `{"type":"image_url","image_url":{"url":"data:<mime>;base64,<...>"}}`。用 data URL 而不是上传到某个 URL：本地文件没有公网地址，而 data URL 是这些厂商都支持的公共格式。

展开在 `OpenAiCompatible::request_body` 里完成，流式和非流式请求共用这一处。每张图片第一次编码后缓存在内存中，避免每一步都重新读盘。

### 4.4 模型能力：内置名单 + 配置覆盖，不支持时降级为文字

| 方案 | 问题 |
|---|---|
| A. 不判断，直接发 | 不支持视觉的模型返回 400；图片已经进了会话历史，之后每次请求都会 400，会话等于坏掉 |
| B. 先发一次试探请求 | 额外花钱、增加延迟，而且错误信息各家不同，难以可靠识别 |
| **C. 本地判断（选用）** | 零成本；判断错了用户可以在配置里改 |

判断规则（`ProviderConfig::supports_images`）：

1. 配置了 `vision_models = [...]` 时以它为准，`"*"` 表示该厂商所有模型都支持。
2. 否则用内置名单：`qwen4-max`、`qwen3.7-plus`、`qwen3.7-flash`（百炼官方文档列为支持图片输入），以及名字里带 `-vl`、`vision`、`omni` 的模型。其他厂商的模型没有核实，默认不开，用户可在配置里加。

不支持时：TUI 附图和 `run --image` 直接报错并提示怎么配置；`view_image` 不出现在工具列表里；历史里已有的图片（例如切换了模型）在请求中替换成“[图片 xxx 未发送：当前模型不支持图片输入]”的文字。用“降级”而不是“拒绝整个请求”，是为了满足目标 4。

### 4.5 `view_image` 工具：工具结果是文字，图片放在紧随其后的用户消息里

OpenAI Chat Completions 的 `tool` 消息内容只能是文字（多数兼容厂商也一样），不能直接放图片。所以：

1. `view_image` 返回文字结果：“图片已加载，见下一条消息”。
2. 这一批工具全部执行完后，运行时追加一条 `user` 消息，内容是“[view_image] 工具读取的图片：a.png”，附带图片。

这和 Codex 的 `view_image` 做法一致。会话结构仍然合法：工具结果之后紧跟用户消息是允许的，`Session::validate` 不用改。路径规则复用 `read_file` 的工作区校验（禁止绝对路径、`..`、符号链接）。它是只读工具，计划模式下可用，不需要审批。

为什么不让 `read_file` 自动识别图片：`read_file` 是 SDK 的通用工具，结果是一段 JSON 字符串，要在里面“夹带”图片就得让 SDK 的工具接口返回多模态结果，影响面大；独立工具也让模型能明确知道“这里可以看图”。

### 4.6 不在本地缩放或重新编码

缩放需要引入 `image` 一类的大依赖，增加编译时间并可能抬高 MSRV（工作区固定 Rust 1.85）。百炼等厂商会在服务端按像素上限自动缩放。本地只做：

- 用文件头识别格式（PNG / JPEG / GIF / WebP），不信任扩展名；
- 单张不超过 5 MiB（base64 后约 6.7 MB，低于百炼单张 10 MB 的限制）；
- 每条消息最多 8 张；每次请求最多发送最近 20 张，更早的图片替换为文字占位，防止长会话里图片无限累积。

### 4.7 剪贴板：调用系统工具，而不是引入 `arboard`

终端本身不会把剪贴板里的图片发给程序（括号粘贴只有文字），所以必须由程序主动读剪贴板。`arboard` 返回的是 RGBA 原始像素，还得再引入 PNG 编码库；而系统工具直接给出 PNG：

| 平台 | 命令 |
|---|---|
| macOS | `osascript` 把 `«class PNGf»` 写入临时文件 |
| Linux Wayland | `wl-paste --type image/png` |
| Linux X11 | `xclip -selection clipboard -t image/png -o` |
| Windows | PowerShell `System.Windows.Forms.Clipboard.GetImage()` 存 PNG |

工具不存在或剪贴板里没有图片时给出明确提示（例如“Linux 需要安装 wl-clipboard 或 xclip”）。拖入文件/粘贴路径、`/image` 不依赖这些工具，作为兜底。

快捷键用 Ctrl+V，并同时接受 Alt+V：Windows Terminal 会拦截 Ctrl+V 自己做文本粘贴。

### 4.8 运行中插话不支持图片

插话队列是 `VecDeque<String>`，在步骤边界注入。支持图片要改队列类型、`steer` 协议和事件，收益小。运行中有附件时按 Enter 会提示“图片要在任务结束后随新消息发送”，草稿和附件都保留。

### 4.9 Token 估算

本地估算按 JSON 字节数折算 token，图片引用只有几百字节，会严重低估。每张图片按 1,500 token 计入（百炼默认像素上限下单张图约 1,280 token 量级），用于自动压缩阈值和 `/context`。有厂商返回的真实 `prompt_tokens` 时仍以真实值为准。

## 5. 改动范围

| 位置 | 改动 |
|---|---|
| `mako-sdk/src/image.rs`（新） | `ImageRef`、格式识别、大小限制、sha256、内容寻址存储、data URL、剪贴板读取 |
| `mako-sdk/src/provider.rs` | `Message.images`；`request_body` 展开 content parts / 降级占位；`ModelProvider::supports_images` |
| `mako-sdk/src/config.rs` | `vision_models` 配置与内置视觉模型名单 |
| `mako-sdk/src/tools.rs` | 把工作区路径校验抽成可复用函数（逻辑不变） |
| `mako-runtime` | `submit_with_images`、`Submit.images` 协议字段、`view_image` 工具、图片落盘、token 估算、历史显示、快照里的 `supports_images` |
| `mako-tui` | 附件状态、Ctrl+V/Alt+V、拖入路径、`/image`、Backspace 删除、提示 |
| `apps/mako` | `run --image`（可重复） |

## 6. 关键代码路径

### 6.1 一张图片的完整路径

```mermaid
flowchart LR
  A[拖入路径 / Ctrl+V / --image] --> B[ImageRef::from_file<br/>from_bytes]
  B --> C[sniff：按文件头识别格式<br/>检查 5 MiB]
  C --> D[提交任务]
  D --> E[store_images → persist<br/>.mako/images/sha256.ext]
  E --> F[Message::user_with_images<br/>会话里只有引用]
  F --> G[wire_messages<br/>发送前展开为 data URL]
  H[view_image 工具] --> I[read_workspace_image<br/>路径检查]
  I --> E
```

### 6.2 关键函数

| 位置 | 函数 | 要点 |
|---|---|---|
| `crates/mako-sdk/src/image.rs` | `sniff` | 只看文件头的几个字节。改了扩展名的文件不会被误判，也不会把任意文件当成图片发出去 |
| 同上 | `ImageRef::persist` | 文件名是内容的 SHA-256，同一张图只存一份，重复写入没有副作用 |
| 同上 | `ImageRef::data` | 先用内存缓存，再读文件并**重新计算哈希**。文件被替换时返回错误，不会发送另一张图 |
| 同上 | `pasted_image_paths` | 识别拖放产生的各种写法：引号、反斜杠转义、`file://`、百分号编码。只要有一项不是图片，就按普通文字处理 |
| 同上 | `read_workspace_image` | 复用 `resolve_in`，和 `read_file` 的路径规则一致 |
| `crates/mako-sdk/src/provider.rs` | `wire_messages` | 发送前的唯一转换点，见下 |
| `crates/mako-sdk/src/config.rs` | `supports_images` | 配置优先，其次内置名单 |
| `crates/mako-runtime/src/agent.rs` | `view_image` | 图片先放进 `viewed`，整批工具执行完后再作为一条用户消息追加 |
| `crates/mako-tui/src/lib.rs` | `View::attach` | 当前模型不支持时直接拒绝，不进入对话 |

### 6.3 `wire_messages`：保证旧图片不会毁掉会话

它把每张图片变成下面两种结果之一：

```text
能发送   → {"type":"image_url", …}
不能发送 → 在文字里注明原因：当前模型不支持 / 较早的图片已省略 / 文件已不可用
```

任何情况下都不报错。原因是图片存在历史里：如果某张图片让请求失败，那么之后的**每一次**请求都会失败。降级成一行文字，对话就能继续。

“最近 20 张”在这里计算，不修改会话本身。因此切回支持图片的模型后，历史图片又能看到。

Anthropic 协议也先经过 `wire_messages`，再由 `provider/anthropic.rs` 的 `image_block` 把 data URL 改写成它的 `image` 块，所以两种协议的降级规则完全一致。

## 7. 测试

测试名就是需求清单，可以对照源码阅读：

| 测试 | 覆盖 |
|---|---|
| `attached_images_are_sent_saved_and_restored` | 发送、保存、恢复 |
| `non_vision_models_refuse_attachments_and_hide_view_image` | 不支持的模型拒绝附图，不提供工具 |
| `view_image_adds_the_image_as_a_following_user_message` | 图片在工具结果之后的用户消息里 |
| `images_count_toward_the_context_estimate` | 计入上下文估算 |
| `protocol_submit_accepts_image_paths` | `serve` 协议 |
| `refused_attachments_never_reach_a_later_message` | 被拒绝的附件不会混进下一条 |
| `only_the_most_recent_images_are_sent` | 单元测试：最近 20 张 |
| `missing_image_files_degrade_to_text` | 单元测试：文件丢失时降级 |
| `persists_by_content_and_detects_changed_files` | 单元测试：发现文件被改动 |
| `recognizes_dragged_and_quoted_paths` | 单元测试：各种拖放写法 |

**覆盖要点**

- 单元测试：格式识别、大小限制、data URL、content parts 序列化、非视觉模型降级、最近 20 张限制、sha 校验失败降级、会话保存恢复后图片可用、`view_image` 路径校验、能力判断规则。
- 端到端（`scripts/acceptance_image_input.py`）：本地 mock OpenAI 兼容服务记录请求体；在 PTY 里运行真实 `mako` 二进制：
  1. 括号粘贴一张 PNG 的路径 → 输入文字 → Enter，断言请求里出现 `image_url` 且 base64 解码后与原文件一致；
  2. mock 先返回 `view_image` 工具调用，断言下一次请求包含工具结果和带图片的用户消息；
  3. 切到不支持视觉的模型配置，断言附图被拒绝并有提示。
- `mako run --image` 用同一个 mock 服务验证。

## 8. 已知限制

- 剪贴板读取依赖系统工具；SSH 远程会话里读的是远端机器的剪贴板，这时请用拖入路径或 `/image`。
- 内置视觉模型名单只核实了百炼；其他厂商需要用户配置 `vision_models`。
- 旧版本 Mako 打开含图片的新会话时，会把 `mako_images` 当作未知字段原样发给 API，可能被拒绝；请用新版本恢复这类会话。
