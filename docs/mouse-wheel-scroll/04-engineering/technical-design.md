# 鼠标滚轮与选择模式：滚轮永远滚动对话区

## 1. 一句话结论

Mako 运行在终端的**备用屏幕**（alternate screen）上并开启**鼠标捕获**，滚轮事件由 Mako 自己处理、滚动对话区。按 F6 进入“选择模式”时必须释放鼠标捕获（否则终端无法拖选复制），这时 Mako 额外开启 **DECSET 1007（alternate scroll）**，让终端把滚轮翻译成 ↑/↓ 方向键，Mako 在选择模式下把 ↑/↓ 当作“滚动对话”而不是“翻输入历史”。这样无论在哪种模式，滚轮都滚动 Mako 的对话。

## 2. 要解决的问题

用户反馈：“窗口滑动，会把终端历史的记录也滑出来”。滚轮本应滚动 Mako 的对话，却出现了别的“历史”。

### 2.1 背景：终端里滚轮的两种归属

终端收到滚轮后只有两条路：

| 终端状态 | 滚轮去向 |
|---|---|
| 程序开启了鼠标上报（`ESC[?1000h` 等，crossterm 的 `EnableMouseCapture`） | 终端把滚轮编码成鼠标事件（如 SGR `ESC[<64;x;yM`）发给程序，**终端自己不滚动** |
| 未开启鼠标上报，且在**主屏幕** | 终端滚动自己的回滚缓冲区（scrollback），就是“露出之前的命令行输出” |
| 未开启鼠标上报，且在**备用屏幕** | 备用屏幕没有回滚缓冲区。支持 alternate scroll（DECSET 1007）的终端把滚轮翻译成 ↑/↓ 发给程序；不支持的终端什么都不做，或（少数实现）滚动主屏幕的历史 |

鼠标捕获和终端原生拖选是互斥的：开着捕获时，拖动也会被编码成鼠标事件交给程序，终端就无法选中文字。所以 Mako 提供了 F6 选择模式来临时释放捕获。

### 2.2 根因

修复前，F6 只做了 `DisableMouseCapture`，状态栏写着“此时滚轮交给终端”：

1. 进入选择模式后，滚轮由终端处理。我们在备用屏幕上，常见终端（xterm、GNOME Terminal/VTE、Windows Terminal、VS Code 的 xterm.js）会把滚轮翻译成 ↑/↓。
2. Mako 收到 ↑/↓ 后按普通按键路由给输入框 `Editor::key`（`crates/mako-tui/src/editor.rs`）。输入框是单行时，↑/↓ 的含义是**翻输入历史**。
3. 于是用户滚一下滚轮，输入框里就冒出之前发过的指令——这就是“历史记录被滑出来”。对话区一动不动。

另一种表现（露出启动 Mako 之前的命令行输出）来自终端本身：部分 Windows 环境（较老的 Win10 ConPTY、某些 IDE 内置终端）没有把鼠标事件转发给程序，或没有真正隔离备用屏幕，滚轮直接滚动了终端自己的缓冲区。这种情况程序收不到任何事件，只能在“边界与已知限制”中说明。

## 3. 架构与数据流

```mermaid
sequenceDiagram
    participant U as 用户滚轮
    participant T as 终端
    participant M as Mako 主循环
    participant V as View

    Note over M,T: 正常模式：EnableMouseCapture
    U->>T: 滚轮上
    T->>M: Event::Mouse(ScrollUp)
    M->>V: scroll_by(up, 3, 鼠标所在面板)

    Note over M,T: F6 → set_select_mode(true)<br/>DisableMouseCapture + ESC[?1007h
    U->>T: 滚轮上
    T->>M: Event::Key(Up)（alternate scroll 翻译）
    M->>V: select_mode 为真 → scroll_by(up, 3, tools_focused)
    Note over V: 不再进入 Editor 的历史回溯

    Note over M,T: 再按 F6 → set_select_mode(false)<br/>ESC[?1007l + EnableMouseCapture
```

终端模式的生命周期：

| 时机 | 发出的序列 | 代码 |
|---|---|---|
| 启动 | `ratatui::try_init`（raw mode + `ESC[?1049h` 备用屏幕）、`EnableBracketedPaste`、`EnableMouseCapture` | `run_configurable` |
| F6 进入选择模式 | `DisableMouseCapture`、`ESC[?1007h` | `set_select_mode(view, true)` |
| F6 退出选择模式 | `ESC[?1007l`、`EnableMouseCapture` | `set_select_mode(view, false)` |
| F2/F3 设置页返回 | 重新进入备用屏幕、括号粘贴；`set_select_mode(false)` 关 1007 并恢复捕获 | `configure` |
| 退出（含 panic/错误路径） | `DisableBracketedPaste`、`DisableMouseCapture`、`ESC[?1007l`、`ratatui::restore` | `Restore::drop` |

## 4. 关键代码路径

全部在 `crates/mako-tui/src/lib.rs`：

