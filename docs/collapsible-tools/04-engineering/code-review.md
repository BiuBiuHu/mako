# 0.5.0 发布自审

范围：main 48aac2d...4f89ff4d75d60cbe692ea1c7a428ee25fea41684，Code PR #18。主 Agent 自审，无外部评审结论。

- SDK 添加默认实现的 complete_streaming，原 provider 可继续只提供正文；Reasoning 与 Text 分离，思考字段仍保留在 provider extra 供同厂商回放。
- Runtime 将 reasoning_delta 作为进度事件，不伪造用户输入，不改变工具权限、请求格式或会话存储。
- TUI 工具结果按 call_id 回填；折叠仍显示失败、拒绝、退出码，展开限制 40 行并闭合代码围栏；F5 保留全量结果。
- OSC 52 使用 base64 编码回答，F6 切换鼠标捕获；文档明确终端支持限制，未承诺所有终端可自动写入剪贴板。
- 发布前修复：SessionReset 清除 last_answer；暂停通知不替换上一条回答；设置页恢复鼠标捕获时同步清除选择模式。加入单元/实际 PTY 用例。
- 核对 Cargo workspace 与四个包锁版本均为 0.5.0，未升级第三方依赖；安装、协议新增事件与官网说明已更新。

结论：继续候选验证；测试报告必须覆盖实际流式思考/折叠/快捷键/复制以及已有核心行为。真实模型服务与实际终端剪贴板支持存在环境差异，本次 loopback SSE/PTY 验证消息、控制码和鼠标捕获状态，不宣称真实供应商验证通过。

回滚：保留 0.4.1 资产，`mako update --version 0.4.1 --force`；官网可退回 ccb75ac9a3c58cf74eeac7b8fa60958bb9ba7758，不删除用户会话、模型偏好或凭证。
