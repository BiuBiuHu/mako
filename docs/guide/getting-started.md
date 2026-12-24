# 快速上手

## 1. 安装

发行版支持 Apple 芯片的 Mac（macOS 11 及以上）：

```sh
curl --proto '=https' --tlsv1.2 -fsSL \
  https://biubiuhu.github.io/mako/install-mako.sh | sh
```

重新打开终端，确认安装成功：

```sh
mako --version
```

手动下载、升级和卸载见[安装与升级](../installation.md)。其他系统暂无安装包。

## 2. 准备一个 API Key

Mako 本身不提供模型，需要你自己的模型服务 Key。默认使用通义千问的 `qwen4-max`，对应阿里云百炼的 Key。

用其他厂商也可以，内置了 DeepSeek、智谱 GLM、Kimi、MiniMax 和千问 Token Plan。要接公司网关或其他服务，先看[配置模型](models.md)。

## 3. 启动

```sh
cd /path/to/project
mako
```

Mako 把当前目录当作工作区，文件工具只能读写这个目录里的内容。

第一次启动时会出现“配置 API Key”页面。粘贴 Key，按 Enter，它会存进系统凭证库（macOS 上是钥匙串），下次不用再填。

不用千问的话，运行 `mako tui --select-model`，先选厂商和模型，再填对应的 Key。

> `mako` 后面不能直接跟界面参数。要加参数时写全子命令，例如 `mako tui --provider deepseek`。

## 4. 完成第一个任务

在输入框里写下要做的事，按 Enter 发送：

```text
看一下这个项目的结构，告诉我入口在哪、怎么跑测试
```

再试一个会改文件的任务：

```text
给 README 补一段本地开发的步骤，命令以仓库里实际存在的脚本为准
```

写文件或执行命令之前，Mako 会弹出审批窗口，列出完整内容。按 Enter 允许这一次，按 Esc 拒绝。改得不满意，输入 `/undo` 撤销最近一次文件修改。

## 5. 让它了解你的项目

输入 `/init`，Mako 会阅读项目并生成 `AGENTS.md`，写下构建命令、测试方法和代码约定。以后每次会话都会自动读取这份文件。

## 接下来

- [日常使用](daily-use.md)：快捷键、审批、会话恢复
- [工作模式](modes.md)：大任务怎么交给它
- [配置模型](models.md)：换模型、换地址
