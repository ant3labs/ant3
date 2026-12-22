# Ant³ 官方预制插件

`plugins/` 是官方插件的目标根目录。插件实现按能力类别分组，宿主基础设施和分布式研发线继续位于 `crates/`，插件通过 `ant3-plugin-api` 与 `ant3-plugin-host` 接入。

## 已迁移

- `crates/ant3-plugin-api` 提供版本化插件清单、能力契约和调用输出，包名为 `ant3-plugin-api`
- `crates/ant3-plugin-host` 提供注册、生命周期、按 Run 授权和能力调用，包名为 `ant3-plugin-host`
- `integrations/ant3-mcp` 提供 MCP 入口协议适配器，包名为 `ant3-mcp`

## 目标分类

| 目录 | 目标内容 | 当前状态 |
| --- | --- | --- |
| `orchestrators/` | `ant3-core` 蚁群编排插件 | ant3-core 代码迁入，单设备编排验收通过 |
| `harnesses/` | `ant3-harness`、ACP Harness 适配器 | 阶段 4–5 迁移 |
| `skills/` | 按领域组织的预制 Skill Bundle | 6 个分类 bundle 已迁入，Worker 按 Run 注入 |
| `models/` | ModelBackend 与模型协议适配器 | ant3-models 已迁入 |
| `tools/` | 文件、Shell、浏览器、Computer Use 和平台工具 | 12 个通用工具族已迁入 |
| `memory/` | 本地记忆和外部记忆连接器 | 后续迁移 |
| `knowledge/` | 知识库、索引和证据插件 | 后续迁移 |
| `integrations/` | MCP、外部服务和第三方连接 | MCP 入口已在 `integrations/ant3-mcp` |
| `transports/` | SSH、远程执行和连接适配器 | Link 收窄阶段迁移 |
| `observers/` | Telemetry、审计和事件导出 | `ant3-telemetry` 已迁入，其他观察器后续迁移 |

空分类目录用本说明文件保留。实现迁移到相应阶段时，包名、Cargo 路径和能力索引一起更新。
