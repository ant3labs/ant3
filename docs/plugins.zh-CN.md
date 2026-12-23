# 内部工具扩展

`ant3-plugin-api` 提供版本化插件清单、能力说明、异步处理器和调用输出。`ant3-plugin-host` 负责注册、启停、按 Run 授权和调用。Rust 调用者可以独立构造一个 `Capability`，也可以将能力放入插件清单后由 Host 装配。处理器通过闭包接收自己的依赖，调用参数是 JSON，对外返回内容与是否产生变更。注册表拒绝重名，取消信号随调用传递。写入处理器负责区分已完成、已取消和结果未知，保留已经产生的回执。

Worker 按 Run 授权构造目录搜索和导入历史查询能力。内置 Harness 通过 `Tool` 适配器调用同一份能力，并按原有规则记录回执。`ant3-mcp` 属于 `plugins/integrations`，同时承担两个方向的 MCP 集成。MCP Client 连接外部 HTTP 或 stdio MCP Server，把发现到的远端 Tools 映射为 `mcp.<server-id>.<tool-name>` Capability，再交给 Host 授权。MCP Server Bridge 接收已经授权的只读能力，提供会话级 MCP 端点。每个 Bridge 会话有独立的本地端点，会话关闭即撤销访问。对外管理 Ant³ 的 `ant3 mcp serve` 是另一条入口。

新增内部工具时，先在掌握资源和授权的模块实现操作，再用 `Capability::new` 注册工具说明和处理器。调用方决定在哪些任务中挂载，以及是否允许 ACP 会话访问。外部服务调用可以在处理器中实现，服务凭证和任务授权由接入方持有。外部 Agent 接入由 ACP 负责，Preset 负责配置和参数校验。

[Plugin API](../crates/ant3-plugin-api/src/lib.rs) · [Plugin Host](../crates/ant3-plugin-host/src/lib.rs) · [MCP Client](../plugins/integrations/ant3-mcp/src/external.rs) · [MCP Bridge](../plugins/integrations/ant3-mcp/src/mcp.rs) · [Worker 工具装配](../crates/ant3-worker/src/tool_assembly/mod.rs) · [ACP 执行器](acp-executors.zh-CN.md) · [Preset 参数](presets.zh-CN.md#参数-schema默认值与模板)
