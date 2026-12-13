# Mako 0.5.1 测试报告

环境：macOS Apple Silicon，本机 Rust/Python；loopback SSE 模型 fixture，不使用付费模型。
构建 source 60ee30d7db353bce1fb92f50019ce320b387e83e，Code PR #20 merge 9b93f3c8860ae40d43498e7d807b774893c93feb；运行源码树一致。版本 0.5.1，target aarch64-apple-darwin，系统 macOS 11+。

## 发布前验收

| 检查 | 结果 | 原始证据（主工作区） |
|---|---|---|
| fmt / Clippy / workspace tests | 通过，141 项；1 项原生凭证单元测试默认忽略，独立 PTY 覆盖 | work/release-0.5.1/build.log |
| release / installer / manifest | 通过，版本、来源、五资产和 SHA-256 一致 | dist/release-0.5.1、build.log |
| 10 组 PTY | qwen_reasoning/folding/launch/approvals/workbench/steering/planning/init/context/tui 全部通过 | work/release-0.5.1/pty-*.log |
| 原有功能回归 | 可见思考实时显示、自动折叠、工具结果折叠、Ctrl+O、F6 和 OSC 52 输出通过 | pty-folding.log |
| 原有边界回归 | 新会话不复制旧回答，暂停不覆盖答案，设置返回恢复鼠标模式 | TUI 单元测试、pty-folding.log |
| 恢复会话 | 工具默认折叠、Ctrl+O 查看存储结果、/copy 恢复答案，无模型请求 | resume-probe.log |
| 0.4.1 P0 回归 | $ 普通文本、暂停/空 Enter 继续不重发、持续流不受总时长限制 | p0-probe.log |
| 钥匙串 | 真实系统钥匙串保存/更新/冷启动恢复与终端还原通过 | pty-tui.log |
| Qwen 专项 | 空 content 不切断思考；两轮完整 395 字/1.8k 字；分片参数、usage-only、回放和最终回答通过 | pty-qwen_reasoning.log |
| Release 草稿 | 五资产真实下载与隔离安装、源码/摘要、Qwen/folding/P0 通过 | draft/、draft-install.log、draft-folding.log、draft-p0.log |
| 官网本地源 | 版本/下载/安装脚本一致，锚点与 sh -n 通过 | site-preview.log |

本次修改只涉及空片段进度过滤与 TUI 思考结束判断，协议/会话/权限保持不变；回归均来自本次实际二进制与下载草稿，不沿用上一版结果代替。

OSC 52 验证实际输出的控制序列；终端是否接受系统剪贴板写入由终端决定，F6 是选择替代。思考字段是否存在取决于供应商，未做真实付费模型验证。无服务器/数据库迁移，fixture 文件与独立钥匙串项完成隔离和清理，不修改用户会话/凭证。无签名/公证状态变更。

## 冻结产物

```json
{
  "version": "0.5.1",
  "source_commit": "60ee30d7db353bce1fb92f50019ce320b387e83e",
  "targets": [
    {
      "target": "aarch64-apple-darwin",
      "version": "0.5.1",
      "commit": "60ee30d7db353bce1fb92f50019ce320b387e83e",
      "binary": "mako-aarch64-apple-darwin.bin",
      "sha256": "6fbad4edbd6ef7d5df307fd999d06eaf83cb6056b3457c712b57d43a60fb401f"
    }
  ],
  "assets": [
    {
      "name": "install.sh",
      "sha256": "6ca11246feb83bf7dd677b5a41ae0319baa8b947990fd7ae800312b9f2110ba6",
      "size": 3721
    },
    {
      "name": "mako-0.5.1-aarch64-apple-darwin.tar.gz",
      "sha256": "952db295c05beff467e343bc5e4a7fcc0e93d4fd03661ad876e5073933a30948",
      "size": 3960415
    },
    {
      "name": "mako-aarch64-apple-darwin.bin",
      "sha256": "6fbad4edbd6ef7d5df307fd999d06eaf83cb6056b3457c712b57d43a60fb401f",
      "size": 9053184
    }
  ]
}
```

## 生产验收

版本于 2026-12-13T00:55:51Z 公开：https://github.com/BiuBiuHu/mako/releases/tag/v0.5.1。五资产匿名 HTTPS 下载，与已验收草稿和本地候选逐字节一致；来源 60ee30d7db353bce1fb92f50019ce320b387e83e。

| 真实生产路径 | 结果 | 证据 |
|---|---|---|
| 匿名五资产下载、manifest、SHA-256 | 通过，资产不变 | work/release-0.5.1/public/ |
| 压缩包解压运行 | mako 0.5.1，二进制摘要相同 | tar-installed/ |
| 官网安装脚本 | 实际匿名下载并隔离安装 0.5.1，摘要一致 | website-install.log |
| 旧版内置升级 | 0.5.0 → 0.5.1，随后固定版本强制重装，字节一致 | update.log |
| 新功能与核心路径 | 正式程序 qwen_reasoning/folding/launch/approvals/workbench/P0/resume 全通过 | public-*.log |
| 官网来源 | Pages built 4e590b0e205651745ed7e782371c10d6a201ac18，首页/版本说明/安装器与冻结源码相同 | pages-build.json、website-verified.log |
| 观察与漂移 | 2026-12-13T00:58:48.355685+00:00，官网构建后 154 秒，版本/资产/源码/页面无漂移 | ../06-ops/observation.json |

无 DB/队列/第三方迁移，数据 after 不适用；受控副作用仅 fixture 目录和测试专用钥匙串。CLI 没有服务端 runtime 日志，使用真实下载客户端输出、PTY 和受控探针主动验证；未用空日志代替验证。未做真实付费模型测试，终端剪贴板最终接受行为由终端决定。
