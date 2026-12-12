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
tar -xzf "$HOME/Downloads/mako-0.4.1-aarch64-apple-darwin.tar.gz" \
  -C "$HOME/.local/bin" mako
"$HOME/.local/bin/mako"
```

浏览器下载的未签名程序可能被 macOS 隔离并要求确认。先核对来源与 SHA-256，再按系统提示在“系统设置 → 隐私与安全性”中确认是否允许打开。安装器不修改系统安全设置；未自动移除浏览器下载的 quarantine 标记。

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
mako update --version 0.4.1 --force  # 固定版本/重装/显式回滚
```

更新不会删除会话、模型偏好或系统凭证。下载失败、摘要不符、目标不支持、版本无法启动时保留当前程序。当前版本相同不会重复下载，低版本需要 `--force`。不要从源码构建目录使用 update，建议更新安装目录中的副本；包管理器安装的程序应由对应管理器更新。安装器可重复运行以更新。

macOS 默认安装到 `~/.local/bin`；缺少 PATH 时为 zsh/bash/其它 shell 的 `.zshrc`/`.bashrc`/`.profile` 增加一行，当前终端需重新加载；自定义目录只显示 PATH 指引。无需管理员权限。

```sh
MAKO_INSTALL_DIR="$HOME/tools/bin" sh install.sh
MAKO_VERSION=0.4.1 MAKO_NO_MODIFY_PATH=1 sh install.sh
```

## 平台与依赖

唯一发行 target 为 `aarch64-apple-darwin`，需要 Apple Silicon Mac 和 macOS 11+。Intel Mac、Linux、Windows 暂不提供发行包；历史平台代码与安装脚本不代表当前支持承诺。使用原生 arm64 终端安装，Rosetta x86_64 终端会被拒绝。

macOS 暂无 Developer ID 签名或公证，遵循系统的可信来源确认提示。更新二进制后可能再次请求钥匙串授权，输入的是 Mac 登录密码，不是模型 Key。更新程序不会放宽钥匙串 ACL。

Release 的 `.tar.gz` 包含二进制、LICENSE 和 README；`.bin` 独立资产供安装器与 updater 使用。`release-manifest.json` 记录源码提交、平台、摘要与大小，`SHA256SUMS` 覆盖所有发布文件。摘要提供下载完整性校验，信任根是维护者的 GitHub 仓库和 HTTPS，不把同源摘要等同于独立数字签名。

## 卸载

删除安装目录中的 `mako`，并按需移除安装器增加的 PATH 项。项目 `.mako/` 会话和系统凭证默认保留，由用户决定是否清理。
