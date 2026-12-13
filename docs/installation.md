# 安装与升级

当前发行版仅支持 macOS Apple Silicon（M 系列芯片，macOS 11+）。终端用户无需 Rust、Cargo、Python 或源码。请先从 [Releases](https://github.com/BiuBiuHu/mako/releases) 选择正式版本。

## 官网公开下载

从 [Mako 官网](https://biubiuhu.github.io/mako/) 或公开的 [GitHub Releases](https://github.com/BiuBiuHu/mako/releases) 下载，不需要登录。

推荐在终端中直接安装，脚本会验证 SHA-256 后安装同一正式程序：

```sh
curl --proto '=https' --tlsv1.2 -fsSL \
  https://biubiuhu.github.io/mako/install-mako.sh | sh
```

安装到 ~/.local/bin，并为默认用户 shell 配置 PATH；重新打开终端执行 mako。自定义目录与 MAKO_NO_MODIFY_PATH 变量同下文安装器。

也可手动下载压缩包到“下载”目录后执行：

```sh
mkdir -p "$HOME/.local/bin"
tar -xzf "$HOME/Downloads/mako-0.6.0-aarch64-apple-darwin.tar.gz" \
  -C "$HOME/.local/bin" mako
"$HOME/.local/bin/mako"
```

0.6.0 使用 Developer ID 签名，浏览器下载的程序首次启动时可能需要联网验证。先核对来源与 SHA-256，再按系统提示在“系统设置 → 隐私与安全性”中确认是否允许打开。安装器不修改系统安全设置；未自动移除浏览器下载的 quarantine 标记。

如下载目录不同，替换上面的压缩包路径。可将 ~/.local/bin 加入 PATH，以后直接运行 mako。首次启动在界面配置模型 API Key。

要升级，可以从官网覆盖安装新版本。安装前会校验 SHA-256。

## 名称兼容

正式命令为 `mako`；源码启动脚本 `./han-agent` 会转发到 `./mako`。旧版 `.han-agent/` 项目配置、模型偏好、会话与系统凭证保留；新项目使用 `.mako/`。旧 HAN_AGENT_INSTALL_DIR / HAN_AGENT_VERSION / HAN_AGENT_NO_MODIFY_PATH 安装变量继续兼容，新的 MAKO_* 优先。仓库地址现为 [BiuBiuHu/mako](https://github.com/BiuBiuHu/mako)。

## 启动与升级

重新打开终端后执行：

```sh
mako                 # 直接进入 TUI
mako tui --workspace /path/to/project
mako --version
mako update --check   # 仅显示本地和发布版本
mako update           # 校验并升级当前二进制，无需编译
mako update --version 0.5.1 --force  # 示例：显式回滚至上一个版本
```

更新不会删除会话、模型偏好或系统凭证。下载失败、摘要不符、目标不支持、版本无法启动时保留当前程序。当前版本相同不会重复下载，低版本需要 `--force`。不要从源码构建目录使用 update，建议更新安装目录中的副本；包管理器安装的程序应由对应管理器更新。安装器可重复运行以更新。

macOS 默认安装到 `~/.local/bin`；缺少 PATH 时为 zsh/bash/其它 shell 的 `.zshrc`/`.bashrc`/`.profile` 增加一行，当前终端需重新加载；自定义目录只显示 PATH 指引。无需管理员权限。

```sh
MAKO_INSTALL_DIR="$HOME/tools/bin" sh install.sh
MAKO_VERSION=0.6.0 MAKO_NO_MODIFY_PATH=1 sh install.sh
```

## 平台与依赖

唯一发行 target 为 `aarch64-apple-darwin`，需要 Apple Silicon Mac 和 macOS 11+。Intel Mac、Linux、Windows 暂不提供发行包；历史平台代码与安装脚本不代表当前支持承诺。使用原生 arm64 终端安装，Rosetta x86_64 终端会被拒绝。

公开的 0.5.1 及更早版本使用临时签名。首次切换到 Developer ID 签名版时，macOS 可能要求重新授权读取旧条目 `han-agent.api-key`。确认是自己启动的可信 Mako 后，可以输入登录钥匙串密码并选「始终允许」。选择「允许」只对本次读取生效。不同厂商或 API 地址的条目需要分别授权。

自 0.6.0 起使用固定标识 `io.github.biubiuhu.mako` 和同一开发团队。钥匙串锁定或访问策略变更时，仍可能需要确认。Mako 不修改钥匙串访问控制。代码签名与 Apple 公证是独立步骤，公证状态以各版本发布说明为准。

Release 的 `.tar.gz` 包含二进制、LICENSE 和 README；`.bin` 独立资产供安装器与 updater 使用。`release-manifest.json` 记录源码提交、平台、摘要与大小，`SHA256SUMS` 覆盖所有发布文件。摘要提供下载完整性校验，信任根是维护者的 GitHub 仓库和 HTTPS，不把同源摘要等同于独立数字签名。

## 卸载

删除安装目录中的 `mako`，并按需移除安装器增加的 PATH 项。项目 `.mako/` 会话和系统凭证默认保留，由用户决定是否清理。
