# 脚本与自动化

`mako run` 执行一个任务后退出，适合脚本、定时任务和 CI：

```sh
mako run "总结 src/ 下各模块的职责"
```

## 权限要提前给

非交互模式没有审批窗口。不加参数时，Mako 只能读工作区里的文件。需要什么就加什么：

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
