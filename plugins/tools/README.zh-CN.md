# tools 插件域

官方工具插件位于本目录。每个工具包通过 Plugin API 声明工具规格与执行处理器，Worker 装配本次 Run 的宿主资源，由 Plugin Host 注册、启动并授权。

| 插件 | 当前迁移进度 |
| --- | --- |
| [ant3-browser](ant3-browser/) | 已迁入 Obscura 工具、脚本和会话生命周期 |
| [ant3-computer-use](ant3-computer-use/) | 已迁入 CUA 驱动与桌面工具，native 特性按平台启用 |

其余工具族见[阶段 6 迁移记录](../../docs/architecture-migration/06-tool-plugins.zh-CN.md)。
