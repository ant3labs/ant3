# harnesses 插件域

该目录收纳 Ant³ 官方 Harness 实现和后端适配。`ant3-harness` 提供原生单 Agent Harness，`ant3-acp` 提供 ACP Client 与外部 Agent 会话适配。当前 Worker 使用原生 Harness；ACP 适配器处于开发状态、不可启用。两者自身都不领取任务、不持有 SQLite 连接。
