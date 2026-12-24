# 常见问题

先输入 `/status`，确认当前的模型、API 地址和 Key 来源。很多问题在这里就能看出来。

## 模型连接

**`模型 API HTTP 401` 或 `403`**

Key 不对，或者没有这个模型的权限。

- 看 `/status` 里的“凭证来源”。显示“环境变量”时，按 F3 换的 Key 只在本次有效，下次启动仍用环境变量的值，要改的是环境变量。
- 确认 Key 和服务对应。例如百炼的 Key 不能用于千问 Token Plan。
- 有些网关不用默认的鉴权头，需要设置 [`auth_header`](../custom-providers.md#4-鉴权头和固定请求头)。

**`模型 API HTTP 404`**

通常是地址或模型 ID 写错了。

- `base_url` 末尾不要带 `/chat/completions` 或 `/v1/messages`，Mako 会自动补上。
- 用 OpenAI 兼容接口时，检查是否漏了 `/v1`。
- 模型 ID 要和服务商文档里的完全一致。

**`模型 API HTTP 429`**

请求太频繁或额度用完。Mako 会自动重试，仍然失败时，请到服务商控制台查看额度。

**`模型连接失败`**

网络不通。检查 `base_url` 的域名和端口，本机服务是否已启动，以及是否需要设置 `HTTPS_PROXY`。

**`base_url 仅允许 HTTPS 或本机 HTTP`**

除了本机地址，其他地址都必须用 `https://`。

**`请设置 XXX 或运行 TUI 保存 API Key`**

这个厂商还没有 Key。设置提示里的环境变量，或运行 `mako tui --provider 厂商名` 填写。

**`系统凭证库读取失败`**

钥匙串被锁定，或没有允许 Mako 访问。解锁后按 Enter 重试。macOS 弹窗要的是**登录密码**，不是 API Key。没有桌面环境的机器请改用环境变量。

## 配置不生效

**改了 `default_provider`，打开还是原来的模型**

界面会沿用这个项目上次使用的模型。按 F2 切换一次即可。

**改了 `config.toml` 没有变化**

配置只在启动时读取，请重新启动。`/reload` 只重新读取项目指令。再运行 `mako providers`，看第一行显示的是不是你改的那个文件。

**`unknown field`**

- 提示 `api_key`：Key 不能写在配置文件里，见[填写和更换密钥](models.md#填写和更换密钥)。
- 提示 `default_provider` 等顶层配置项：它写在了某个 `[...]` 小节后面，请移到文件开头。
- 其他字段：检查拼写。

**`unexpected argument '--provider'`**

参数要写在子命令后面：`mako tui --provider deepseek`。

**改了 `AGENTS.md` 没有变化**

输入 `/reload`，再用 `/project` 确认加载的是哪一份。

## 使用中

**`mako run` 说自己不能改文件**

非交互模式默认只读，要加 `--allow-write` 或 `--allow-shell`，见[脚本与自动化](automation.md)。

**`/resume` 提示先切换模型**

会话和模型绑定。按 F2 切到提示里的模型，再试一次。

**`/undo` 说文件已被修改**

Mako 改完之后，文件又被别的程序或命令动过。为了不丢失后来的内容，它不会撤销，请用 Git 处理。

**审批窗口不让选“允许”**

终端太小，看不全内容。放大到至少 60 列、18 行。

**Shift+Enter 直接发送了**

终端不支持区分这个组合键。请用 Ctrl+J，或在行尾输入 `\` 再按 Enter。

**发图片提示模型不支持**

换用支持图片的模型。如果你的自定义模型其实支持，在配置里加上 `vision_models = ["模型 ID"]`。

**想知道 Mako 有没有新版本**

```sh
mako update --check
```

## 仍然没解决

到 [GitHub Issues](https://github.com/BiuBiuHu/mako/issues) 提交问题，附上 `mako --version`、`mako providers` 的输出和完整报错。这些内容不含 Key，但可能含有公司内部的服务地址，提交前请检查一遍。
