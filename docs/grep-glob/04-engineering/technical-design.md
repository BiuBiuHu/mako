# 正则搜索（grep）与按模式找文件（glob）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-11 | 初版：新增 `grep`、`glob` 工具，`search` 退为兼容别名 |
| v1.0 | 2026-12-24 | 补充关键代码路径与测试对照 |

## 1. 结论

新增两个只读工具，对标 Claude Code 的 Grep 和 Glob：

1. **`grep`**：正则搜索文件内容。支持按文件模式过滤、忽略大小写、按字面量搜索、上下文行，以及三种输出方式（匹配行、只列文件、按文件计数）。
2. **`glob`**：按模式找文件，例如 `**/*.rs`、`src/**/test_*.py`。结果按修改时间从新到旧排序。

工具列表里用 `grep` 替换原来的 `search`。`search` 的执行代码保留，旧会话和直接调用不受影响；子代理配置里写 `search` 的会自动映射到 `grep`。`list_files` 保留，用于浏览目录结构。

## 2. 背景与问题

现在只有两个查找工具：

- `search`：只支持字面量，不能用正则，也不能按文件类型过滤。模型想找 `fn \w+_test` 或只看 `*.rs` 时，只能在 shell 里跑 `grep`/`rg`。
- `list_files`：只能列出一个目录下的全部文件，没有模式过滤，最多 500 个。大仓库里找“所有 `Cargo.toml`”要么被截断，要么要多次调用。

后果：

1. 只读场景（默认权限、计划模式、只读子代理）下没有 shell，模型几乎无法高效定位代码。计划模式刚上线，这个问题更突出。
2. 有 shell 时，模型用 `run_command grep ...` 每次都要审批，而且平台差异大：Windows 上没有 grep，macOS 的 BSD grep 参数和 GNU 不同。
3. 上下文浪费：`list_files` 返回大量无关文件，`search` 不能限定范围，匹配结果里混着测试数据、文档等无关内容。

## 3. 目标与非目标

**目标**

1. 只读权限下就能完成“按正则找代码”和“按模式找文件”，不需要 shell，也不需要审批。
2. 跨平台行为一致，不依赖系统上的 grep/rg。
3. 输出有上限，不会撑爆上下文；截断时明确告诉模型。
4. 遵守现有安全边界：只在工作区内、不跟随符号链接、尊重 `.gitignore`、跳过 `.git`/`target`/`node_modules`。

**非目标**

- 跨行正则（multiline）：用得少，而且需要把整个文件当一个字符串匹配，先不做。
- 搜索二进制文件、超过 2 MiB 的文件：与 `read_file` 的限制保持一致。
- 调用外部 ripgrep：见 4.1。

## 4. 关键决策与理由

### 4.1 在进程内实现，不调用外部 rg/grep

| 方案 | 优点 | 缺点 |
|---|---|---|
| A. 调用系统 `rg` 或 `grep` | 速度最快，功能全 | 用户机器上不一定有；Windows 默认没有 grep；参数差异大；本质上是执行命令，需要 shell 权限和审批 |
| B. 打包 ripgrep 二进制 | 速度快，行为一致 | 每个平台多 5 MB 左右，发布流程更复杂，还要处理许可证和升级 |
| **C. 用 Rust 的 `regex` + 现有的 `ignore` 遍历（选用）** | 跨平台一致；只读工具无需审批；`ignore` 和 `regex` 本身就是 ripgrep 的核心组件，并且已经在依赖树中 | 单线程，比 rg 慢；对代码仓库常见规模（几万个文件）够用 |

`regex` 已经是 `globset` 和 `ignore` 的间接依赖，这次只是改为直接依赖，不会引入新的代码。

### 4.2 正则安全：用线性时间引擎并设置编译上限

模型提供的正则不可信。Rust 的 `regex` 保证匹配时间与输入长度成线性关系，不存在回溯爆炸（ReDoS）。我们另外把编译后的大小限制在 1 MiB，防止 `a{1000}{1000}` 这类模式占用大量内存。代价是不支持反向引用和环视，这和 ripgrep 默认模式一致，模型通常知道这一点；编译失败时会返回包含原因的工具错误。

