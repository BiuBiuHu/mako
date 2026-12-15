# v0.10.0 代码评审
#47 最新分支含 #48 的 GLM 摘要参数修复，由 #49 与版本号更新一起合入主干，保留原始提交。
Token Plan 复用 OpenAI 兼容协议，独立 host、Key 环境变量及原生凭据账号，未改变原按量计费 qwen。
按精确 host 决定官方目录，非 qwen4 移除 thinking_display，GLM-5.4/5.3 摘要不关闭思考。订阅上其他厂商模型的窗口保持未知并支持覆盖。新增请求体测试覆盖六个模型及相似域名，未修改第三方锁定依赖。
已核对官方端点和变量名，参考 https://platform.qianwenai.com/docs/developer-guides/clients-and-developer-tools/qwen-code 。
270 项 Rust 测试、12 组终端验收及两项真实 MCP 集成通过。Developer ID 签名与 Apple 公证 Accepted。
本机没有订阅环境变量或对应已保存凭据。未发起真实 Token Plan 调用，不把模拟服务结果视为账户额度、权限或供应商可用性验证。正式包公开后继续验安装升级与相邻功能。
