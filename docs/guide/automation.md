# 脚本与自动化

`mako run` 执行一个任务后退出，适合脚本、定时任务和 CI：

```sh
mako run "总结 src/ 下各模块的职责"
```

## 权限要提前给

非交互模式没有审批窗口，没人能回答“是否允许”，所以要在启动时说清楚。不加参数时，Mako 只能读工作区里的文件。需要什么就加什么：

| 参数 | 允许 |
|---|---|
| `--allow-write` | 在工作区内写文件 |
| `--allow-shell` | 执行命令，**以当前用户身份运行，能影响工作区以外** |
| `--allow-web` | 联网搜索和读网页 |
| `--allow-mcp` | 调用 MCP 工具 |

```sh
mako run --allow-write --allow-shell "修复失败的单元测试，改完重新跑一遍"
```

加了 `--allow-shell` 之后，命令不会再逐条确认。处理不可信的代码或输入时，请放在容器或一次性环境里运行。

## 密钥

在 CI 里用环境变量传 Key，变量名见[配置模型](models.md#使用内置厂商)：

```sh
export DASHSCOPE_API_KEY="$CI_SECRET_DASHSCOPE"
mako run "检查这次改动有没有明显问题"
```

## 传入长任务

用 `-` 从标准输入读取，最多 1 MB：

```sh
git diff main | { echo "审查下面的改动，只列出会导致错误的问题："; cat; } | mako run -
```

附带图片，最多 8 张：

```sh
mako run --image error.png "这个报错是什么意思"
```

## 读取结果

回答输出到 stdout，进度和提示输出到 stderr，所以可以直接重定向：

```sh
mako run "写一份发布说明" > notes.md
```

加 `--json` 得到一行 JSON：

```json
{"goal":null,"paused":false,"steps":1,"text":"……","usage":[{"completion_tokens":1,"prompt_tokens":3}]}
```

| 退出码 | 含义 |
|---|---|
| 0 | 完成 |
| 1 | 出错、达到轮数上限，或目标没有达成 |
| 130 | 被 Ctrl+C 中断 |

退出码 0 只表示 Mako 正常结束。代码改得对不对，请在后面接上你自己的测试命令。

`--json` 各字段的含义：

| 字段 | 含义 |
|---|---|
| `text` | 最终回答 |
| `steps` | 调用模型的轮数 |
| `paused` | 是否因为达到轮数上限而暂停 |
| `goal` | 目标模式的状态，未使用时为 `null` |
| `usage` | 每一轮的 token 用量，格式由厂商决定 |

用 `jq` 取回答：

```sh
mako run --json "用一句话说明这个项目" | jq -r .text
```

## 完整例子

### 提交前审查

保存为 `scripts/ai-review.sh`。它只读，不会改动任何东西：

```sh
#!/bin/sh
set -eu
git diff --cached --quiet && { echo "没有暂存的改动"; exit 0; }
{
  echo "审查下面的改动。只列出会导致错误、数据丢失或安全问题的地方，"
  echo "每条写明文件、行号和原因。没有问题就只回复：无。"
  git diff --cached
} | mako run -
```

标准输入最多 1 MB，改动太大时请分批审查。

### 自动修复，再独立验证

```sh
#!/bin/sh
set -eu
git switch -c "fix/auto-$(date +%Y%m%d%H%M)"
mako run --allow-write --allow-shell \
  "运行 npm test，修复失败的测试。不要删除或跳过测试，不要改 package.json"
npm test                    # 不依赖 Mako 的说法，自己再跑一遍
git diff --stat
```

先建分支，不满意时直接丢弃。最后由脚本自己跑测试，是因为模型说“已通过”只是一段文字。

### GitHub Actions

```yaml
jobs:
  review:
    runs-on: macos-14       # 目前只提供 Apple 芯片的安装包
    steps:
      - uses: actions/checkout@v4
        with: { fetch-depth: 0 }
      - run: |
          curl --proto '=https' --tlsv1.2 -fsSL https://biubiuhu.github.io/mako/install-mako.sh | sh
          echo "$HOME/.local/bin" >> "$GITHUB_PATH"
      - env:
          DASHSCOPE_API_KEY: ${{ secrets.DASHSCOPE_API_KEY }}
        run: |
          { echo "审查下面的改动，只列出会导致错误的问题："; git diff origin/main...HEAD; } | mako run -
```

这个例子没有给任何写入或命令权限。审查外部提交的代码时请保持这样：代码里可能写着诱导模型的文字，而命令能读到环境变量里的 Key。

## 让它自己推进到完成

```sh
mako run --goal --goal-turns 10 --allow-write --allow-shell \
  "npm test 全部通过，且没有跳过任何测试"
```

目标没达成时退出码是 1。

## 保存并接着上次继续

```sh
mako run --session .mako/sessions/nightly.session.json "分析失败的测试"
mako run --session .mako/sessions/nightly.session.json --resume "按刚才的分析修复" --allow-write
```

## 其他方式

- `mako chat`：简单的多轮命令行对话，不使用全屏界面，权限同样由启动参数决定。
- `mako serve`：供其他程序接入的 JSONL 接口，见[协议手册](../runtime-protocol.md)。
- 完整参数：`mako run --help`。
