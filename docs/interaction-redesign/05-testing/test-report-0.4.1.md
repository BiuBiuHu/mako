# Mako 0.4.1 测试报告

环境：macOS Apple Silicon，本地 Rust 1.92.0；模型请求全部为随机 loopback 端口 fixture，无付费模型请求。源码 2488cecee938372e77239b1ef0536a6e94cd361f，主干 merge 9ac10198d80c0742a82b9a9e6a07525812751d5e，运行源码树一致；官网候选 ccb75ac9a3c58cf74eeac7b8fa60958bb9ba7758，Pages 源 gh-pages:/。

## 发布前验证

| 验证 | 结果 | 证据 |
|---|---|---|
| fmt / Clippy / workspace tests | 通过，133 项通过，1 项原生凭证单测默认忽略 | work/release-0.4.1/build.log |
| release build / installer / manifest | 通过，版本 0.4.1，安装失败保留旧程序 | 同上 |
| 8 组 PTY | launch/approvals/workbench/steering/planning/init/context/tui 全部通过 | work/release-0.4.1/pty-*.log |
| 原生钥匙串 | TUI 实际保存、更新、冷启动恢复通过；独立 fixture，不使用用户 Key | pty-tui.log |
| 实际程序 P0 | $ 普通文本、暂停、空 Enter 继续且不重复用户消息、1 秒空闲阈值下 >2 秒持续流通过 | p0-probe.log |
| 草稿五资产下载 | manifest、源码与 SHA-256 一致，隔离安装通过 | draft-release.json、draft-install.log |
| 草稿实际程序 | P0 探针通过 | draft-p0.log |

原始证据均保留主工作区 work/release-0.4.1。源码自审见 04-engineering/code-review.md；PR https://github.com/BiuBiuHu/mako/pull/15 已合并，静态配置与运行源码映射核验通过。

## 产物冻结

```json
{
  "version": "0.4.1",
  "source_commit": "2488cecee938372e77239b1ef0536a6e94cd361f",
  "targets": [
    {
      "target": "aarch64-apple-darwin",
      "version": "0.4.1",
      "commit": "2488cecee938372e77239b1ef0536a6e94cd361f",
      "binary": "mako-aarch64-apple-darwin.bin",
      "sha256": "16e7c054001232757c8f6f2fb176ed7fd1f961523c72b4bd46d9185bab34e3a2"
    }
  ],
  "assets": [
    {
      "name": "install.sh",
      "sha256": "25fec2f11bfaad343117d517e58ec9437da501e7707cbed02de210cdf7237316",
      "size": 3721
    },
    {
      "name": "mako-0.4.1-aarch64-apple-darwin.tar.gz",
      "sha256": "9e4d6b89918b440652a25c89b8afce240d2fdb16c6c5925d5762a8b734c07fb3",
      "size": 3946675
    },
    {
      "name": "mako-aarch64-apple-darwin.bin",
      "sha256": "16e7c054001232757c8f6f2fb176ed7fd1f961523c72b4bd46d9185bab34e3a2",
      "size": 9019552
    }
  ]
}
```

## 生产验证

正式版本于 2026-12-12T09:22:28Z 发布：https://github.com/BiuBiuHu/mako/releases/tag/v0.4.1；tag 与 target/source 均为 2488cecee938372e77239b1ef0536a6e94cd361f。五个公开资产匿名 HTTPS 下载，与本地候选及已验收草稿逐字节一致。

| 线上实际路径 | 结果 | 原始证据 |
|---|---|---|
| 匿名五资产下载、manifest 与 SHA-256 | 通过 | work/release-0.4.1/public/ |
| 压缩包解压与运行 | mako 0.4.1，安装字节与 manifest 一致 | tar-installed/ |
| 官网实际安装脚本 | 匿名安装到隔离目录，mako 0.4.1，安装字节一致 | website-install.log |
| 内置 updater | 从 0.4.0 检查并升级至 0.4.1，随后 --version 0.4.1 --force 重装成功，字节一致 | update.log |
| 正式下载程序 P0 探针 | 通过，$ 普通消息/暂停/继续/长流式输出 | public-p0.log |
| 正式程序启动/审批/工作台 | 全部通过，含实际本地文件变更与命令校验；无用户文件副作用 | public-launch.log、public-approvals.log、public-workbench.log |
| 官网部署来源与内容 | Pages built / ccb75ac9a3c58cf74eeac7b8fa60958bb9ba7758，首页/版本说明/安装脚本均匿名 200，与冻结源码逐字节一致 | pages-build.json、website-verified.log |

DB after 不适用：没有服务端、数据库或迁移；所有验收写入隔离 fixture 目录。真实供应商响应未覆盖；模型请求全部通过 loopback fixture。无 Developer ID 签名/公证，未改变系统安全设置。

观察窗口与最终主干归位待最后核销；不将空日志等同于线上成功。


## 观察与归位

2026-12-12T09:25:13.339727+00:00 主动复核，官网构建后已超过 139 秒。Release/tag、五资产 ID/摘要、Pages source、首页/安装器/manifest 字节均无漂移，实际 updater 再次检查为 0.4.1。公开下载程序的 P0、启动、审批、工作台通过；日志仅有预期成功输出。完整窗口依据主动探针，不依赖自然流量或空日志。脱敏证据见 ../06-ops/observation-0.4.1.json 和 artifact-evidence-0.4.1.json。

默认分支运行源码已合并，临时官网 worktree 已干净移除并归档，用户三个 HTML 的字节未修改；最终发布记录 PR #17 合并后切 main 同步。无遗留 P0/P1 失败。
