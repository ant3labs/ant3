# Memory 插件域

`ant3-memory` 承载导入 Agent 历史查询工具、私有记忆策略与 owner 记忆文档规则。

- 包路径 `plugins/memory/ant3-memory/`
- 工具 `history.lookup`；settings 分区 `memory.recall`；actions `memory.recall`、`memory.learn`、`memory.documents.write`；daemon job `memory.learning`
- `src/policy.rs` 负责 scope 匹配、TTL、学习候选校验/证据收集、召回文本与手动文档校验
- Platform 通过注入的 `MemoryStore` 端口访问 `ant3-storage` 的现有记忆表；插件不读取 SQLite

工具装配和 Run 权限仍由 `ant3-worker` 完成，插件激活状态由 Contribution Registry 控制。
