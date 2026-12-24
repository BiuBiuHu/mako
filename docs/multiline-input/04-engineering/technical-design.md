# 多行输入：Shift+Enter、Ctrl+J、Alt+Enter 与行尾 `\` 换行

## 1. 一句话结论

输入框本来就是多行编辑器（`tui-textarea`），也早就把 `Shift+Enter` / `Alt+Enter` / `Ctrl+J` 绑定成“插入换行”。但在大多数终端里 **`Shift+Enter` 和 `Enter` 发出的是同一个字节 `\r`**，Mako 根本分不出来，于是用户按 Shift+Enter 想换行，结果消息直接被发出去了。本次做了三件事：

1. 启动时向终端申请 **kitty 键盘协议**的“消除歧义”标志（`CSI > 1 u`），支持它的终端（kitty、Ghostty、WezTerm、foot、Alacritty、新版 iTerm2 等）就会把 Shift+Enter 编码成 `CSI 13;2u`，Mako 能正确识别为换行；退出时弹出该标志（`CSI < 1 u`）恢复终端。
2. 新增 **行尾 `\` + Enter 续行**（和 shell 一样）：光标前一个字符是 `\` 时，Enter 把这个 `\` 换成换行，不发送。它只依赖普通字符和回车，**任何终端都能用**。
3. 输入框标题、底栏、F1 帮助统一写清楚换行键，并说明哪个键在哪类终端可用。

最终：`Enter` 发送；`Shift+Enter`（支持协议的终端 / Windows）、`Ctrl+J`（所有终端）、`Alt+Enter`（多数终端）、`\`+Enter（所有终端）换行。

## 2. 要解决的问题

用户反馈“输入框可以换行”。查代码发现绑定都在（`crates/mako-tui/src/lib.rs` 主循环里 `KeyCode::Enter if key.modifiers.intersects(SHIFT | ALT)` 和 `KeyCode::Char('j') if CONTROL`），问题出在终端到程序这一段。

### 2.1 背景：终端怎么把按键变成字节

终端程序收到的是字节流，不是“按键事件”。传统（legacy）编码里：

| 按键 | 传统编码 | crossterm 解析结果 |
|---|---|---|
| Enter | `\r`（0x0D） | `KeyCode::Enter`，无修饰键 |
| **Shift+Enter** | `\r`（和 Enter 完全一样） | `KeyCode::Enter`，无修饰键 → **被当成发送** |
| Alt+Enter | `ESC \r` | `KeyCode::Enter` + `ALT`（macOS Terminal.app 需开“将 Option 键用作 Meta 键”） |
| Ctrl+J | `\n`（0x0A） | raw 模式下为 `Char('j')` + `CONTROL`（见 crossterm `event/sys/unix/parse.rs`：`b'\n'` 只有在非 raw 模式才解析成 Enter） |

所以 Ctrl+J、Alt+Enter 早就能用，但用户最自然的 Shift+Enter 在 Linux/macOS 的大多数终端里会直接发出消息——而且提示里还写着“Shift+Enter 换行”，体验上就是“输入框不能换行”。

Windows 控制台不走字节流，crossterm 通过 WinAPI 拿到真实修饰键，Shift+Enter 在 Windows Terminal / conhost 下本来就能用。

### 2.2 kitty 键盘协议

kitty 键盘协议（<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>）是现在终端社区事实上的“增强按键”标准。程序发送 `CSI > flags u` 压栈申请，`CSI < u` 出栈恢复。flag 1（disambiguate escape codes）的含义是：带修饰键、会产生歧义的按键改用 `CSI 码点;修饰 u` 编码，例如 Shift+Enter = `CSI 13;2u`。crossterm 0.28 原生支持解析这种编码（`KeyCode::Enter` + `SHIFT`），也提供 `PushKeyboardEnhancementFlags` / `PopKeyboardEnhancementFlags` 命令。

## 3. 架构与数据流

```mermaid
sequenceDiagram
    participant U as 用户
    participant T as 终端
    participant C as crossterm 解析
    participant L as 主循环 (lib.rs)
    participant E as Editor (editor.rs)

    Note over L,T: 启动：keyboard::enable() → CSI > 1 u
    U->>T: Shift+Enter
    alt 终端支持 kitty 协议
        T->>C: CSI 13#59;2u
        C->>L: Key(Enter, SHIFT)
        L->>E: insert("\n")
    else 不支持（忽略了 CSI > 1 u）
        T->>C: \r
        C->>L: Key(Enter)
        L->>L: 发送（这类终端请用 Ctrl+J 或 \+Enter）
    end
    U->>T: 输入 "abc\" 后按 Enter
    T->>C: \r
    C->>L: Key(Enter)
    L->>E: backslash_before_cursor() 为真 → continue_line()
    E->>E: 删除 \，插入换行
    Note over L,T: 退出 / 打开设置页：Restore::drop → keyboard::disable() → CSI < 1 u
