# Ant³ 官网

在仓库根目录运行：

```sh
python3 site/build.py
open site/_site/index.html
```

构建需要 Python 3.10+ 和 Git，输出为可直接托管的静态文件。产品说明位于 `content.py`。插件、工具、源码模块和实现状态从仓库内可追踪的文件及插件注册生成。

确定站点公开地址后，用 `python3 site/build.py --base-url <HTTPS站点地址>` 生成带 canonical、社交分享地址与 sitemap 的产物。将 `site/_site/` 部署到对应的静态托管即可。

## 公开站点

官网使用 [GitHub Pages](https://ant3labs.github.io/ant3/)，发布源为 `gh-pages` 分支根目录。部署时用官网地址重新生成静态产物，将产物同步到该分支，保留根目录的 `.nojekyll`，提交并推送。部署结束后检查线上首页与 `sitemap.xml`。
