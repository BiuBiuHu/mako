# 安装与升级

终端用户无需 Rust、Cargo、Python 或源码。请先从 [Releases](https://github.com/BiuBiuHu/codingAgent/releases) 选择正式版本。

## 当前私有仓库

仅获得仓库访问权的用户可以下载。分发安装命令不等于授予访问权限；管理员须先把使用者加入仓库。保持私有不会提供匿名下载。

macOS / Linux：安装 GitHub CLI，执行一次 `gh auth login`（仓库 Contents:read 权限），然后：

```sh
installer=$(mktemp)
gh release download --repo BiuBiuHu/codingAgent --pattern install.sh --output "$installer" --clobber && sh "$installer"
rm -f "$installer"
```

Windows PowerShell：授权 GitHub CLI 后：

```powershell
$installer = Join-Path $env:TEMP ([Guid]::NewGuid().ToString('N') + '.ps1')
gh release download --repo BiuBiuHu/codingAgent --pattern install.ps1 --output $installer
if ($LASTEXITCODE -eq 0) { & $installer }
Remove-Item $installer
```

也可在已登录 GitHub 的浏览器里下载对应压缩包及 SHA256SUMS，核对摘要后解压，把可执行文件放入 PATH；这条路径不要求安装 GitHub CLI。后续自动升级可使用 GH_TOKEN/GITHUB_TOKEN（Contents:read），只在当前终端设置；令牌不会写入配置。不要把模型 API Key 当作 GitHub 令牌。

## 公开仓库入口

以下匿名命令仅在仓库由维护者明确改为公开后可用，当前私有仓库不要使用：

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://github.com/BiuBiuHu/codingAgent/releases/latest/download/install.sh | sh
```

```powershell
irm https://github.com/BiuBiuHu/codingAgent/releases/latest/download/install.ps1 | iex
```

## 名称兼容

正式命令为 `mako`；源码启动脚本 `./han-agent` 会转发到 `./mako`。旧版 `.han-agent/` 项目配置、模型偏好、会话与系统凭证保留；新项目使用 `.mako/`。旧 HAN_AGENT_INSTALL_DIR / HAN_AGENT_VERSION / HAN_AGENT_NO_MODIFY_PATH 安装变量继续兼容，新的 MAKO_* 优先。仓库地址没有改名。

## 启动与升级

重新打开终端后执行：

```sh
mako                 # 直接进入 TUI
mako tui --workspace /path/to/project
mako --version
mako update --check   # 仅显示本地和发布版本
mako update           # 校验并升级当前二进制，无需编译
mako update --version 0.4.0 --force  # 固定版本/重装/显式回滚
```

更新不会删除会话、模型偏好或系统凭证。下载失败、摘要不符、目标不支持、版本无法启动时保留当前程序。当前版本相同不会重复下载，低版本需要 `--force`。不要从源码构建目录使用 update，建议更新安装目录中的副本；包管理器安装的程序应由对应管理器更新。安装器可重复运行以更新；Windows 程序运行中请优先使用内置 update，或退出程序后再重装。

Unix 默认安装到 `~/.local/bin`；缺少 PATH 时为 zsh/bash/其它 shell 的 `.zshrc`/`.bashrc`/`.profile` 增加一行，当前终端需重新加载；自定义目录只显示 PATH 指引。Windows 默认 `%LOCALAPPDATA%\Mako\bin`，加入用户 PATH 和安装器当前 PowerShell 的 PATH。无需管理员权限。

```sh
MAKO_INSTALL_DIR="$HOME/tools/bin" sh install.sh
MAKO_VERSION=0.4.0 MAKO_NO_MODIFY_PATH=1 sh install.sh
```

```powershell
.\install.ps1 -InstallDir "$env:USERPROFILE\tools\bin" -Version 0.4.0 -NoModifyPath
```

## 平台与依赖

| 平台 | CPU / target | 系统要求 |
|---|---|---|
| macOS | Apple Silicon / aarch64-apple-darwin | macOS 11+ |
| macOS | Intel / x86_64-apple-darwin | macOS 11+ |
| Linux | x64 / x86_64-unknown-linux-gnu | glibc 2.35+，系统 `/bin/sh` |
| Linux | ARM64 / aarch64-unknown-linux-gnu | glibc 2.35+，系统 `/bin/sh` |
| Windows | x64 / x86_64-pc-windows-msvc | Windows 10/11，命令使用 cmd.exe |

Linux 凭证持久化需 Secret Service（如 GNOME Keyring）；无桌面服务器用 `DASHSCOPE_API_KEY` 等环境变量。Linux 包不适用于 Alpine musl / NixOS；Windows ARM/32 位不在本次矩阵，可使用 WSL。Windows CRT 静态链接；Rust 不需要装在用户机器上。

macOS/Windows 暂无 Developer ID/Authenticode 签名，不声称经过公证；遵循系统的可信来源确认提示。macOS 更新二进制后可能再次请求钥匙串授权，输入的是 Mac 登录密码，不是模型 Key。更新程序不会放宽钥匙串 ACL。

Release 的 `.tar.gz` / `.zip` 包含二进制、LICENSE 和 README；`.bin` / `.exe` 独立资产供安装器与 updater 使用。`release-manifest.json` 记录源码提交、平台、摘要与大小，`SHA256SUMS` 覆盖所有发布文件。摘要提供下载完整性校验，信任根是维护者的 GitHub 仓库和 HTTPS，不把同源摘要等同于独立数字签名。

## 卸载

删除安装目录中的 `mako`（Windows 为 `mako.exe`），并按需移除安装器增加的 PATH 项。项目 `.mako/` 会话和系统凭证默认保留，由用户决定是否清理。
