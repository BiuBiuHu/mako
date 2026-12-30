# 用命令行添加模型供应商：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-30 | 初版：`mako providers add`，写入用户配置并把 Key 存进系统凭证库 |

使用方法见[配置模型](../../guide/models.md#添加自己的模型服务)，参数见[自定义模型供应商](../../custom-providers.md#用命令添加)。

## 1. 一句话结论

`mako providers add 名字 --base-url … --model …` 把供应商写进 `~/.mako/config.toml`，再隐藏输入 Key 并存进系统凭证库。它没有引入新的配置来源：写出来的文件和手写的一样，Key 的存放位置也和界面里按 F3 保存的一样。实现上有两个重点：**改用户手写的文件时不能破坏任何内容**，以及 **Key 不能经过命令行参数**。

## 2. 要解决的问题

原来接入一个自定义服务要四步：`mako init --user`、找到并编辑 TOML、启动界面、填 Key。命令行参数 `--base-url`、`--model` 能省掉编辑，但只对一次运行有效，而且只能借用内置厂商的协议和 Key 变量名。

难点不在“写一个文件”，而在下面几条约束：

1. 配置文件是用户手写的，可能有注释、自己的排版、CRLF 换行。`mako init --user` 生成的模板更是全部由注释组成。
2. Key 不能写进配置文件（见 [custom-providers](../../custom-providers/04-engineering/technical-design.md) 的底线），也不该出现在 shell 历史和进程列表里。
3. 中途取消或出错时，不能留下改了一半的状态。
4. Windows、macOS、Linux 行为一致，不带 TUI 的构建也能用。

## 3. 架构与数据流

```mermaid
flowchart LR
  CLI["main.rs<br/>Commands::Providers"] -->|"没有子命令"| LIST["打印列表（原行为）"]
  CLI -->|"add"| RUN["providers.rs run"]
  RUN --> PLAN["plan：检查参数，算出新文件内容"]
  PLAN --> EDIT["edit：toml_edit 修改 + 语义核对"]
  PLAN --> VALID["Config::from_toml<br/>与启动时相同的校验"]
  RUN --> KEY["prompt_key / read_key"]
  RUN --> WRITE["write：临时文件 + 改名"]
  RUN --> STORE["NativeStore.save<br/>账号 = 名字|base_url"]
  WRITE --> FILE["~/.mako/config.toml"]
  FILE -. "下次启动 Config::resolve" .-> USE["mako run / tui"]
  STORE -. "resolve_key" .-> USE
```

执行顺序是刻意安排的：

```mermaid
sequenceDiagram
  participant U as 用户
  participant R as run
  participant F as config.toml
  participant S as 系统凭证库
  U->>R: mako providers add gw --base-url … --model …
  R->>F: 读取
  R->>R: plan()：参数和结果都通过校验
  Note over R: 参数有错就在这里退出，不会先让用户输入 Key
  R->>U: API Key:（隐藏输入）
  U-->>R: 粘贴并按 Enter
  Note over R: Esc / Ctrl+C 在这里退出，什么都没写
  R->>F: 重新读取并 plan()，再原子写入
  R->>S: save(名字, base_url, Key)
  R->>U: 打印启动命令
```

输入 Key 可能停留很久，用户也许正好在编辑器里改了配置，所以写入前**重新读一次文件再计算**，而不是写回输入前的旧内容。

先写配置、后存 Key。凭证库可能失败（锁定、Linux 无 Secret Service），此时配置仍然有效，命令以非零状态退出，并提示改用环境变量或在界面里填。反过来先存 Key 的话，配置写入失败会在凭证库里留下一条用户看不到的记录。

## 4. 关键代码路径

全部在 `apps/mako/src/providers.rs`。

### 4.1 `plan`：纯函数

`plan(原文件内容, 参数) -> Plan { text, provider, endpoint_changed, changed }` 不碰磁盘、环境变量和凭证库，因此规则都能用单元测试直接覆盖。

| 情况 | 行为 |
|---|---|
| 名字不存在 | 要求 `--base-url` 和 `--model`，缺哪个说哪个 |
| 名字已存在（含内置厂商），没有 `--update` | 报错，不覆盖 |
| `--update` 且名字存在 | 只改给出的字段 |
| `--update` 但名字不存在 | 报错。多半是名字打错了，不能悄悄新建一个 |
| 现有配置本身有错 | 先报这个错，不在坏文件上继续改 |

新内容会交给 `Config::from_toml`，也就是启动时用的同一段加载和校验代码。地址必须是 HTTPS、名字的字符范围等规则不用再写一遍，也保证“命令成功”等于“下次能启动”。

另外两项检查只对命令行有意义：

- `clean_base_url` 拒绝以 `/chat/completions`、`/v1/messages` 结尾的地址，并给出改好的写法。从厂商文档复制完整接口地址是最常见的错误，写进去后请求只会得到 404。
- `--api-key-env` 必须是合法的变量名。最可能的误用是把 Key 填在这里，所以报错时**不回显**输入。

### 4.2 `edit`：保留格式的修改

用 `toml_edit` 的 `DocumentMut`，它在语法树上保存每个键前后的空白和注释。

- **新增**：在 `providers` 下插入一个 `Table`。`providers` 是行内表 `{ … }` 时，`TableLike` 会自动转换成行内写法。
- **修改**：`set` 替换值之前，先把旧值的 `decor`（前后空白、行尾注释）搬到新值上，所以 `model = "old"   # 便宜` 只有引号里的内容变化。
- **全注释模板**：这种文件在 `toml_edit` 看来没有任何条目，注释全是 `trailing`。直接插入会让新内容跑到说明文字上面，所以先取出这段文字，放到第一个新条目的前缀里。
- **换行**：`toml_edit` 输出 LF。原文件有 CRLF 时整体换回 CRLF。

**最后的语义核对**是安全网。TOML 的写法很多（点号键、行内表、乱序的小节），无法逐一证明编辑正确，所以换一种方式验证结果：

```text
期望 = 用 toml 库解析原文件，在得到的表上直接设置这些字段
实际 = 解析 edit 的输出
期望 ≠ 实际 → 报错“请手动编辑”，不写文件
```

它用数据比较代替对文本编辑的信任：无论编辑器遇到什么没想到的写法，最坏结果是拒绝，而不是丢掉用户的 MCP 或 hooks 配置。

### 4.3 `write`：原子写入

在同一目录写临时文件、`sync_all`，再改名覆盖。进程中断时，用户看到的要么是旧文件，要么是新文件。两个细节：

- 先 `canonicalize`。很多人把配置放在 dotfiles 仓库里再做符号链接，直接改名会把链接替换成普通文件。
- 沿用原文件的权限。新文件是临时文件的默认权限，即只有本人可读写。

### 4.4 Key 的输入

没有 `--key` 参数。命令行参数会留在 shell 历史里（PowerShell 的 PSReadLine 默认永久保存），运行期间还能被同机的其他进程看到。替代方式有三种：

| 方式 | 适用 |
|---|---|
| 隐藏输入（默认） | 人在终端前操作 |
| `--key-stdin` | 脚本，从密码管理器等处通过管道传入 |
| 环境变量 | CI。已设置时不再询问 |

`read_hidden` 用 crossterm 的 raw mode 读键，只画出星号和字符数。显示字符数是为了让人确认粘贴成功。`RawMode` 的 `Drop` 负责恢复终端，任何返回路径都会执行。

`clean_key` 与界面里的 Key 页面规则相同，另外会去掉 BOM 和行尾 CRLF，因为 PowerShell 的管道可能带上它们。

**什么时候询问**：新增、地址变了，或者 `--update` 后面什么都没给（即“只换 Key”）。凭证按“名字|地址”存放，只改模型时原来的 Key 仍然有效，再问一次只会让人以为它丢了。

### 4.5 默认环境变量名带 `MAKO_` 前缀

不写 `--api-key-env` 时，`my-api` 对应 `MAKO_MY_API_API_KEY`。

前缀不是为了好看。假设用户添加了一个叫 `openai` 的中转网关，如果默认变量名是 `OPENAI_API_KEY`，而他的系统里恰好设着官方 Key，由于环境变量优先，Mako 就会**把官方 Key 发给这个网关**。加前缀后，只有用户专门为 Mako 设置的变量才会被读取。

## 5. 决策与取舍

| 决策 | 采用 | 放弃的方案与原因 |
|---|---|---|
| 存到哪里 | 现有的 `config.toml` 和系统凭证库 | 单独的 `providers.json`：多一个来源，要解释两者的优先级 |
| 修改方式 | `toml_edit` + 语义核对 | 反序列化再写回：丢掉全部注释，并把当前内置默认值冻结进文件；在文件末尾追加文本：做不了修改，也处理不了行内表 |
| 命令形式 | `mako providers add`，不带子命令仍是列表 | 新的顶层命令：和已有的 `providers` 重复 |
| 名字已存在 | 默认报错，`--update` 才修改 | 直接覆盖：打错名字就会改坏另一个供应商 |
| `--update` 的含义 | 只改给出的字段 | 整节替换：会丢掉手写的 `headers`、`extra_body` |
| 隐藏输入 | crossterm | `rpassword`：Ctrl+C 由信号处理时，阻塞的读取线程来不及恢复回显；而且 crossterm 已在依赖树中 |
| 复用界面的 Key 页面 | 不复用 | 它会切到全屏，并且只存在于带 TUI 的构建里 |
| 参数范围 | 地址、协议、模型、窗口、变量名 | 覆盖所有字段：`extra_body`、`headers` 是嵌套结构，写在命令行里比写 TOML 更难 |
| 联网验证 | 不做 | 会产生费用，也可能因网络问题误报。改为提示用户启动后发一条消息 |

新增的直接依赖是 `toml_edit` 0.25。它原本就在 `Cargo.lock` 里（构建期依赖），最低 Rust 版本 1.85，与项目一致。

## 6. 边界与已知限制

- 没有 `remove`。要删除请编辑配置文件；凭证库里的 Key 不会随之删除。
- `extra_body`、`headers`、`auth_header`、`vision_models` 仍需手写，手写后 `--update` 会保留它们。
- `my-api` 和 `my.api` 的默认变量名相同。同时使用时请用 `--api-key-env` 区分。
- `--default` 改的是 `default_provider`。以前打开过的项目仍会用上次的模型，见[优先级](../../guide/models.md#mako-最终用哪个模型)。
- 指定 `--config 文件` 时写入那个文件，之后启动也要带上同样的参数。
- 两个 `add` 同时运行时，后写入的会覆盖先写入的。

## 7. 测试

| 测试 | 覆盖 |
|---|---|
| `providers.rs` `new_provider_in_an_empty_file` | 文件不存在时生成的完整内容、默认变量名 |
| `…::init_template_comments_stay_on_top` | 全注释模板：说明仍在最上面，内容逐字保留 |
| `…::hand_written_content_survives_add_and_update` | 新增和修改前后逐字比较，注释、空格、其他小节都不变 |
| `…::other_toml_layouts_line_endings_and_bom` | 行内表、点号键、BOM、末尾无换行、CRLF |
| `…::existing_names_need_update_and_builtins_keep_their_fields` | 不覆盖已有名字；内置厂商只写给出的字段；名字打错不新建 |
| `…::invalid_input_is_explained_without_echoing_a_key` | 缺参数、多写接口路径、HTTP 地址、把 Key 填进变量名 |
| `…::keys_from_a_powershell_pipe_are_cleaned` | BOM、CRLF、空值、超长、非法字符 |
| `tests/custom_provider.rs` `provider_added_from_the_command_line_is_used_by_the_next_run` | 真实程序：添加后 `mako run` 连上假服务器，地址、Key、模型正确；重复添加不改文件 |
| `scripts/acceptance_provider_add.py` | 真实程序 + PTY + 真实的 Linux Secret Service：隐藏输入、保存后可用、改模型不重复询问、`--key-stdin` 换 Key、Esc 和 Ctrl+C 不留改动并恢复终端、没有凭证库时的提示 |

自动化测试里的 Key 走环境变量，不会写进运行测试那台机器的凭证库。PTY 脚本在独立的 D-Bus 会话里启动一次性的 gnome-keyring，同样不碰用户自己的凭证库。

**没有验证**：Windows 凭据管理器和 PowerShell 下的实际运行。保存 Key 用的是界面已有的 `NativeStore`，终端处理用的是界面已有的 crossterm。

## 8. 延伸阅读

- [自定义模型供应商](../../custom-providers/04-engineering/technical-design.md)：配置怎样加载、合并和校验
- [API Key 凭证管理与模型切换](../../credentials-model-switching/04-engineering/technical-design.md)：Key 为什么按“名字|地址”存放
