# Mako 0.5.0 测试报告

环境：macOS Apple Silicon，本机 Rust/Python；loopback SSE 模型 fixture，不使用付费模型。
构建 source 984824f0a847b31e4f9152b1886e5699892600db，Code PR #18 merge bd3e7949c6180665e81c5376d1048a9d2cebb1fe；运行源码树一致。版本 0.5.0，target aarch64-apple-darwin，系统 macOS 11+。

## 发布前验收

| 检查 | 结果 | 原始证据（主工作区） |
|---|---|---|
| fmt / Clippy / workspace tests | 通过，141 项；1 项原生凭证单元测试默认忽略，独立 PTY 覆盖 | work/release-0.5.0/build.log |
| release / installer / manifest | 通过，版本、来源、五资产和 SHA-256 一致 | dist/release-0.5.0、build.log |
| 9 组 PTY | folding/launch/approvals/workbench/steering/planning/init/context/tui 全部通过 | work/release-0.5.0/pty-*.log |
| 新功能 | 可见思考实时显示、自动折叠、工具结果折叠、Ctrl+O、F6 和 OSC 52 输出通过 | pty-folding.log |
| 新边界 | 新会话不复制旧回答，暂停不覆盖答案，设置返回恢复鼠标模式 | TUI 单元测试、pty-folding.log |
| 恢复会话 | 工具默认折叠、Ctrl+O 查看存储结果、/copy 恢复答案，无模型请求 | resume-probe.log |
| 0.4.1 P0 回归 | $ 普通文本、暂停/空 Enter 继续不重发、持续流不受总时长限制 | p0-probe.log |
| 钥匙串 | 真实系统钥匙串保存/更新/冷启动恢复与终端还原通过 | pty-tui.log |
| Release 草稿 | 五资产真实下载与隔离安装、源码/摘要、folding/P0 通过 | draft/、draft-install.log、draft-folding.log、draft-p0.log |
| 官网本地源 | 版本/下载/安装脚本一致，锚点与 sh -n 通过 | site-preview.log |

初轮新增 /new 用例未关闭现有命令详情层，修正验收步骤后通过；原 TUI 用例等待已被新版底栏移除的 PgUp/PgDn 文案，改为等待 Enter 发送，完整滚动/模型/钥匙串断言仍保留并通过。初轮失败原始日志保留，不计为产品回归通过依据。

OSC 52 验证实际输出的控制序列；终端是否接受系统剪贴板写入由终端决定，F6 是选择替代。思考字段是否存在取决于供应商，未做真实付费模型验证。无服务器/数据库迁移，fixture 文件与独立钥匙串项完成隔离和清理，不修改用户会话/凭证。无签名/公证状态变更。

## 冻结产物

```json
{
  "version": "0.5.0",
  "source_commit": "984824f0a847b31e4f9152b1886e5699892600db",
  "targets": [
    {
      "target": "aarch64-apple-darwin",
      "version": "0.5.0",
      "commit": "984824f0a847b31e4f9152b1886e5699892600db",
      "binary": "mako-aarch64-apple-darwin.bin",
      "sha256": "529c76eee1522cf5bc8b4f38198580d77ae371eb6f27802fd36a4385b75ddb36"
    }
  ],
  "assets": [
    {
      "name": "install.sh",
      "sha256": "02d2c4737ba54f9814a3391ba237249377efc8e51b39b8c7b9f5ec9d42d67578",
      "size": 3721
    },
    {
      "name": "mako-0.5.0-aarch64-apple-darwin.tar.gz",
      "sha256": "571e3a1b33b13d553634adf3444d63f188f83e1771bba4acbc90d673e833994c",
      "size": 3960343
    },
    {
      "name": "mako-aarch64-apple-darwin.bin",
      "sha256": "529c76eee1522cf5bc8b4f38198580d77ae371eb6f27802fd36a4385b75ddb36",
      "size": 9053200
    }
  ]
}
```

## 生产验收

当前为草稿验收通过，尚未公开；生产安装/升级、正式二进制 folding/P0/恢复会话/核心 PTY、观察和来源核销待回填。
