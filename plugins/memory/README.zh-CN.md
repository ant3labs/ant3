# Memory 插件域

`ant3-memory` 已承载导入 Agent 历史查询工具。

- 包路径 `plugins/memory/ant3-memory/`
- Capability 当前名称 `platform.imported_history.lookup`
- Worker 通过 Host adapter 提供历史存在性判断和按 Run 查询
- 持久化和导入历史实现仍归 Platform/Storage

工具装配由 `ant3-worker` 完成，插件本身不读取 SQLite，也不决定 Run 是否启用。
