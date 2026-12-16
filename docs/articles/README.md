# 问题复盘文章

这里收录开发 Mako 时遇到的具体问题的复盘文章。和 `docs/<功能>/04-engineering/technical-design.md` 的区别：

- **技术方案**按功能组织，回答“它是怎么设计的”，适合对照代码查阅；
- **复盘文章**按问题组织，按“现象 → 排查 → 根因 → 方案与取舍 → 验证 → 经验”的顺序讲一个故事，适合从头读一遍学习思路。

每篇文章开头都链接了对应的 PR 和技术方案。

| 编号 | 文章 | 问题 | 对应 PR |
|---|---|---|---|
| 01 | [模型 ID 没过时，过时的是模型周围的“元数据”](01-model-context-window.md) | deepseek-flash 滚动别名；上下文预算按模型窗口；图片支持；提示词写模型名 | [#35](https://github.com/BiuBiuHu/mako/pull/35) |
| 02 | [给 Agent 加“缓存命中率”时，发现流式请求从来没拿到过 usage](02-prompt-cache-hit-rate.md) | 提示词缓存命中率；`stream_options.include_usage` 缺失 | [#36](https://github.com/BiuBiuHu/mako/pull/36) |
| 03 | [滚轮为什么会“滑出历史记录”](03-mouse-wheel-scroll.md) | F6 选择模式下滚轮变成 ↑/↓；DECSET 1007 | [#37](https://github.com/BiuBiuHu/mako/pull/37) |
| 04 | [给编码 Agent 加联网：难的不是发 HTTP 请求](04-web-search.md) | `web_search` / `web_fetch` 的权限、SSRF、上下文成本 | [#38](https://github.com/BiuBiuHu/mako/pull/38) |
| 05 | [“模型响应超过 16 MiB”](05-model-output-limits.md) | 字节上限量错了对象；压缩摘要被思考耗尽输出上限 | [#39](https://github.com/BiuBiuHu/mako/pull/39) |
| 06 | [跑 Terminal-Bench 才发现：Mako 根本跑不了超过两分钟的任务](06-terminal-bench-long-commands.md) | `run_command` 正常返回也杀整个进程组；超时上限 120 秒；绝对路径被拒 | [#52](https://github.com/BiuBiuHu/mako/pull/52) |
| 07 | [Terminal-Bench 全量评测报告：68 道有效题通过 54 道，失败都去哪了](07-terminal-bench-full-run.md) | 全量评测结果、14 道失败逐题归因、评测环境踩坑（端口、磁盘、限流、代理、额度） | [#52](https://github.com/BiuBiuHu/mako/pull/52) |

> 01–05 写于 2026-12-14。相关修复和功能收录于 Mako v0.9.0。06、07 写于 2026-12-16，来自第一次 Terminal-Bench 2.0 评测。