### 4.3 用 `grep` 替换 `search`，而不是两个都暴露

| 方案 | 问题 |
|---|---|
| 保留 `search`，再加 `grep` | 两个工具功能重叠，模型要猜用哪个，弱模型容易选错 |
| 直接删除 `search` | 子代理配置里写了 `search` 的项目会报错 |
| **工具列表只提供 `grep`；`search` 的执行代码保留，并在子代理配置中映射到 `grep`（选用）** | 模型只看到一个工具；旧配置继续可用 |

`grep` 设置 `literal: true` 时就是原来的 `search`，能力只多不少。子代理别名 `Grep` 映射到 `grep`，`Glob` 映射到 `glob`，与 Claude Code 的含义一致。原来 `Glob` 映射到 `list_files`，因为当时没有真正的 glob 工具。子代理默认工具变为 `read_file`、`list_files`、`glob`、`grep`。

### 4.4 输出方式与上限

三种 `output_mode` 对应三个常见意图，目的是用尽量少的 token 回答问题：

- `content`（默认）：匹配行加上可选的上下文行。用于看代码。
- `files_with_matches`：只返回文件路径。用于“哪些文件用到了 X”。
- `count`：每个文件的匹配数。用于评估改动范围。

上限：

- 结果条数由 `max_results` 控制，默认 100，最多 500。
- 每行截断到 300 字符。
- 扫描最多 20000 个条目、累计读取 64 MiB，超过就停止并返回 `truncated: true`。

`content` 模式下，上下文行与匹配行分开标记（`"match": false`），相邻片段不重复输出。

### 4.5 glob 匹配规则与排序

- 模式相对于 `path` 匹配，使用 `globset`（与 rules 的 `paths` 一样），`*` 不跨目录，`**` 跨目录。
- 模式里没有 `/` 时，按文件名匹配，因此 `*.rs` 能找到任何目录下的 rs 文件。这是模型最常见的写法；如果严格按路径匹配，`*.rs` 只能匹配根目录，模型会以为“没有 rs 文件”。
- 结果按修改时间从新到旧排序，最近改过的文件通常和当前任务最相关。Claude Code 也是这样做的。
- 默认最多返回 200 个，上限 1000 个。

### 4.6 坏条目跳过而不是中断

遍历中遇到无权限的目录、读取失败或非 UTF-8 的文件，直接跳过并计入 `skipped`，不让整个搜索失败。这与 P0（#5）对 `search`/`list_files` 的修复思路一致。新工具的代码在独立模块里，与 #5 不冲突。

## 5. 详细设计

### 5.1 参数

```text
grep {
  pattern: string            // 必填，正则（literal=true 时按字面量）
  path?: string = "."        // 目录或单个文件
  glob?: string              // 文件过滤，如 "*.rs"、"src/**/*.ts"
  case_insensitive?: bool = false
  literal?: bool = false
  output_mode?: "content" | "files_with_matches" | "count" = "content"
  context?: 0..=10 = 0
  max_results?: 1..=500 = 100
}
glob {
  pattern: string            // 必填
  path?: string = "."
  max_results?: 1..=1000 = 200
}
```

### 5.2 返回

```text
grep content:            {matches:[{path,line,text,match}], files_searched, skipped, truncated}
grep files_with_matches: {files:[path], files_searched, skipped, truncated}
grep count:              {counts:[{path,count}], total, files_searched, skipped, truncated}
glob:                    {files:[path], total_matched, skipped, truncated}
```

### 5.3 代码位置

- `crates/mako-sdk/src/tools/finder.rs`：`grep`、`glob` 的实现，以及 glob 编译的公共函数。
- `tools.rs`：在 `definitions` 中用 `grep` 替换 `search`，加入 `glob`；`execute` 中把这两个名字分派给 finder 模块。
- `extensions.rs`：子代理别名与默认工具的调整。
- TUI `tool_output.rs`：为两个工具提供简洁的结果显示（路径:行号）。

## 6. 风险与应对

