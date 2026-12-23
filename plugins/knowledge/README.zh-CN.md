# Knowledge 插件域

`ant3-knowledge` 已承载外部工作区索引搜索工具。

- 包路径 `plugins/knowledge/ant3-knowledge/`
- Capability 当前名称 `platform.colony_environment.search`
- Worker 通过 Host adapter 提供目录列表、Run 授权和索引查询
- 持久化和索引实现仍归 Platform/Storage

工具装配由 `ant3-worker` 完成，插件本身不读取 SQLite，也不决定 Run 是否启用。
