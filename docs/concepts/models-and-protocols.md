# 模型、协议和密钥

**一句话：接入一个模型，就是告诉 Mako 往哪个地址、用哪种格式、带着哪把钥匙、点名哪个模型发请求。**

[配置模型](../guide/models.md)讲怎么填，本文讲每一项起什么作用。知道了这些，大部分连接错误可以自己看懂。

## 一次请求由四样东西组成

```text
POST https://gateway.example.com/v1/chat/completions      ← ① 地址 + ② 协议决定的后半段
Authorization: Bearer sk-xxxx                             ← ③ 密钥
Content-Type: application/json

{"model": "my-model", "messages": […], "tools": […]}      ← ④ 模型 ID + 内容
```

| 配置项 | 对应 | 填错时 |
|---|---|---|
| `base_url` | ① 服务在哪里 | 连不上，或 404 |
| `protocol` | ② 用哪种格式 | 404 或 400 |
| Key | ③ 你是谁、有没有权限 | 401 或 403 |
| `model` | ④ 用哪个模型 | 404 或 400，错误里通常带模型名 |

所以报错时先看状态码，再查对应的那一项，不用四项都重填一遍。

## 两种协议

各家厂商的接口基本都兼容下面两种之一。它们表达的是同一件事，只是写法不同：

| | OpenAI 兼容（默认） | Anthropic 兼容 |
|---|---|---|
| Mako 请求的路径 | `{base_url}/chat/completions` | `{base_url}/v1/messages` |
| Key 放在 | `Authorization: Bearer …` | `x-api-key: …` |
| 系统提示词 | `messages` 里的第一条 | 单独的 `system` 字段 |
| 工具调用 | 消息的 `tool_calls` | 内容里的 `tool_use` 块 |
| 工具结果 | `role: "tool"` 的消息 | 用户消息里的 `tool_result` 块 |
| 输出上限 | 可以不传 | 必须传 `max_tokens`，Mako 默认 32000 |

Mako 内部只有一种对话格式，发送前翻译成对应协议。因此审批、压缩、会话恢复等功能在两种协议下完全一样。

**怎么判断该用哪种？** 看服务商文档的示例。出现 `/chat/completions` 就是第一种；出现 `/v1/messages`，或者写着“适用于 Claude Code”，就是第二种。有些服务两种都提供，地址不同，选一种即可。

**为什么 `base_url` 不写到底？** 后半段由协议决定，Mako 会自己补。写全了会变成 `/chat/completions/chat/completions`，得到 404。

## 配置是怎么合并的

Mako 自带一份配置，包含内置的各家厂商。你的 `config.toml` 会**逐项覆盖**上去，没写的沿用原值：

```text
内置      [providers.qwen]  base_url=百炼地址   model=qwen4-max     api_key_env=DASHSCOPE_API_KEY
你写了    [providers.qwen]                      model="qwen3.8-max"
结果      [providers.qwen]  base_url=百炼地址   model=qwen3.8-max   api_key_env=DASHSCOPE_API_KEY
```

- 名字和内置的相同，就是修改内置厂商，只写要改的字段。
- 名字是新的，就是新增一个，必须写 `base_url`、`model` 和 `api_key_env`。
- `extra_body` 是例外，写了就**整个替换**。里面的参数往往互相依赖，例如思考长度依赖思考开关，逐项拼接会得到你没有写过的组合。

配置文件有错时，Mako 会报错退出，不会悄悄改用内置配置。否则你以为在用公司网关，实际却在用自己的 Key 计费。

## 密钥从哪里来

```mermaid
flowchart LR
  A{这次运行中<br/>用 F3 填过吗} -- 是 --> U[使用它]
  A -- 否 --> B{设置了 api_key_env<br/>指定的环境变量吗}
  B -- 是 --> U
  B -- 否 --> C{系统凭证库里有<br/>厂商名+地址 对应的吗}
  C -- 是 --> U
  C -- 否 --> D[界面请你填写，命令行报错]
```

几条看起来麻烦的规则，都是为了不让 Key 泄露：

| 规则 | 原因 |
|---|---|
| Key 不能写进配置文件 | 配置文件常被提交到 Git、发给同事或贴进 issue |
| 保存的 Key 和“厂商名 + 地址”绑定 | 有人改了 `base_url` 后，原来的 Key 不会自动发到新地址 |
| 不自动读取项目里的 `mako.toml` | 否则陌生仓库可以把请求和 Key 引向它指定的服务器 |
| 只允许 HTTPS，本机除外 | HTTP 是明文，同一网络里的人能看到 Key |
| 不跟随重定向 | 服务器不能把带着 Key 的请求转到别处 |
| 报错信息里隐藏 Key | 你可能会把报错截图发给别人 |

**环境变量优先于凭证库**，是因为环境变量通常是有意为当前终端或 CI 设置的，应当能盖过平时保存的值。

## 流式输出

默认情况下，回答一边生成一边显示。服务器把回复拆成很多小段发过来：

```text
data: {"choices":[{"delta":{"content":"入口"}}]}

data: {"choices":[{"delta":{"content":"是 src/main.py"}}]}

data: {"choices":[{"delta":{},"finish_reason":"stop"}]}

data: [DONE]
```

`timeout_secs` 指的是**连续多久没有收到任何数据**，不是整个回答的时限。模型写十分钟没关系，只要一直在传；卡住 180 秒没动静才算超时。

文字可以边收边显示，工具调用则必须等完整收到并看到结束标记后才执行。

## 思考内容

有些模型回答前会先“思考”，界面用灰色显示。思考的内容不是答案，但同样按输出 token 计费。

部分厂商要求在后续请求里把思考内容原样带回，Mako 会按各家的要求处理。这也是**会话不能随意换模型恢复**的原因之一：思考内容的格式各家不同，换了厂商就不认得。同一次会话里按 F2 切换时，Mako 会先清掉这些厂商专有的内容。

## 换模型时发生了什么

按 F2 切换后，对话保留，系统提示词里的模型名更新，之后的请求发往新模型。有三点会变化：

- **上下文窗口**可能变小。如果对话已经超出，下一次请求前会先压缩。
- **缓存失效**。每个模型的缓存是独立的，切换后的第一次请求按全价计算。
- **图片**。新模型不支持图片时，历史里的图片换成一行文字说明，对话仍能继续。

## 继续了解

- 上一篇：[Mako 是怎么工作的](how-mako-works.md)　下一篇：[上下文与费用](context.md)
- 操作：[配置模型](../guide/models.md)、[自定义模型供应商](../custom-providers.md)
- 实现：[模型接入](../model-provider/04-engineering/technical-design.md)、[自定义供应商](../custom-providers/04-engineering/technical-design.md)、[凭证与模型切换](../credentials-model-switching/04-engineering/technical-design.md)
