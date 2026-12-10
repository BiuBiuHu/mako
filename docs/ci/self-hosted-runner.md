# 自托管 Mac runner 与 CI 分工

仓库是私有的，GitHub 托管 runner 按分钟计费：Linux 1 倍、Windows 2 倍、macOS 10 倍，免费额度用完后 job 会直接无法启动。因此 CI 按下面的方式分工：macOS 全部放到一台自托管的 Apple Silicon Mac 上，云端只跑便宜的 Linux，Windows 只在发布时运行。

## 各 workflow 在哪里运行

| Workflow | 触发 | Linux | macOS | Windows |
| --- | --- | --- | --- | --- |
| `ci.yml` | PR | GitHub 托管 `ubuntu-latest` | 不运行 | 不运行 |
| `ci.yml` | push 到 main、手动 | GitHub 托管 `ubuntu-latest` | 自托管 Mac | 不运行 |
| `release.yml` | 仅手动 | 托管 x86_64 + arm64 | 自托管 Mac：arm64 原生，x86_64 交叉编译后经 Rosetta 测试 | 托管 `windows-2022` |
| `verify-release.yml` | 仅手动 | 托管 x86_64 + arm64 | 自托管 Mac：arm64 原生，x86_64 用 `arch -x86_64` | 托管 `windows-2022` |

PR 不依赖 Mac：Mac 关机或离线时 PR 照常检查；main 上的 macOS job 会排队，Mac 上线后自动执行，排队超过 24 小时会失败。

## 一次性准备

需要一台 Apple Silicon Mac。建议新建一个专用的 macOS 用户（例如 `mako-ci`）来跑 runner：runner 会执行 PR 里的代码，并会把该用户的 Rust 默认工具链设为 stable，与个人账户隔离更安全。

在该用户下执行：

```sh
xcode-select --install                                   # 提供 git、clang、/usr/bin/python3
softwareupdate --install-rosetta --agree-to-license      # x86_64 测试与验收需要
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
rustup target add x86_64-apple-darwin
brew install gh                                           # verify-release.yml 下载私有 Release 用
```

## 注册 runner

1. 打开仓库 **Settings → Actions → Runners → New self-hosted runner**，选择 **macOS / ARM64**。
2. 按页面给出的命令下载并解压 runner，然后配置（页面会给出一次性 token）：

   ```sh
   ./config.sh --url https://github.com/BiuBiuHu/codingAgent --token <页面上的 TOKEN> --name mako-mac --unattended
   ```

   默认标签已经包含 workflow 使用的 `self-hosted`、`macOS`、`ARM64`，无需额外添加。
3. 安装为 launchd 服务，开机登录后自动运行：

   ```sh
   ./svc.sh install
   ./svc.sh start
   ./svc.sh status
   ```

   服务以 LaunchAgent 方式运行，需要该用户处于登录状态（可在系统设置里为专用用户开启自动登录，或用快速用户切换保持登录）。验收脚本会用到系统 Keychain，LaunchAgent 会话可以访问。
4. 回到 Runners 页面，确认 `mako-mac` 显示为 **Idle**。

## 安全设置

- 在 **Settings → Actions → General** 中，确认外部协作者和 fork 的 PR 需要审批后才能运行 workflow。自托管 runner 会以专用用户的权限执行 PR 代码。
- 不要在专用用户下保存个人凭证。workflow 通过 `GH_TOKEN` 使用 job 自带的令牌，runner 上的 `gh` 无需登录。

## 验证

注册完成后，在 Actions 页面手动运行一次 **Rust CI**（workflow_dispatch），应看到 `check (linux)` 跑在 GitHub 托管 runner 上，`check (macos)` 跑在 `mako-mac` 上。