- **`ALTERNATE_SCROLL_ON` / `ALTERNATE_SCROLL_OFF`**：DECSET/DECRST 1007 的转义序列常量。crossterm 0.28 没有对应的 `Command`，用 `crossterm::style::Print` 原样写出。
- **`set_select_mode(view, on)`**：选择模式唯一的切换入口，保证 `view.select_mode` 与终端实际模式一致。进入时先关捕获再开 1007，退出时先关 1007 再开捕获，避免中间出现“两者都关”的窗口期。
- **主循环按键分支**：
  - `KeyCode::F(6)` 调用 `set_select_mode`。
  - `KeyCode::Up | KeyCode::Down if view.select_mode` → `view.scroll_by(up, 3, view.tools_focused)`。这个分支写在落到 `view.editor.key(key)` 的默认分支之前，所以选择模式下 ↑/↓ 不会进入输入历史。步长 3 与鼠标滚轮分支一致，手感相同。
- **`Event::Mouse` 分支**（未改动）：正常模式下 `ScrollUp/ScrollDown` 按鼠标所在列决定滚对话区还是工具侧栏。
- **`configure`**：从 F2/F3 设置页返回时原来直接写 `view.select_mode = false`，现在改用 `set_select_mode(view, false)`，顺带关掉 1007。
- **`Restore::drop`**：退出时补发 `ESC[?1007l`，不把 alternate scroll 留给用户的 shell。
- **状态栏/帮助文案**：状态栏改为“滚轮 / ↑↓ 滚动对话 · F6 返回”；`commands.rs` 的 `/help` 同步说明。

## 5. 设计决策与取舍

| 方案 | 结论 | 原因 |
|---|---|---|
| **选择模式开 1007，↑/↓ 滚动对话（采用）** | ✅ | 拖选复制仍由终端原生完成（最可靠、支持跨行、走系统剪贴板）；滚轮依然滚 Mako；改动小，不影响正常模式 |
| 选择模式下保持鼠标捕获，自己实现拖选高亮 + OSC 52 复制 | ❌ | 要自己实现选区、高亮、宽字符/换行处理，OSC 52 在不少终端（尤其 Windows 公司环境）被禁用，复杂且不可靠 |
| 取消选择模式，提示用户按住 Shift 拖选 | ❌ | Shift 绕过鼠标捕获是多数终端的约定，但不是全部（例如部分 IDE 终端、Windows 上的 conhost），作为唯一方式不稳；可以作为额外技巧 |
| 选择模式下 ↑/↓ 仍是输入历史，只靠 1007 | ❌ | 正是本 bug：1007 把滚轮变成 ↑/↓，必须同时改 ↑/↓ 的含义 |
| 正常模式也把 ↑/↓ 改成滚动 | ❌ | 正常模式下 ↑/↓ 是多行编辑与历史回溯的核心操作，滚动已有 PgUp/PgDn/滚轮 |
| 启动时清空终端回滚缓冲区（`ESC[3J`） | ❌ | 会销毁用户 shell 里的历史输出，破坏性操作 |

取舍：选择模式下 ↑/↓ 不能用于在输入框里移动光标或翻历史。选择模式本来就是“阅读 + 复制”的临时状态，按 F6 即可回到编辑。

## 6. 边界与已知限制

- **终端不支持 DECSET 1007**：选择模式下滚轮可能无效（备用屏幕没有回滚），用 PgUp/PgDn 或退出选择模式后再滚。xterm、VTE、Windows Terminal、iTerm2、xterm.js 都支持或默认如此。
- **终端没有把鼠标事件交给程序**（较老的 Win10 ConPTY、个别 IDE 内置终端）：正常模式下滚轮也会滚动终端自己的缓冲区，露出启动 Mako 前的输出。Mako 收不到事件，无法在程序内修复。建议升级 Windows Terminal / 换用支持鼠标上报的终端；此时用 PgUp/PgDn 阅读。
- 选择模式下 ↑/↓ 只滚对话区（或已聚焦的工具侧栏），不移动输入光标。

## 7. 测试

- **PTY 验收脚本** `scripts/acceptance_wheel_scroll.py`（pyte 模拟终端，真实二进制）：
  1. 启动后确认输出了 `ESC[?1049h`（备用屏幕）与 `ESC[?1000h`（鼠标捕获）。
  2. 提交一条 `HISTORY_PROBE` 使其进入输入历史。
  3. 正常模式发送 SGR 滚轮事件 `ESC[<64;10;10M`，对话区标题变为“阅读历史”。
  4. F6 后确认输出了 `ESC[?1000l` 与 `ESC[?1007h`；发送 ↑（模拟终端翻译后的滚轮），对话区滚动且输入框**不出现** `HISTORY_PROBE`；↓ 滚回最新。
  5. 再按 F6，确认 `ESC[?1007l` 与 `ESC[?1000h`，此时 ↑ 恢复为输入历史。
  6. 退出时确认发出 `ESC[?1007l`。
- **旧版本对照**：同一脚本对修复前的二进制运行，在第 4 步失败——↑ 进入输入历史，对话区没有滚动，复现了用户看到的现象。
- 运行：`python3 scripts/acceptance_wheel_scroll.py --binary target/release/mako`（需要 `pip install pyte`）。
