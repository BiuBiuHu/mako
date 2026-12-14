# 滚轮为什么会“滑出历史记录”：鼠标捕获、备用屏幕与 DECSET 1007

> 对应修复：[PR #37](https://github.com/BiuBiuHu/mako/pull/37)（2026-12-14）
> 技术方案：[mouse-wheel-scroll](../mouse-wheel-scroll/04-engineering/technical-design.md)
> 关键词：TUI、alternate screen、mouse capture、alternate scroll、输入历史

## 1. 现象

用户反馈：“窗口滑动，会把终端历史的记录也滑出来。”滚轮本该滚动 Mako 的对话，却冒出了别的“历史”。

这句话其实有两种可能的含义：

- A：滚出了**启动 Mako 之前**的 shell 输出（终端自己的回滚缓冲区）；
- B：输入框里冒出了**之前发过的指令**（Mako 的输入历史）。

两者的成因完全不同。排查的第一步，就是搞清楚终端里的滚轮到底归谁。

## 2. 背景：终端里滚轮的三种去向

| 终端状态 | 滚轮去向 |
|---|---|
| 程序开启了鼠标上报（`ESC[?1000h` 等，crossterm 的 `EnableMouseCapture`） | 终端把滚轮编码成鼠标事件（如 SGR `ESC[<64;x;yM`）发给程序，**自己不滚动** |
| 未开启鼠标上报，在**主屏幕** | 终端滚动自己的回滚缓冲区，露出之前的命令行输出 |
| 未开启鼠标上报，在**备用屏幕** | 备用屏幕没有回滚缓冲区。支持 alternate scroll（DECSET 1007）的终端把滚轮翻译成 ↑/↓ 发给程序；不支持的什么也不做，少数实现会滚动主屏幕的历史 |

还有一条关键约束：**鼠标捕获和终端原生拖选是互斥的**。开着捕获时，拖动也被编码成鼠标事件交给程序，终端就选不中文字。所以 Mako 提供了 F6“选择模式”，临时释放鼠标捕获来复制文字。

## 3. 排查

Mako 本身已经在备用屏幕上运行，并且开了鼠标捕获。正常模式下滚轮由 Mako 自己处理、滚动对话区，这条路没问题。

问题出在 F6 选择模式。修复前它只做了 `DisableMouseCapture`，状态栏还写着“此时滚轮交给终端”：

1. 进入选择模式后，滚轮由终端处理。我们在备用屏幕上，常见终端（xterm、GNOME Terminal/VTE、Windows Terminal、VS Code 的 xterm.js）会把滚轮翻译成 ↑/↓。
2. Mako 收到 ↑/↓，按普通按键交给输入框 `Editor::key`。输入框是单行时，↑/↓ 的含义是**翻输入历史**。
3. 于是滚一下滚轮，输入框里就冒出之前发过的指令。对话区一动不动。

这就是含义 B。

含义 A（露出启动前的 shell 输出）来自终端自身：部分 Windows 环境（较老的 Win10 ConPTY、某些 IDE 内置终端）没有把鼠标事件转发给程序，或没有真正隔离备用屏幕。这时程序**收不到任何事件**，只能在文档里说明。

> 经验一：用户描述的是“看到的结果”，同一个描述背后可能是两个完全不同的机制。先把可能的机制列出来，再逐个确认哪些是程序能修的。

## 4. 根因

“释放鼠标”这一步本身没错，错在没有想到释放之后滚轮会**变成方向键**，而方向键在 Mako 里另有含义。两个各自合理的设计（选择模式释放鼠标、单行输入框 ↑ 翻历史）组合在一起，就出了问题。

## 5. 方案：选择模式下主动开启 1007，并改变 ↑/↓ 的含义

```
正常模式：EnableMouseCapture
  滚轮 → Event::Mouse(ScrollUp) → view.scroll_by(...)

F6 → set_select_mode(true)：DisableMouseCapture + ESC[?1007h
  滚轮 → 终端翻译成 ↑ → Event::Key(Up)
       → select_mode 为真 → view.scroll_by(up, 3, ...)   （不再进入输入历史）

再按 F6 → set_select_mode(false)：ESC[?1007l + EnableMouseCapture
```

### 5.1 唯一的切换入口

`crates/mako-tui/src/lib.rs`：

```rust
const ALTERNATE_SCROLL_ON: &str = "\x1b[?1007h";
const ALTERNATE_SCROLL_OFF: &str = "\x1b[?1007l";

fn set_select_mode(view: &mut View, on: bool) -> Result<()> {
    view.select_mode = on;
    if on {
        execute!(io::stdout(), DisableMouseCapture,
                 crossterm::style::Print(ALTERNATE_SCROLL_ON))?;
    } else {
        execute!(io::stdout(), crossterm::style::Print(ALTERNATE_SCROLL_OFF),
                 EnableMouseCapture)?;
    }
    Ok(())
}
```

几个细节：

- crossterm 0.28 没有 1007 对应的 `Command`，所以用 `Print` 原样写转义序列。
- 进入时先关捕获再开 1007，退出时先关 1007 再开捕获，避免出现“两者都关”的窗口期。
- 所有改 `select_mode` 的地方都走这个函数，保证 `view.select_mode` 和终端的实际模式一致。从 F2/F3 设置页返回时原来直接写 `view.select_mode = false`，现在也改成调用它。

> 经验二：程序内的一个布尔量如果对应着外部（终端）的一个状态，就只给它留一个修改入口，在入口里同时改两边。

### 5.2 ↑/↓ 的新分支

```rust
KeyCode::Up | KeyCode::Down if view.select_mode =>
    view.scroll_by(key.code == KeyCode::Up, 3, view.tools_focused),
```

这个分支写在落到 `view.editor.key(key)` 的默认分支之前。步长 3 和鼠标滚轮分支一致，手感相同。

### 5.3 退出时恢复终端

`Restore::drop` 补发 `ESC[?1007l`，不把 alternate scroll 留给用户的 shell。`Drop` 在 panic 和错误路径上也会执行。

> 经验三：TUI 打开的每一个终端模式，都要在退出路径上关掉。用 `Drop` 守卫比在每个 return 前手动清理可靠。

## 6. 考虑过但放弃的方案

| 方案 | 为什么放弃 |
|---|---|
| 选择模式下保持鼠标捕获，自己实现拖选高亮 + OSC 52 复制 | 要自己处理选区、高亮、宽字符和换行；OSC 52 在不少终端（尤其 Windows 公司环境）被禁用 |
| 取消选择模式，提示按住 Shift 拖选 | Shift 绕过捕获是多数终端的约定，但不是全部（部分 IDE 终端、Windows conhost） |
| 只开 1007，不改 ↑/↓ | 这正是 bug 本身：1007 把滚轮变成 ↑/↓ |
| 正常模式也把 ↑/↓ 改成滚动 | 正常模式下 ↑/↓ 是多行编辑和历史回溯的核心操作 |
| 启动时清空终端回滚缓冲区（`ESC[3J`） | 会销毁用户 shell 里的历史输出，破坏性操作 |

取舍：选择模式下 ↑/↓ 不能移动光标、不能翻历史。选择模式本来就是“阅读 + 复制”的临时状态，按 F6 就回到编辑。

## 7. 验证

PTY 验收脚本 `scripts/acceptance_wheel_scroll.py` 用 pyte 模拟终端，跑真实二进制：

1. 启动后确认输出了 `ESC[?1049h`（备用屏幕）和 `ESC[?1000h`（鼠标捕获）；
2. 提交一条 `HISTORY_PROBE` 使其进入输入历史；
3. 正常模式发 SGR 滚轮事件，对话区标题变为“阅读历史”；
4. F6 后确认 `ESC[?1000l` 和 `ESC[?1007h`；发 ↑（模拟终端翻译后的滚轮），对话区滚动，输入框**不出现** `HISTORY_PROBE`；
5. 再按 F6，确认 `ESC[?1007l` 和 `ESC[?1000h`，↑ 恢复为输入历史；
6. 退出时确认发出 `ESC[?1007l`。

对修复前的二进制跑同一脚本，第 4 步失败，复现了用户看到的现象。

> 经验四：TUI 的问题很难用单元测试覆盖。直接检查程序**写给终端的转义序列**，再用终端模拟器看屏幕内容，是可靠的验收方式。

## 8. 留下的限制

- 终端不支持 1007：选择模式下滚轮可能无效，用 PgUp/PgDn。
- 终端不把鼠标事件交给程序：正常模式下滚轮也会滚动终端自己的缓冲区（含义 A），程序内无法修复。建议换用 Windows Terminal 等支持鼠标上报的终端。

## 9. 可以带走的经验

1. 先列出用户描述背后的所有可能机制，再区分哪些能修。
2. 释放一种输入（鼠标）时，想一想它会以什么形式回来（方向键）。
3. 对应外部状态的标志位只留一个修改入口。
4. 终端模式在 `Drop` 里统一恢复。
5. 用 PTY + 终端模拟器验收 TUI，并用旧二进制证明脚本确实能抓到 bug。
