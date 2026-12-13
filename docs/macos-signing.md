# macOS 签名与跨版本钥匙串验收

Mako 使用独立的代码标识 `io.github.biubiuhu.mako`。开发团队固定为 `34FC22LBT5`。升级时应保持两者及指定要求（Designated Requirement）稳定。钥匙串继续沿用 `han-agent.api-key`，按厂商和 API 地址分开保存。首次从临时签名切换时，已有条目可能需要一次重新授权。

## 本地构建

在有签名权限的 Mac 上，确认源码可信后运行以下命令。签名使用系统钥匙串中的 Developer ID Application 私钥，需要联网取得 Apple 时间戳。

```sh
MAKO_SIGN=1 ./scripts/build.sh
./scripts/macos_sign.sh verify dist/mako
./mako --version
```

如果有多张有效证书，可用 `MAKO_SIGN_IDENTITY` 指定目标证书指纹。普通开发构建 `./scripts/build.sh` 和 `cargo run` 不使用发行证书，重新构建可能再次触发钥匙串提示。

## 发行

`./scripts/release_local.sh` 强制签名，再执行安装和打包测试。打包前对复制出的二进制检查 Apple 证书链、团队、程序标识、Hardened Runtime、安全时间戳及指定要求。缺失证书或验证失败时停止。归档、独立程序、清单和校验值必须来自同一个签名后的程序。禁止对已发布资产重新签名或覆盖。

可选的手动 GitHub Actions 发布流程需要事先配置受保护的 `MAKO_DEVELOPER_ID_P12_BASE64` 和 `MAKO_DEVELOPER_ID_P12_PASSWORD`。它只在签名步骤创建临时钥匙串。未配置时继续使用本地流程。签名脚本不提交 Apple 公证。

## 验证升级

准备两个已通过上述验证、代码哈希不同的构建。使用带有 pyte 的测试环境运行以下命令，将路径替换为实际文件。

```sh
work/qa-venv/bin/python scripts/acceptance_tui.py \
  --binary /path/to/older/mako --restart-binary /path/to/newer/mako
```

测试通过本地模拟服务和临时凭证验证旧版本写入、更新、新版本冷启动和请求认证。运行期间不要手动批准钥匙串请求。测试完成后仅清理本次测试条目。已有用户的临时签名授权迁移需另行观察。

参考 [Apple 开发者签名说明](https://developer.apple.com/documentation/xcode/creating-distribution-signed-code-for-the-mac/) 和 [跨版本身份要求](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements/)。
