# 工作模式

普通对话适合大多数任务。遇到下面的情况，可以换一种方式：

| 情况 | 用什么 |
|---|---|
| 改动较大，想先看方案再动手 | [计划模式](#计划模式) `/plan` |
| 目标明确但要很多轮，不想反复说“继续” | [目标模式](#目标模式) `/goal` |
| 能拆成几块互不影响的工作 | [团队模式](#团队模式) `/team` |
| 要批量处理很多文件或工具结果 | [Code Mode](#code-mode) `/code` |

## 计划模式

```text
/plan 把配置加载从 JSON 换成 TOML，旧文件要能继续用
```

Mako 只读代码、不改文件、不执行命令，最后给出一份计划。

- 想调整：直接回复意见，它会修改计划。
- 同意：输入 `/approve`，也可以带上补充，如 `/approve 先只做读取部分`。
- 放弃：输入 `/plan off`。

## 目标模式

```text
/goal tests/auth 下的测试全部通过，并且 cargo clippy 没有警告
```

Mako 会一轮接一轮地推进，直到目标达成、遇到必须由你解决的问题，或者用完预算。

**目标要写成能检验的结果。** “优化一下登录模块”很难判断何时算完，“登录接口的测试全部通过”就很清楚。

| 命令 | 作用 |
|---|---|
| `/goal --turns 10 目标` | 限制最多 10 轮，默认 20，最多 200 |
| `/goal --tokens 500000 目标` | 限制总 token 用量 |
| `/goal` | 查看进度 |
| `/goal pause` | 这一轮结束后暂停 |
| `/goal resume` | 继续 |
| `/goal clear` | 清除目标 |

按 Esc 会立即中断，之后仍可用 `/goal resume` 继续。

审批照常进行，没人处理时它会一直等着。要离开一会儿，可以先在审批窗口里选“本次会话允许同类操作”。

## 团队模式

```text
/team 分别给 parser、formatter、cli 三个模块补单元测试
```

主代理负责拆分任务，最多安排 4 名队友同时工作。适合各部分改动不同文件的任务。如果后一步依赖前一步，用普通对话更合适。

- `/team status` 查看分工和进度
- `/team off` 解散团队

每名队友都会单独调用模型，用量会明显增加。恢复会话时，队友不会一起恢复。

## Code Mode

```text
/code
```

开启后，模型可以写一小段脚本，一次完成多个工具调用，在脚本里筛选和汇总，只把结果带回对话。脚本里的写入、命令和 MCP 调用仍然要审批。输入 `/code off` 关闭。

## 启动时就开启

```sh
mako tui --team
mako tui --code-mode
```

设计细节见各自的技术方案：[计划模式](../todos-plan-mode/04-engineering/technical-design.md)、[目标模式](../goal-mode/04-engineering/technical-design.md)、[团队模式](../agent-team/04-engineering/technical-design.md)、[Code Mode](../code-mode/04-engineering/technical-design.md)。
