# Ant³ 官方预制插件

插件实现按能力分类；宿主设施在 `crates/`，通过 [`ant3-plugin-api`](../crates/ant3-plugin-api/) 与 [`ant3-plugin-host`](../crates/ant3-plugin-host/) 接入。内置目录及启停约束以各插件的 `plugin.json` 和宿主注册为准。

| 目录 | 职责 |
| --- | --- |
| [orchestrators](orchestrators/) | `ant3-core` 蚁群编排 |
| [harnesses](harnesses/) | 原生 Harness 与开发中的 ACP 适配器 |
| [models](models/) | 模型后端与协议适配 |
| [tools](tools/) | 文件、Shell、浏览器、桌面及其他工具 |
| [skills](skills/) | 按领域组织的预制技能 |
| [memory](memory/) · [knowledge](knowledge/) | 本地记忆、知识库、索引和证据 |
| [integrations](integrations/) | 外部连接及 MCP 协议适配 |
| [observers](observers/) | 遥测与事件导出 |

SSH 在 Server 的 [`link/transport`](../crates/ant3-server/src/link/transport/) 按 feature 装配，不是独立插件目录。开发参见[插件与工具扩展](../docs/plugins.zh-CN.md)；发布验证口径见[运行时验收](../docs/runtime-acceptance.zh-CN.md)。
