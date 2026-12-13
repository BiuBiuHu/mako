# 技术博客构建

在 gh-pages 根目录执行。需要 Node.js、Chrome、Mako 源码仓库和对应版本标签。

```sh
npm install --prefix tools --ignore-scripts
node tools/diagrams.cjs /path/to/mako v0.8.0
node tools/build-blog.cjs /path/to/mako v0.8.0
```

每篇的标题、案例、图注与源码文件在 stories.md。生成器核对所有 technical-design.md、总架构和交互快修，发现篇目缺漏或引用不存在时中止。首页与文章为静态 HTML，浏览器无需加载构建依赖。

终端图使用已提交的 PNG。如需复现 0.8.0 图像，在隔离测试环境执行对应的 scripts/acceptance_*.py 后运行以下命令，确认截取行号和本地脱敏结果。仅提交确认过的终端节选，勿提交终端原始记录。

```sh
node tools/screens.cjs /path/to/mako/work
```
