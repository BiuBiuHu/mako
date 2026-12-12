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

尚未公开。后续记录匿名下载、实际官网安装、update 检查/重装、公开产物 PTY/P0、观察窗口和漂移复核。无 DB、队列或第三方副作用；测试文件均在隔离 fixture 目录。真实供应商响应未覆盖。
