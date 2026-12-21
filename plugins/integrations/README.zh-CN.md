# integrations 插件域

该目录是 Ant³ 官方预制集成插件的目标归属。集成插件负责连接外部协议和服务，不拥有 Plugin Host 的注册、授权和生命周期决策。当前 `ant3-mcp` 同时提供 MCP Client 和 MCP Server Bridge。Client 将外部 MCP Server 的 Tools 导入 Host，Bridge 将本次 Run 已授权的只读能力导出给外部 MCP Client。
