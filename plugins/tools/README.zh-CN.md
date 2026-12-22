# tools 插件域

官方工具插件位于本目录。每个工具包通过 Plugin API 声明工具规格与执行处理器，Worker 装配本次 Run 的宿主资源，由 Plugin Host 注册、启动并授权。

| 插件 | 当前迁移进度 |
| --- | --- |
| [ant3-browser](ant3-browser/) | Obscura 浏览器运行时、browser 和 web_fetch，负责页面打开、阅读、交互与渲染 |
| [ant3-computer-use](ant3-computer-use/) | 已迁入 CUA 驱动与桌面工具，native 特性按平台启用 |
| [ant3-filesystem](ant3-filesystem/) | 文件读写、编辑、补丁和检索 |
| [ant3-shell](ant3-shell/) | 命令、后台进程、输入输出和取消 |
| [ant3-workspace](ant3-workspace/) | 工作区与文件/JSON交付 |
| [ant3-search](ant3-search/) | web_search、搜索供应商、来源与引用；当前向 Browser 提供 web_fetch 的实现能力 |
| [ant3-documents](ant3-documents/) | 文档提取、渲染与导出 |
| [ant3-media](ant3-media/) | 媒体检查和转码 |
| [ant3-image](ant3-image/) | 图像检查、OCR、生成和编辑 |
| [ant3-analysis](ant3-analysis/) | 数据分析和图表，SQLite 快照经 Storage |
| [ant3-session](ant3-session/) | 执行计划、用户询问与等待 |
| [ant3-automation](ant3-automation/) | 日程及技能管理 |

完整迁移记录及后续插件系统优化见[阶段 6 迁移记录](../../docs/architecture-migration/06-tool-plugins.zh-CN.md)。
