# ant3-snippets

工作坊文本片段插件，也是 Storage Domain Host API 的首个内置试点。

- Manifest 声明工作坊作用域的 `snippets` 数据域：`title`、`body`、`language`、`pinned`，以 `title` 建唯一约束，`pinned`/`language` 建 B-tree 索引。
- 动作：`snippet.create`、`snippet.update`、`snippet.delete`、`snippet.query`、`snippet.import`。所有读写通过 Host 注入的 `ant3_plugin_api::storage::StorageAccess` 完成，插件本身不接触 SQLite。
- `snippet.import` 使用 `StorageAccess::transaction`，任一记录失败时整批回滚。
- 插件停用后动作不可用但数据保留；宿主卸载域时显式选择保留或清理。
