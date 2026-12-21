# 阶段 2 · Plugin API 与 Plugin Host

状态：**已完成**

本阶段建立插件的长期代码边界。插件契约、宿主运行时和外部协议入口分开管理。已有 `ant3-plugins` 简单能力实现被拆散，调用方直接依赖 API 或 Host。MCP 放入 `plugins/integrations/ant3-mcp`，只承担协议适配。

## 目标目录

```text
crates/
├── ant3-plugin-api/              # 跨边界契约，不持有宿主状态
├── ant3-plugin-host/             # 注册、授权、调用和生命周期
└── ant3-worker/                  # 每次 Run 通过 Host 装配能力

plugins/
├── integrations/
│   └── ant3-mcp/                 # UI / 协议入口插件
├── orchestrators/                # 未来的 ant3-core
├── harnesses/                    # 未来的 ant3-harness 与 ACP 适配
├── models/                       # 未来的 ModelBackend 插件
├── tools/                        # 未来的工具族插件
├── memory/                       # 未来的记忆插件
├── knowledge/                    # 未来的知识插件
├── transports/                   # 未来的连接与传输插件
└── observers/                    # 未来的事件和遥测插件
```

`crates/ant3-plugin-api` 与 `crates/ant3-plugin-host` 是宿主基础设施。它们保留在 `crates/`，不会被当作可选业务插件停用。`plugins/` 只收纳可选的官方实现和协议适配器。

## API 契约

[`ant3-plugin-api`](/Users/neo/ideas/ant3/ant3-architecture-migration/crates/ant3-plugin-api/src/lib.rs) 定义以下对象。

- `PluginManifest` 提供插件 ID、版本、API 版本、类型、能力名称和所需权限
- `PluginKind` 区分工具、Harness、模型、Core、连接器和观测插件
- `Capability` 提供 JSON 参数、取消信号、异步处理器和结果变更标记
- `Spec` 描述能力名称、参数 schema、是否产生变更以及是否允许并行
- `Output` 区分只读结果和产生变更的结果
- `Plugin` 提供能力集合以及同步的启动和停止生命周期钩子
- `StaticPlugin` 用于把宿主已经拥有的能力封装为一个可注册插件

API 不依赖 SQLite、HTTP、Axum、MCP 或具体 Worker。API 不决定某个 Run 能看见哪些能力。

## Host 责任

[`ant3-plugin-host`](/Users/neo/ideas/ant3/ant3-architecture-migration/crates/ant3-plugin-host/src/lib.rs) 提供以下运行时边界。

| 能力 | Host 行为 |
| --- | --- |
| 注册 | 校验插件 ID、版本、API 版本和清单能力集合，拒绝重复插件与重复能力 |
| 启动 | `Registered → Starting → Ready`，失败进入 `Failed` 并保存错误 |
| 授权 | `PluginGrant` 绑定 Run ID、插件 ID、能力名称和权限集合，生成不可扩大的 `AuthorizedRegistry` |
| 调用 | 只允许从授权视图调用，检查 JSON 对象参数、取消信号和只读结果约束 |
| 停止 | `Ready → Stopping → Stopped`，按逆序停止已注册插件 |
| 观测 | `PluginDescriptor` 暴露版本、类型、能力、权限和生命周期状态 |

插件清单声明的权限必须全部出现在本次 `PluginGrant`。调用方不能通过能力参数追加权限，也不能从 `AuthorizedRegistry` 取得未授权能力。

当前 Host 是进程内可信实现。插件代码仍与 daemon 同进程运行，尚未提供进程级沙箱、动态下载、签名校验和 Storage 持久化。它们分别属于后续安全与 Storage 阶段，当前 API 已保留版本和状态字段以支持演进。

## MCP 归属

[`plugins/integrations/ant3-mcp`](/Users/neo/ideas/ant3/ant3-architecture-migration/plugins/integrations/ant3-mcp/src/mcp.rs) 是入口层插件。它接收 Host 生成的 `AuthorizedRegistry`，只导出已选能力，并强制 MCP 会话只接受只读能力。MCP 适配器不注册插件、不解析权限、不改变生命周期状态。协议编解码和传输由官方 Rust SDK `rmcp 3.16.0` 提供，适配器只实现 `ServerHandler` 到 Ant³ 能力的映射。

### MCP 协议支持矩阵

当前适配器基于 `rmcp 3.16.0`。该 SDK 已包含 `2026-07-28` 的正式协议行为，MCP 入口因此支持以下能力。

| 能力 | 当前状态 | 说明 |
| --- | --- | --- |
| `2026-07-28` | 支持 | `server/discover`、按请求 `_meta`、无状态 Streamable HTTP、`resultType`、新错误码和 JSON Schema 规则由 SDK 处理 |
| `2025-11-25`、`2025-06-18`、`2025-03-26`、`2024-11-05` | 兼容 | SDK 保留旧版 `initialize` 生命周期和旧版结果形状，客户端可按协商版本使用 |
| Tools | 支持 | `tools/list`、`tools/call` 映射到已授权的 Ant³ Capability |
| Resources、Prompts、Sampling、Roots、Elicitation、Tasks | 未由 Ant³ 能力提供 | SDK 能处理协议层协商，但本适配器没有声明这些业务能力 |
| HTTP Authorization | 当前仅本机端点 | Bridge 绑定 `127.0.0.1`，外部鉴权由上层 daemon 或 CLI 入口负责 |

因此可以称为“支持 MCP `2026-07-28` 的只读 Tools 适配器”。不能把它描述成已经提供 MCP 全部资源、Prompt、任务和 OAuth 业务能力的完整 MCP Server。

因此依赖方向固定为：

```mermaid
flowchart LR
    UI[ant3-mcp\n入口与协议适配] --> Host[ant3-plugin-host\n注册 授权 调用 生命周期]
    Host --> API[ant3-plugin-api\n契约与能力处理器]
    Worker[ant3-worker\n每次 Run 装配] --> Host
    Worker --> API
    style API fill:#D8F2E6,stroke:#17735F
    style Host fill:#EAF1FA,stroke:#366489
    style UI fill:#FFF3E8,stroke:#B55C2E,stroke-dasharray:6 4
```

## Worker 接入

Worker 当前把目录搜索和导入历史查询封装为 `platform.context` 静态插件。每次 Run 创建 Host，执行注册和启动，再通过 Run ID 申请授权视图。Harness 适配器从授权视图取出能力并转换为 `ant3-core::Tool`。旧的 `ant3-plugins` 兼容门面已删除。

任务板和 direct run 都沿用同一装配机制。当前阶段只迁移两类上下文能力，文件、Shell、浏览器、Computer Use、Board、模型和 Core 工具保留原路径，后续阶段按工具族逐步迁移。

## 本阶段验收口径

- API、Host、MCP 三个包的 Cargo 依赖方向通过边界脚本
- Worker 能通过 Host 注册、启动、授权并装配上下文能力
- 未授权能力和缺少清单权限的插件调用被拒绝
- MCP 适配器只接受只读能力，且使用 `rmcp` 提供的 `ServerHandler`、`StreamableHttpService` 和 stdio transport
- direct run 和任务板路径都保持可构建
- 原生 workspace check、严格 Clippy、quickstart 和独立 daemon 真实请求全部通过

## 后续前置条件

阶段 3 只处理 Storage 数据库边界。Plugin Host 的生命周期状态在阶段 3 才接入持久化，不能在本阶段直接向插件开放 SQLite。阶段 4 再将单 Agent 循环提炼为 `HarnessBackend`，阶段 6 才继续搬迁具体工具实现。
