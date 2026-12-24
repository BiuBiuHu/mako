# 安装与升级

目前提供 Apple 芯片 Mac 的安装包，需要 macOS 11 或更高版本。不需要安装 Rust、Python，也不需要登录 GitHub。Intel Mac、Linux 和 Windows 暂无安装包。

## 安装

```sh
curl --proto '=https' --tlsv1.2 -fsSL \
  https://biubiuhu.github.io/mako/install-mako.sh | sh
```

重新打开终端，确认安装成功：

```sh
mako --version
```

不想直接运行网上的脚本，可以先下载，看过内容再执行：

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://biubiuhu.github.io/mako/install-mako.sh -o install-mako.sh
less install-mako.sh
sh install-mako.sh
```

### 安装脚本做了什么

1. 检查系统是不是 Apple 芯片的 Mac。
2. 从 GitHub Releases 下载程序和摘要文件。
3. 核对 SHA-256，再核对 Mako 的开发者签名。任何一项不符就停止，**不会运行下载的程序**。
4. 试运行一次，确认能启动、版本正确。
5. 放到 `~/.local/bin/mako`。
6. 如果这个目录不在 `PATH` 里，在 `.zshrc`（或 `.bashrc`、`.profile`）末尾加一行。

SHA-256 能发现下载损坏，但它和程序来自同一处，不能证明来源；签名才能证明程序确实由 Mako 的开发者发布。

全程不需要管理员权限，也不修改系统安全设置。重复运行就是升级到最新版本。

### 安装选项

| 环境变量 | 作用 | 默认值 |
|---|---|---|
| `MAKO_INSTALL_DIR` | 安装目录 | `~/.local/bin` |
| `MAKO_VERSION` | 安装指定版本，如 `0.10.0` | 最新版本 |
| `MAKO_NO_MODIFY_PATH` | 设为 `1` 时不修改 shell 配置 | 不设 |

变量要传给 `sh`，而不是 `curl`：

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://biubiuhu.github.io/mako/install-mako.sh \
  | MAKO_INSTALL_DIR="$HOME/tools/bin" sh
```

使用自定义目录时，脚本不会修改 `PATH`，只提示你怎么添加。

### 手动安装

在 [Releases](https://github.com/BiuBiuHu/mako/releases) 下载 `mako-版本-aarch64-apple-darwin.tar.gz`，然后：

```sh
mkdir -p "$HOME/.local/bin"
tar -xzf "$HOME/Downloads/mako-0.11.0-aarch64-apple-darwin.tar.gz" \
  -C "$HOME/.local/bin" mako
"$HOME/.local/bin/mako" --version
```

把 `0.11.0` 换成你下载的版本。浏览器下载的程序带有隔离标记，首次启动时 macOS 可能要联网验证。如果被拦下，确认来源无误后，在“系统设置 → 隐私与安全性”里允许。

## 升级

```sh
mako update --check     # 只查看有没有新版本
mako update             # 升级
```

升级同样会核对摘要和签名，全部通过之后才替换当前程序。中途失败时，旧版本保持不变。会话、模型偏好和保存的 Key 都会保留。

正在运行的 Mako 不受影响，重新启动后使用新版本。

### 回退到旧版本

```sh
mako update --version 0.10.0 --force
```

`--force` 表示你确实想安装更低的版本。旧版本可能无法识别新版本写入的会话或配置。

## 卸载

```sh
rm ~/.local/bin/mako
```

其余内容按需清理：

| 内容 | 位置 |
|---|---|
| shell 配置里的 `PATH` | `~/.zshrc` 等文件里 `# Mako` 下面的一行 |
| 用户配置 | `~/.mako/` |
| 会话、图片、上次使用的模型 | 各项目的 `.mako/` 下。注意其中的 `rules/`、`skills/` 可能是团队共享的 |
| 保存的 API Key | “钥匙串访问”里名为 `han-agent.api-key` 的条目 |

## 常见问题

**`command not found: mako`**

重新打开终端。仍然不行时，运行 `echo $PATH`，看有没有 `~/.local/bin` 的完整路径。

**提示仅支持 macOS Apple Silicon**

系统不受支持，或者终端正以 Rosetta 方式运行。运行 `uname -m`，应当显示 `arm64`。

**升级后 macOS 又要求访问钥匙串**

钥匙串按程序的签名授权。0.5.1 及更早版本使用临时签名，换到之后的版本时要重新确认一次。弹窗要的是**登录密码**，选“始终允许”后不再询问；只选“允许”则每次都会问。不同厂商、不同地址的 Key 是不同的条目，要分别授权。

**下载很慢或失败**

设置 `HTTPS_PROXY` 后重试，或者用浏览器下载后手动安装。

**从源码构建的副本能用 `mako update` 吗**

不建议，它会覆盖构建目录里的文件。请把安装的副本和源码分开。

## 名称兼容

Mako 原名 Han Agent。旧的 `.han-agent/` 项目配置、会话和已保存的 Key 仍然可用，新项目使用 `.mako/`。安装脚本也接受旧的 `HAN_AGENT_*` 变量，与 `MAKO_*` 同时存在时以后者为准。

打包、签名和升级的实现见[技术方案](cli-distribution/04-engineering/technical-design.md)。