```

终端模式的生命周期：

| 时机 | 动作 | 代码 |
|---|---|---|
| 进入对话界面 | `EnableBracketedPaste`、`EnableMouseCapture` 之后调用 `keyboard::enable()` | `lib.rs` `run_configurable` |
| 打开 F2/F3 设置页 | 设置页自己的 `Restore` 在返回时会 `keyboard::disable()`（出栈） | `models.rs` / `credentials.rs` 复用 `lib.rs::Restore` |
| 从设置页回到对话 | `configure()` 重新进入备用屏幕后再次 `keyboard::enable()` | `lib.rs` `configure` |
| 退出（含 panic 展开） | `Restore::drop` 先 `keyboard::disable()`，再关闭粘贴/鼠标、`ratatui::restore()` | `lib.rs` `Restore` |

## 4. 关键代码路径

### 4.1 `crates/mako-tui/src/keyboard.rs`（新增）

- `enable()`：若环境变量 `MAKO_DISABLE_KITTY_KEYBOARD` 为非空且非 `0`，直接返回；否则执行 `PushKeyboardEnhancementFlags(DISAMBIGUATE_ESCAPE_CODES)`。执行成功才把静态 `PUSHED: AtomicBool` 置为真。重复调用是幂等的（已压栈就不再压）。
- `disable()`：`PUSHED.swap(false)` 为真时才执行 `PopKeyboardEnhancementFlags`。这样设置页和主界面共用的 `Restore` 不会多弹一次，也不会去弹别的程序压的栈。
- 错误一律忽略：Windows 控制台上 crossterm 对这个命令返回“不支持”，此时 `PUSHED` 保持假，退出时也不会发出 `CSI < u`。

### 4.2 主循环按键分发（`crates/mako-tui/src/lib.rs`）

match 分支的顺序就是优先级：

1. `Enter` + `SHIFT|ALT` → `view.insert("\n")`
2. `Char('j')` + `CONTROL` → `view.insert("\n")`
3. **新增** `Enter if view.editor.backslash_before_cursor()` → `view.editor.continue_line()`
4. 空输入 + 已暂停 → 继续任务（原有）
5. 非空 → 发送 / 插话（原有）

续行分支放在“发送”之前，所以运行中插话（steering）也能用 `\`+Enter 写多行。

### 4.3 `Editor`（`crates/mako-tui/src/editor.rs`）

- `backslash_before_cursor()`：取 `TextArea::cursor()` 的 (行, 列)，列以字符计（不是字节），检查该行第 `col-1` 个字符是否为 `\`。只看“光标前一个字符”，而不是“整行末尾”：用户把光标移到中间某个 `\` 后面再按 Enter，就在那里断行，符合“回车在光标处”的直觉。
- `continue_line()`：`delete_char()`（删除光标前字符）+ `insert_newline()`，并清除错误提示。两步都走 tui-textarea 的编辑 API，所以 Ctrl+Z 能撤销。
- 输入框高度仍由 `View::draw` 中 `(editor.lines() + 2).clamp(3, 8)` 决定：最多显示 6 行，更多行在框内滚动。

## 5. 决策与取舍

| 决策 | 选择 | 备选方案与不选的原因 |
|---|---|---|
| 怎么让 Shift+Enter 可区分 | 无条件压栈 kitty flag 1 | ① 先用 `supports_keyboard_enhancement()` 查询再压栈：它要往终端写查询并等回复，不回复 DA1 的终端（包括部分测试 PTY、串口）会阻塞最多 2 秒启动；而不认识 `CSI > 1 u` 的终端会安全忽略这个私有序列，查询没有收益。OpenAI Codex CLI 也是无条件压栈。② 让用户去终端设置里把 Shift+Enter 映射成 `\n`（Claude Code 的 `/terminal-setup` 做法）：要改用户的终端配置，跨终端各不相同，作为文档建议更合适。 |
| 申请哪些 flag | 只要 1（disambiguate） | flag 2（上报按键类型）会产生按键释放事件，各弹窗都要额外过滤；flag 8（所有键都转义）会让普通字符也变成 CSI 序列，可能影响输入法（中文 IME）提交文字。flag 1 只改有歧义的组合键，普通文字和不带修饰的 Enter/Tab/Backspace 编码不变。 |
| 通用兜底 | `\`+Enter 续行 | Ctrl+J 虽然通用但不好记；`\`+Enter 是 shell 用户的肌肉记忆，Claude Code 也支持。代价：想发送以 `\` 结尾的消息时要在 `\` 后加个空格（很少见）。 |
| 判断条件 | 光标前一个字符 | “整段文本以 `\` 结尾”在光标不在末尾时会误判；“当前行末尾”在光标在行中间时会把换行插到错误位置。 |
| 关闭开关 | 环境变量 `MAKO_DISABLE_KITTY_KEYBOARD=1` | 加配置项需要改配置结构和文档，而这是极少数异常终端才需要的逃生口，环境变量足够。 |

## 6. 边界与已知限制

- **Shift+Enter 依赖终端**：macOS 自带 Terminal.app、GNOME Terminal（VTE）、tmux（默认配置）、部分 IDE 内置终端不支持 kitty 协议，Shift+Enter 仍然等于 Enter（会发送）。这些终端请用 `Ctrl+J` 或 `\`+Enter；F1 帮助里写明了。iTerm2 需在 Profiles → Terminal 中允许应用更改按键上报方式（新版默认允许）。
- 终端如果不支持括号粘贴，粘贴多行文字时其中的换行会以 `\r` 到达并触发发送；Mako 已开启括号粘贴，现代终端都支持，这里不额外处理。
- 输入框不自动折行：单行超过框宽时横向滚动（tui-textarea 的行为），与本功能无关，后续可单独改进。
- 如果 Mako 被 `kill -9`，来不及发 `CSI < u`；kitty 协议规定主/备用屏幕各有独立的栈，而 Mako 只在备用屏幕上压栈，所以回到 shell（主屏幕）后按键编码不受影响。

## 7. 测试

| 测试 | 覆盖 |
|---|---|
| `editor::tests::backslash_enter_continues_line_only_right_after_backslash` | 行尾 `\` 续行；`\` 不在光标前不触发；光标移到中间 `\` 后在该处断行；空输入不触发 |
| `keyboard::tests::env_switch_accepts_any_non_zero_value` | 关闭开关的取值解析 |
| `scripts/acceptance_multiline.py`（真实二进制 + PTY + 本地模型桩） | ① 启动输出包含 `CSI > 1 u`；② 依次发送 Shift+Enter（`CSI 13;2u`）、Ctrl+J（`\n`）、`\`+Enter、Alt+Enter（`ESC \r`），草稿保持 5 行且模型收到 0 次请求；③ 普通 Enter 后模型只收到 1 次请求，user 消息正好是 `LINE_A\nLINE_B\nLINE_C\nLINE_D\nLINE_E`；④ 退出时输出 `CSI < 1 u` 且终端属性恢复；⑤ 设置 `MAKO_DISABLE_KITTY_KEYBOARD=1` 后不再压栈 |

运行：

```bash
cargo build --release -p mako
python3 -m venv work/qa-venv && work/qa-venv/bin/pip install pyte
work/qa-venv/bin/python scripts/acceptance_multiline.py --binary target/release/mako
```

对照：同一脚本在修改前的 main 二进制上失败于第 ① 步（从不压栈，真实终端里 Shift+Enter 只会发出 `\r`）；若跳过 ①，`\`+Enter 会直接发送 `LINE_C\`。
