# Knowledge 插件域

`ant3-knowledge` 承载外部工作区索引搜索、知识召回/收割与工作坊共享知识投影策略。

- 包路径 `plugins/knowledge/ant3-knowledge/`
- 工具 `knowledge.search`；settings 分区 `knowledge.search`；actions `knowledge.read`、`knowledge.recall`、`knowledge.write`、`knowledge.harvest`、`knowledge.environment_search`、`knowledge.index_scan`；daemon job `knowledge.indexer`
- `src/knowledge.rs`、`search.rs`、`harvest.rs`、`subject.rs` 负责 FTS 分词/排名、冲突/复核投影、收割校验与环境搜索策略
- Platform 通过注入的 `KnowledgeHost` 端口访问 `ant3-storage` 的现有知识表、FTS、目录表与迁移；插件不读取 SQLite

工具装配、目录子进程隔离与 Run 权限由 `ant3-worker` 完成；索引循环生命周期由 ContributionRuntime 的 `knowledge.indexer` daemon job 管理。
