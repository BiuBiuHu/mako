# 技术博客构建

在 gh-pages 根目录执行。需要 Node.js、Chrome、Mako 源码仓库和对应版本标签。

```sh
npm install --prefix tools --ignore-scripts
node tools/diagrams.cjs /path/to/mako v0.8.0
node tools/build-blog.cjs /path/to/mako v0.8.0
```

正文在 posts/*.md。catalog.json 维护顺序、分类、配图和图注。每篇第一段为标题，第二段为引言，其余段落支持 Markdown、独占一段的 !pic、!src 文件名 起始行-结束行、!test Rust测试函数名。源码与测试位置均取自指定的 Git 标签，升级标签时重新核对引用行号、图像和正文。生成器核对所有 technical-design.md、总架构和交互快修，发现篇目缺漏或引用不存在时中止。首页与文章为静态 HTML，浏览器无需加载构建依赖。

终端图使用已提交的 PNG。如需复现 0.8.0 图像，在隔离测试环境执行对应的 scripts/acceptance_*.py 后运行以下命令，确认截取行号和本地脱敏结果。仅提交确认过的终端节选，勿提交终端原始记录。

```sh
node tools/screens.cjs /path/to/mako/work
```

五篇 v0.9.0 复盘由 node tools/build-recaps.cjs /path/to/mako <frozen-commit> 生成。保留原有 v0.8.0 文章，完整渲染 docs/articles 正文。

两篇评测复盘由 node tools/build-evaluations.cjs /path/to/mako <frozen-commit> 生成，保留完整原文和历史评测口径，不重建原有 30 篇文章。
