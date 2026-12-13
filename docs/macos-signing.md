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

## 正式发布时提交 Apple 公证

普通开发构建、本地预览打包和自动测试均不向 Apple 提交程序。只有确定正式发布的版本和源码后，才执行以下命令。优先使用预先配置的 `MAKO_NOTARY_PROFILE` 钥匙串凭证，或由发布环境提供 `APPLE_ID` 与应用专用密码 `APPLE_PASSWORD`。

```sh
./scripts/release_local.sh --notarize
```

脚本从待发布的独立程序生成只含 `mako` 的 ZIP，提交后等待审核，核对任务编号、压缩包摘要及票据中的代码哈希。失败时中止打包。成功回执保存在 `work/release-版本/notarization-提交号.json`，包含待发程序的 SHA-256。发布前复核回执和最终独立程序的摘要。不要在公证通过后重新构建或签名。正式下载后还应在联网的干净 Mac 上验证浏览器下载、解压和首次运行。

手动触发的 GitHub Release 工作流也会提交公证，另需设置 `MAKO_NOTARY_APPLE_ID` 和 `MAKO_NOTARY_APP_PASSWORD`。回执单独归档，公证失败则不会创建草稿。详见 [Apple 公证工作流说明](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow/)。

新版仓库安装脚本与自更新器在首次运行下载文件前验证 SHA-256、开发团队和程序标识。只有明确指定历史版本且命中 `scripts/legacy-macos.sha256` 的原始文件才能使用旧签名，内置更新器还要求 `--force`。旧版安装入口和已安装的旧版更新器仍按其原有逻辑运行。正式上线时应同步更新官网安装脚本。