| 风险 | 应对 |
|---|---|
| 大仓库搜索慢 | 扫描数量和读取字节数都有上限，超过就截断并提示模型缩小 `path` 或加 `glob` |
| 模型写出 PCRE 语法（如环视） | 编译失败时返回明确的错误，模型可以改写或改用 `literal` |
| 现有提示词或文档里引用了 `search` | README 与项目定制文档一起更新；`search` 仍可执行 |
| 修改时间排序在不同平台上精度不同 | 时间相同时按路径排序，保证结果稳定 |

## 7. 关键代码路径

全部在 `crates/mako-sdk/src/tools/finder.rs`，两个工具共用同一套遍历规则。

### 7.1 限制

| 限制 | 值 | 防的是什么 |
|---|---|---|
| `MAX_SCANNED` | 20,000 个条目 | 在超大目录里遍历不完 |
| `MAX_READ_BYTES` | 64 MiB | 读取大量大文件 |
| 编译后的正则 | 1 MiB | `(a{1000}){1000}` 之类的表达式耗尽内存 |
| 单行 | 300 个字符 | 压缩过的 JS 一行就有几 MB |

任何一项触发都会返回 `truncated: true`，模型据此缩小范围，而不是误以为“没有更多了”。

### 7.2 `grep` 的流程

```text
解析参数 GrepArgs（deny_unknown_fields）
  → 编译正则（literal 时先转义）和 glob 过滤器
  → resolve(path)：和 read_file 相同的路径检查
  → walk()：遵守 .gitignore，跳过隐藏文件和符号链接
      → 每个文件：glob 过滤 → 再次 resolve → 累计字节 → read_text（非 UTF-8 跳过）
      → 逐行匹配，按 output_mode 收集
```

三个值得留意的细节：

- **每个文件都重新 `resolve`。** 遍历器自己会跳过符号链接，但起点本身可能就是一个链接。再检查一次，保证读取的文件一定在工作区内。
- **`full` 标志。** 达到 `max_results` 后不立即停止，而是继续找到下一个匹配才置 `truncated`。否则“恰好等于上限”和“还有更多”无法区分。
- **上下文行**带 `match: false`，相邻匹配的上下文合并，同一行不会出现两次。

### 7.3 `glob` 的流程

`matcher` 判断模式里有没有 `/`：没有就只匹配文件名，所以 `*.rs` 能找到任意深度的文件，符合多数人的直觉；有 `/` 则匹配完整相对路径。

收集完再排序，先按修改时间从新到旧，时间相同按路径。最近改过的文件通常最相关。**先排序后截断**，保证留下的确实是最新的那些；`total_matched` 告诉模型总共有多少。

## 8. 测试

测试名就是需求清单，可以对照源码阅读：

| 测试 | 覆盖 |
|---|---|
| `grep_matches_regex_and_respects_ignore_rules` | 正则匹配；`.gitignore`、隐藏文件、`target` 不出现 |
| `grep_literal_case_and_glob_filter` | 字面量、大小写、文件过滤 |
| `grep_output_modes` | 三种输出方式 |
| `grep_context_lines_are_marked_and_not_repeated` | 上下文行有标记且不重复 |
| `grep_limits_and_truncation` | 上限和 `truncated` |
| `grep_rejects_bad_input` | 无效正则、越界路径返回错误 |
| `glob_finds_files_newest_first` | 匹配规则与排序 |
| `symlinks_are_never_followed` | 符号链接不会被跟随 |
| `subagent_tool_aliases_map_to_grep_and_glob` | 子代理别名（`mako-runtime`） |

**覆盖要点**

- grep：正则匹配；`literal` 下正则元字符按字面处理；忽略大小写；`glob` 过滤；三种输出模式；上下文行与匹配行区分且相邻片段不重复；结果上限与 `truncated`；无效正则和超大正则返回错误；尊重 `.gitignore`、隐藏文件和 `target`；非 UTF-8 文件跳过；单文件路径；越出工作区的路径被拒绝。
- glob：`**/*.rs` 跨目录；无 `/` 的模式按文件名匹配；按修改时间排序；结果上限；无效模式报错；尊重 `.gitignore`。
- 子代理：`Grep`/`Glob`/`search` 映射正确；默认工具集包含 `grep`、`glob`。
- 回归：`cargo test --workspace` 和 PTY 验收脚本全部通过。
