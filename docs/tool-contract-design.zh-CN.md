# Ant³ 工具调用契约与低门槛 Agent 设计

阶段 0 至 10 的工具契约改造已实施。阶段 10 完成内核与客户端协议收尾，iOS 整包构建和设备验收待补。

范围：`ant3-plugin-api`、`ant3-plugin-host`、`ant3-worker`、`ant3-harness`、`ant3-core`、通用工具插件、`ant3-models`、`ant3-server`、`ant3-cli` 以及相邻 `ant3-app` 的工具目录消费和活动展示，涉及持久状态时经 `ant3-platform` 调用 `ant3-storage`。

关联背景：2026-12-23 的真实手机任务记录中出现了 `source_not_observed`、`invalid_board_note` 和 `invalid_workspace_path`。这些错误没有让任务整体失败，但它们把工具协议、运行时状态和模型推理混在了同一次参数构造中，导致不同能力的模型需要自行记忆过多内部规则。

## 0. 先对齐包和目录

本文中的“Runtime”不是一个 crate。当前实现由以下几个包共同组成。

| 包 | 目录 | 当前职责 | 是否负责按 Run 组装工具 |
| --- | --- | --- | --- |
| `ant3-plugin-api` | `crates/ant3-plugin-api/` | 定义 `Plugin`、`Capability`、`ToolSpec`、`Tool`、`ToolOutput`、`Error`、取消信号和共享接口 | 否 |
| `ant3-plugin-host` | `crates/ant3-plugin-host/` | 管理插件注册、启动、停止、Capability Registry、按 Run 授权、撤销和调用 | 否。它执行通用 Host 机制，不选择业务工具 |
| `ant3-worker` | `crates/ant3-worker/` | 绑定 Run、读取 Preset 权限、选择插件、创建本地工具、建立 Host 适配器并把工具交给 Harness | **是，当前的组装 owner** |
| `ant3-harness` | `plugins/harnesses/ant3-harness/` | 执行模型循环、保存工具调用和回执、处理错误、暂停、恢复和 Session | 否。它消费 Worker 组装好的工具集合 |
| `ant3-core` | `plugins/orchestrators/ant3-core/` | 定义 Board、协作、Trace、Note、Delivery 等 Core 工具及其 `CoreHost` 命令 | 否。它提供工具插件和宿主命令映射 |
| 通用工具插件 | `plugins/tools/*/` | 实现 Browser、Search、Shell、Filesystem、Workspace、Documents 等工具及其 Schema | 否。它们由 Worker 实例化 |
| `ant3-platform` | `crates/ant3-platform/` | 执行业务编排、权限计算、任务板、工作区、记忆、设置和 Storage Facade | 否。它提供工具调用所需的业务操作 |
| `ant3-storage` | `crates/ant3-storage/` | 负责 SQLite Repository、事务、事件、版本和持久化数据 | 否 |
| `ant3-server` | `crates/ant3-server/` | 提供 HTTP API、Daemon、Gateway、Link 和设备传输 | 否 |

### 0.1 当前工具组装链

现在的实际调用链如下。

```text
ant3-worker/src/runner.rs
  ├─ 读取当前 Run、Preset、权限和工作区上下文
  └─ tool_assembly::RunToolAssembly::register
       ├─ grants.rs：RunToolPolicy、Capability 授权与调用守卫
       ├─ factories.rs：构造 Core、Session、Automation、Workspace、
       │                Knowledge、Memory、Filesystem、Shell 和交互插件
       ├─ context.rs：Native 上下文工具与 ACP 的 MCP Bridge
       ├─ local.rs：Filesystem、Shell、远程临时工作区组装
       ├─ interaction.rs：Search 与交互插件组装、帧和审批描述
       ├─ hosts.rs：工具访问宿主业务的适配器
       └─ 将获准工具注册进 Harness Registry，返回 ToolSet
            └─ ant3-harness/src/engine.rs 执行模型与工具循环
```

### 0.2 直接回答“究竟是谁组装工具”

**当前是 `ant3-worker` 组装工具。**

- `ant3-plugin-api` 是契约包，不能决定当前 Run 需要哪些工具。
- `ant3-plugin-host` 是通用插件宿主，负责“如何注册、启动、授权和调用一个已经选定的插件”，不能决定业务上应该装哪些工具。
- `ant3-worker` 负责“本次 Run 允许什么、需要什么、装哪些工具”，这是当前的选择和组装边界。
- `ant3-harness` 负责“拿到工具后如何驱动模型循环”，不负责重新选择工具。
- `ant3-server` 负责入口协议和远程传输，不参与 Worker 的 Run 工具目录组装。

### 0.3 Worker 工具组装目录

阶段 2 将 Worker 的工具装配收拢到一个内部模块，沿用现有 crate 边界。

```text
crates/ant3-worker/src/tool_assembly/
├── mod.rs          # RunToolAssembly、装配入口和最终 ToolSet
├── factories.rs    # PluginDirectory 和插件工厂注册
├── grants.rs       # RunToolPolicy、Capability 授权、调用守卫
├── context.rs      # Knowledge、Memory 的选择与 ACP MCP 导出
├── local.rs        # Shell、Filesystem、远程临时工作区装配
├── interaction.rs  # Search、Browser、Documents、Media、Image、Analysis 装配
└── hosts.rs        # ToolHost、BrowserHost、WorkspaceHost、KnowledgeHost、HistoryHost
```

这是一项 Worker 内部整理，不代表把组装职责搬进 `ant3-plugin-host`。目标边界保持为：

```text
ant3-plugin-api   定义能被组装和调用的东西
ant3-plugin-host  提供通用注册、生命周期、授权和调用机制
ant3-worker       决定本次 Run 组装什么
ant3-harness      执行已组装的工具集合
```

## 0.4 设计阶段与源码目录的对应关系

早期的阶段表只覆盖契约、Runtime、引用、错误、模型和客户端七个方面，遗漏了工具 owner 收拢、Platform 目录投影、Storage 事件、MCP/ACP、Preset、Prompt、Skill 和 App 活动展示。本轮以第 7 节的 0 到 10 阶段为唯一执行计划，0.5 节记录每个阶段需要扫描的完整源码面。

## 0.5 全量工具相关面盘点

本轮按工具名称、`ToolSpec`、`Capability`、MCP `tools/list`、权限白名单、Preset 配置、`required_tools`、工具事件和工具活动展示进行源码扫描。结果按责任分成九类。出现工具名称的文件都需要纳入改名和协议迁移检查，文件中只是读取回执或展示名称的部分不承担工具实现职责。第三方 `plugins/tools/ant3-browser/vendor/` 只作为依赖源码保留，不纳入 Ant³ 工具 owner。

### 0.5.1 具体工具实现

| 位置 | 当前内容 | 处理归属 |
| --- | --- | --- |
| `plugins/tools/ant3-filesystem/` | `read`、`write`、`edit`、`apply_patch`、`find`、`grep` | 保留在 `plugins/tools`，工具名改为 `file.*` |
| `plugins/tools/ant3-shell/` | `bash`、`exec_command`、`write_stdin` | 保留在 `plugins/tools`，工具名改为 `shell.*` |
| `plugins/tools/ant3-workspace/` | 工作区文件、Artifact 和临时工作区发布 | 保留在 `plugins/tools`，拆分文件和 Artifact 语义 |
| `plugins/tools/ant3-browser/` | 有状态浏览器 | 保留在 `plugins/tools`，保留一个浏览器会话入口 |
| `plugins/tools/ant3-search/` | `web_search`、`web_fetch`、来源目录和来源登记 | 保留在 `plugins/tools`，来源登记改为 Runtime 自动动作 |
| `plugins/tools/ant3-documents/` | 文档读取、预览和导出 | 保留在 `plugins/tools`，改为 `document.*` |
| `plugins/tools/ant3-media/` | 媒体检查和导出 | 保留在 `plugins/tools`，改为 `media.*` |
| `plugins/tools/ant3-image/` | 图片检查和创建 | 保留在 `plugins/tools`，改为 `image.*` |
| `plugins/tools/ant3-analysis/` | 数据分析 | 保留在 `plugins/tools`，改为 `data.analyze` |
| `plugins/tools/ant3-automation/` | 日程和技能管理 | 保留在 `plugins/tools`，改为 `schedule.*` 和 `skill.*` |
| `plugins/tools/ant3-session/` | 计划、追问和等待 | 保留在 `plugins/tools`，改为 `session.*` |
| `plugins/tools/ant3-computer-use/` | macOS 窗口和输入控制 | 保留在 `plugins/tools`，暂不拆分动作入口 |
| `plugins/orchestrators/ant3-core/src/tools/` | Board、Trace、Note、Swarm、Delivery、Audit、Messaging | 保留在 `plugins/orchestrators/ant3-core`，改为 `core.*` |
| `crates/ant3-worker/src/tool_assembly/context.rs`、`hosts.rs` | Worker 上下文装配和 Host adapter | Capability 已分别收拢到 `plugins/knowledge/ant3-knowledge` 与 `plugins/memory/ant3-memory` |

`plugins/knowledge/ant3-knowledge` 与 `plugins/memory/ant3-memory` 已加入 workspace。两者只依赖 `ant3-plugin-api`，通过 Worker 提供的 Host adapter 访问 Platform/Storage。

Core 工具之外，以下 Core 文件也会影响工具语义、目录筛选和任务调度。

```text
plugins/orchestrators/ant3-core/src/lib.rs
plugins/orchestrators/ant3-core/src/notes.rs
plugins/orchestrators/ant3-core/src/traces.rs
plugins/orchestrators/ant3-core/src/messaging.rs
plugins/orchestrators/ant3-core/src/protocol/
plugins/orchestrators/ant3-core/src/scheduling/
plugins/orchestrators/ant3-core/src/workshop/
plugins/orchestrators/ant3-core/src/prompts.rs
plugins/orchestrators/ant3-core/src/roles.rs
plugins/orchestrators/ant3-core/src/research.rs
```

这些目录不一定声明新的 ToolSpec，但会决定 Core 能力包、角色过滤、任务拆分、审查和交付的状态语义。

### 0.5.2 Harness、模型和协议适配

| 位置 | 工具相关职责 | 处理归属 |
| --- | --- | --- |
| `plugins/harnesses/ant3-harness/src/engine.rs` | 固定的 `tool_load`、`skill_load`，模型与工具循环，工具错误投影 | 保留在 Harness，属于执行控制面 |
| `plugins/harnesses/ant3-harness/src/registry.rs` | 已授权工具 Registry | 保留在 Harness，消费 Worker 组装结果 |
| `plugins/harnesses/ant3-harness/src/{context.rs,session.rs,prompts.rs,skills.rs,policy.rs,trace.rs,lib.rs}` | 工具上下文、Session、Prompt、Skill、策略和事件 | 保留在 Harness，统一核对工具名称和回执 |
| `plugins/harnesses/ant3-acp/src/` | 外部 Harness 的 ACP 工具协商和调用映射 | 保留在 Harness 插件，不能混入业务工具实现 |
| `plugins/models/ant3-models/src/` | OpenAI Responses、OpenAI Compatible、Anthropic 的 ToolSpec 编码和工具回执解码 | 保留在模型插件，不能复制另一套工具实现 |
| `plugins/integrations/ant3-mcp/src/` | 外部 MCP `tools/list`、`tools/call` 和远程工具 Capability 包装 | 保留在 `plugins/integrations/ant3-mcp` |
| `plugins/observers/ant3-telemetry/src/` | 工具事件订阅、脱敏和导出 | 保留在 Observer 插件 |
| `crates/ant3-cli/src/mcp.rs` | 面向操作者的管理 MCP 工具目录和 JSON-RPC stdio 适配 | CLI 入口保留，协议公共部分与 `ant3-mcp` 对齐 |

`crates/ant3-cli/src/mcp.rs` 中的管理工具和 Agent Run 工具属于两套目录。它们不能因为都使用 MCP 就合并成同一份能力清单。

Harness 目录中还需要同步检查 `plugins/harnesses/ant3-harness/src/{driver.rs,work.rs,prompt.rs,transport.rs,trace.rs,policy.rs,limits.rs}`。这些文件分别影响后端入口、工作项、Prompt 投影、传输、事件、策略和资源限制。

### 0.5.3 Worker 组装、远程执行和 Host adapter

以下文件不负责声明一组独立业务工具，但会决定工具如何出现、哪些参数被添加、哪些能力可以被远程调用。

```text
crates/ant3-worker/src/runner.rs
crates/ant3-worker/src/tool_assembly/mod.rs
crates/ant3-worker/src/tool_assembly/factories.rs
crates/ant3-worker/src/tool_assembly/grants.rs
crates/ant3-worker/src/tool_assembly/context.rs
crates/ant3-worker/src/tool_assembly/local.rs
crates/ant3-worker/src/tool_assembly/interaction.rs
crates/ant3-worker/src/tool_assembly/hosts.rs
crates/ant3-worker/src/workspaces/mod.rs
crates/ant3-worker/src/harness.rs
crates/ant3-worker/src/remote.rs
crates/ant3-worker/src/acp_host.rs
crates/ant3-worker/src/host.rs
crates/ant3-worker/src/observations.rs
crates/ant3-worker/src/learning.rs
crates/ant3-worker/src/prompts.rs
crates/ant3-worker/src/self_check.rs
```

这些文件的处理方式如下。

- `runner.rs` 调用 `tool_assembly::RunToolAssembly::register` 构建 Native Run 的工具与技能目录。
- `tool_assembly/hosts.rs` 提供工具 Host adapter。`host.rs` 和 `workspaces/` 提供 Worker 的宿主契约和工作区操作。
- `remote.rs` 负责远程 Assignment 的 ToolSpec、`required_tools` 和临时工作区工具，属于 Worker 运行协议。
- `acp_host.rs` 将 `tool_assembly/context.rs` 的 ContextHost 注入 ACP Harness，后者在会话初始化时获得授权的 MCP Bridge。
- `learning.rs`、`observations.rs`、`self_check.rs` 读取工具名或临时组装工具，改名时需要同步更新，但它们不应成为新的工具 owner。
- `prompts.rs` 是工具使用说明的重要来源，不能在改名时遗漏。

`ant3-server/src/api/worker.rs` 和 `ant3-platform/src/worker_runtime.rs` 负责远程工具授权和执行。前者处理 `Operation::Board`、`ToolPermit`、`ToolReceipt`、`PublishFile`，后者创建 `AuthorizedRegistry`。这两处属于调用通道和 Host，不迁入 `plugins/tools`。

远程和客户端入口还需要检查以下文件。

```text
crates/ant3-server/src/api/handlers.rs
crates/ant3-server/src/api/worker.rs
crates/ant3-server/src/api/workshop/capabilities.rs
crates/ant3-server/src/api/workshop/checkpoints.rs
crates/ant3-server/src/api/workshop/dispatch.rs
crates/ant3-server/src/api/workshop/participation.rs
crates/ant3-server/src/api/workshop/sync.rs
crates/ant3-cli/src/mcp.rs
crates/ant3-cli/src/client.rs
crates/ant3-cli/src/commands.rs
crates/ant3-cli/src/debug.rs
crates/ant3-cli/src/main.rs
crates/ant3-cli/src/task_output.rs
crates/ant3-cli/examples/composed-preset.json
```

Server 文件负责把工具目录和远程调用映射到稳定 HTTP/Workshop 契约，CLI 文件负责 Operator MCP、能力查询、命令行输出和示例 Preset。

### 0.5.4 Platform 的工具目录、业务 Host 和权限

```text
crates/ant3-platform/src/core_host.rs
crates/ant3-platform/src/worker_host.rs
crates/ant3-platform/src/worker_runtime.rs
crates/ant3-platform/src/colony_environment.rs
crates/ant3-platform/src/imported_history.rs
crates/ant3-platform/src/sources.rs
crates/ant3-platform/src/limits.rs
crates/ant3-platform/src/settings/
crates/ant3-platform/src/workspaces/
plugins/tools/ant3-workspace/src/package.rs
crates/ant3-platform/src/collaboration/chat_execution.rs
crates/ant3-platform/src/collaboration/messaging/mod.rs
crates/ant3-platform/src/colony_knowledge/harvest.rs
crates/ant3-platform/src/colony_knowledge/subject.rs
crates/ant3-platform/src/control/organization.rs
crates/ant3-platform/src/control/presets/mod.rs
crates/ant3-platform/src/control/presets/config.rs
crates/ant3-platform/src/control/presets/types.rs
crates/ant3-platform/src/scheduling/audit.rs
crates/ant3-platform/src/scheduling/leases.rs
crates/ant3-platform/src/scheduling/routing.rs
crates/ant3-platform/src/scheduling/selfselect.rs
crates/ant3-platform/src/scheduling/board/conversation.rs
crates/ant3-platform/src/scheduling/board/demand.rs
crates/ant3-platform/src/scheduling/board/handoff.rs
crates/ant3-platform/src/scheduling/board/management.rs
crates/ant3-platform/src/scheduling/board/mod.rs
crates/ant3-platform/src/scheduling/board/workshop.rs
```

这些文件分别承担以下职责。

- `core_host.rs` 把 Core Tool 转成 Platform Store 命令，继续留在 Platform。
- `worker_host.rs` 把 Store 实现为 Worker Host、Workspace Host 和 Session Store，继续留在 Platform。
- `worker_runtime.rs` 只负责创建远程工具授权 Registry，继续留在 Platform。
- `plugins/tools/ant3-workspace/src/package.rs` 生成 Workspace 组织能力包及其摘要。Platform 的 `control/organization.rs` 调用该定义并处理注册与权限判断。
- `scheduling/routing.rs`、`presets/`、`scheduling/board/`、`scheduling/leases.rs` 和 `scheduling/selfselect.rs` 保存能力白名单、`required_tools` 校验、设备选择、租约和远程工具约束。改名时必须同步更新。
- `collaboration/chat_execution.rs` 将工具事件投影成 UI 活动，继续留在 Platform，但只能消费标准化事件。
- `colony_knowledge/` 读取网页工具回执并收割知识，后续改为消费 `source_ref`，不再依赖模型手写 URL 或 digest。
- Messaging 和 Workspace 的组织包描述分别归 Core 与 Workspace 插件，Platform 负责注册和业务 Host。

### 0.5.5 Plugin API、Plugin Host 和连接器

```text
crates/ant3-plugin-api/src/tool.rs
crates/ant3-plugin-api/src/lib.rs
crates/ant3-plugin-api/src/model.rs
crates/ant3-plugin-api/src/orchestrator.rs
crates/ant3-plugin-api/src/execution.rs
crates/ant3-plugin-api/src/permissions.rs
crates/ant3-plugin-host/src/lib.rs
crates/ant3-plugin-host/src/transport.rs
crates/ant3-server/src/link/transport/ssh/tunnel.rs
```

`ant3-plugin-api` 定义 `ToolSpec`、`Capability`、`Tool`、`ToolOutput`、Context 和通用错误。`ant3-plugin-host` 负责 Plugin 注册、生命周期、授权和撤销。这两者不实现业务工具。

`crates/ant3-server/src/link/transport/ssh/tunnel.rs` 使用 `PluginKind::Connector` 和 `TransportProvider`，它实现 SSH 隧道和 Relay，属于 Server 的 Link/Transport，不属于模型工具，也不迁到 `plugins/tools`。

### 0.5.6 Storage、事件和工具历史

工具名称会落到持久化查询、索引和事件中，以下位置必须纳入迁移清单。

```text
crates/ant3-storage/migrations/sqlite/board.sql
crates/ant3-storage/migrations/sqlite/tool_executions.sql
crates/ant3-storage/src/repositories/board.rs
crates/ant3-storage/src/repositories/board_transfer.rs
crates/ant3-storage/src/repositories/board_view.rs
crates/ant3-storage/src/repositories/board_workshop.rs
crates/ant3-storage/src/repositories/chat.rs
crates/ant3-storage/src/repositories/demand.rs
crates/ant3-storage/src/repositories/events.rs
crates/ant3-storage/src/repositories/interaction.rs
crates/ant3-storage/src/repositories/leases.rs
crates/ant3-storage/src/repositories/messages.rs
crates/ant3-storage/src/repositories/runs/claims.rs
crates/ant3-storage/src/repositories/selfselect.rs
crates/ant3-storage/src/repositories/splits.rs
crates/ant3-storage/src/repositories/snapshot.rs
crates/ant3-storage/src/repositories/telemetry_export.rs
crates/ant3-storage/src/repositories/web_pages.rs
```

这里包含 `execution.tool_started`、`execution.tool_completed`、工具失败摘要、远程 Tool Receipt、`required_tools`、网页回读缓存、研究需求和聊天活动投影。改名时需要制定事件名称、历史查询和旧 Session 的迁移策略。

### 0.5.7 文档、Prompt、Skill 和配置

工具描述还存在于以下文档和资源中。

```text
docs/tool-contract-design.zh-CN.md
docs/plugin-architecture.zh-CN.md
docs/plugins.zh-CN.md
docs/presets.zh-CN.md
docs/runtime-guide.zh-CN.md
docs/runtime.md
docs/task-board.zh-CN.md
docs/traces.zh-CN.md
docs/workspace.zh-CN.md
docs/workspaces.zh-CN.md
docs/messaging.zh-CN.md
docs/computer-use.zh-CN.md
docs/capabilities.zh-CN.md
docs/architecture-migration/02-plugin-api-host.zh-CN.md
docs/architecture-migration/06-tool-plugins.zh-CN.md
docs/architecture-migration/07-model-backend.zh-CN.md
docs/architecture-migration/08-core-orchestrator.zh-CN.md
docs/architecture-migration/09-core-activation.zh-CN.md
docs/architecture-migration/14-runtime-acceptance-matrix.zh-CN.md
docs/architecture-migration/14-server-worker-boundary.zh-CN.md
plugins/skills/ant3-automation/
plugins/skills/ant3-collaboration/
plugins/skills/ant3-development/
plugins/skills/ant3-documents/
plugins/skills/ant3-research/
plugins/skills/ant3-visual/
crates/ant3-cli/examples/composed-preset.json
```

Prompt 和 Skill 里的工具名属于模型可见契约。改名后需要更新 manifest、指南、示例 Preset、Worker Prompt、Harness Prompt 和文档索引。

### 0.5.8 当前明确的 owner 结论

| 内容 | 最终 owner | 说明 |
| --- | --- | --- |
| 具体模型工具 | `plugins/tools/*` 或 `plugins/orchestrators/ant3-core` | 提供 ToolSpec 和执行入口 |
| 知识搜索工具 | `plugins/knowledge/ant3-knowledge` | 已实现，由 Worker 提供 Host adapter |
| 历史查询工具 | `plugins/memory/ant3-memory` | 已实现，由 Worker 提供 Host adapter |
| 工具契约 | `crates/ant3-plugin-api` | 只放通用类型和协议，不放业务实现 |
| 工具生命周期与授权 | `crates/ant3-plugin-host` | 不选择业务工具 |
| 按 Run 组装工具 | `crates/ant3-worker` | 集中在 `src/tool_assembly/` |
| Core 业务执行 | `crates/ant3-platform/src/core_host.rs` | 将工具命令映射到 Store |
| 持久化和工具事件 | `crates/ant3-storage` | 事件、回执、required_tools 和查询 |
| HTTP、Daemon、Gateway、Link、SSH | `crates/ant3-server` | 处理入口、远程执行和设备传输 |
| Operator MCP 入口 | `crates/ant3-cli` 加 `plugins/integrations/ant3-mcp` | CLI 保留入口，协议能力统一到 MCP 集成层 |
| 模型工具编码 | `plugins/models/ant3-models` | 只做 Provider 协议映射 |
| 工具执行循环 | `plugins/harnesses/ant3-harness` | 消费 Worker 组装的工具集合 |


### 0.5.9 macOS、iOS 和生成文档中的工具引用

App 仓库没有定义 Worker 的 ToolSpec，也不负责组装工具。它保存工具活动展示、工具选择和审批提示，必须在工具改名阶段同步更新。

```text
../ant3-app/apps/macos-rust/src/chat.rs
../ant3-app/apps/macos-rust/src/view/channel/reply.rs
../ant3-app/apps/ios/Ant3/Runtime/Activity.swift
../ant3-app/apps/ios/Ant3/Runtime/AntAPI.swift
../ant3-app/apps/ios/Ant3/Settings/ColonyPresets.swift
../ant3-app/apps/ios/Ant3/Workshop/TimelineView.swift
../ant3-app/docs/client-function-acceptance.zh-CN.md
../ant3-app/docs/ant3-体验报告-2026-12-16.md
```

当前已发现的 App 依赖包括：

- macOS 和 iOS 根据 `execution.tool_started`、`execution.tool_completed` 和 `run.question` 生成活动行、审批行和 URL 展示。
- macOS 过滤 `platform.board.claim`、`platform.board.read`，并把 `web_fetch` 作为网页读取活动展示。
- iOS 的 Preset 编辑器读取 Server 返回的 `toolOptions`、`preset.tools` 和 `tool_groups`。
- iOS 的默认任务说明仍引用 `platform.workspace.publish`。
- 两个客户端都把 `web_fetch · URL` 作为审批提示的显示格式。
- App 验收文档记录了 `invalid_board_note`、`source_not_observed` 和工具边界回归，改名后需要保留这些历史证据的解释能力。

以下生成或校验文件也属于工具目录变更的影响面。

```text
docs/capabilities.zh-CN.md
docs/implementation-status.json
docs/prompt-catalog.zh-CN.md
docs/images/plugin-architecture.zh-CN.svg
Cargo.toml
Cargo.lock
.github/scripts/render-progress.py
.github/scripts/check-boundaries.py
.github/workflows/check.yml
```

这些文件的职责是生成能力清单、检查包边界或校验交付状态。它们不实现工具，但工具包、目录和名称变化时必须重新生成或检查。

## 0.6 收拢、改名和新增方案

### 全量改名政策

本轮改名采用直接切换策略。运行时不接受可改名工具的旧名称输入，代码中不注册旧名别名，不同时暴露可改名工具的旧名和目标名，不维护旧事件写入分支。`tool_load`、`skill_load`、`browser`、`computer_use` 是固定入口，继续使用原名称。其他旧名称只出现在阶段 0 基线和历史证据中，便于确认扫描覆盖范围。

### 默认渐进加载

首轮目录采用通用执行和只读检索能力。参考 [Pi Agent 的默认及只读工具定义](https://github.com/badlogic/pi-mono/blob/main/packages/coding-agent/src/core/tools/index.ts)，读取、写入、编辑和命令执行可以组合完成大量开放式任务。Ant³ 的 Shell 可能需要单独审批，因此同时提供无需 Shell 的文件定位和内容检索能力。

```mermaid
flowchart TD
    A["AI 模型"] --> B["默认业务工具"]
    A --> C["运行时控制工具"]

    B --> B1["file.read"]
    B --> B2["file.write"]
    B --> B3["file.edit"]
    B --> B4["shell.run"]
    B --> B5["file.find"]
    B --> B6["file.grep"]

    C --> C1["tool_load"]
    C --> C2["skill_load"]
    C --> C3["session.ask_user"]
    C --> C4["session.wait"]

    C1 --> D["按需加载单个工具"]
    C2 --> E["按需加载专业能力"]

    E --> E1["Web 检索与浏览"]
    E --> E2["文档与数据分析"]
    E --> E3["图像与媒体"]
    E --> E4["任务协作"]
    E --> E5["记忆与知识"]
```

| 首轮业务工具 | 基础能力 |
| --- | --- |
| `file.read` | 读取授权工作区内的文本、文档、归档成员或图片 |
| `file.write` | 创建与写入文件 |
| `file.edit` | 精确、原子地编辑已有文件 |
| `shell.run` | 执行命令和调用系统程序 |
| `file.find` | 定位文件和目录 |
| `file.grep` | 查找文件内容 |

`workspace.file.list` 与 `workspace.file.read` 移入按需目录，保留各自的完整工具契约。`web.search`、`web.read`、`browser` 全部按需加载。`deep_research` 的 `initial_tools` 同时声明三个 Web 工具及 `source.catalog`，根据当前 Run 权限加载全部可用选项，模型根据目标网站、源内容、可用性与交互需要选择。对明确的单个工具需求，可以直接使用 `tool_load`。`browser_operation` 继续提供专门的页面交互工作流程。工具排序优先展示通用执行和检索入口，其余工具沿用注册顺序，无额外的 Web 路径优先级。

| Crate / 文件 | 职责 |
| --- | --- |
| `crates/ant3-worker/src/tool_assembly/mod.rs` | 组装完整的 Run 授权目录，选择六个常用入口工具的授权交集，审查工具直接提供 |
| `crates/ant3-worker/src/runner.rs` | 加入显式要求的工具，恢复当前 Run 的成功加载回执，注册 `progressive-tools`，在 `execution.profile.initial_tools` 记录业务入口名单 |
| `plugins/harnesses/ant3-harness/src/engine.rs` | 初始 schema 投影、`tool_load` 精确名称枚举与目录、`skill_load` 工作流及资源入口加载、下一轮 schema 放行和错误回执，以及新增定义后直接结束时的一次模型复核 |
| `plugins/harnesses/ant3-harness/src/prompts.rs` | 说明何时直接调用、加载单个工具或加载相关技能，避免额外的强制加载步骤 |
| `plugins/models/ant3-models/src/wire.rs`、`openai_responses/request.rs`、`openai_compatible/request.rs`、`anthropic/request.rs` | 普通点分段工具名使用简短的协议函数标识（例如 `ant3-workspace-file-write`），并在描述中提供 canonical 名称，模型可将加载回执中的名称对应到实际函数定义 |
| `plugins/tools/ant3-filesystem/src/search.rs` | 补足文件查找的最小参数示例与错误修正提示 |
| `plugins/tools/ant3-filesystem/src/text.rs`、`crates/ant3-worker/src/tool_assembly/hosts.rs` | 明确共享工作区既有文件修改时 `expected_digest` 的要求，在冲突回执中提示重新读取及核对版本 |
| `plugins/skills/*/assets/manifest.json` | 已声明的 `initial_tools`、`related_tools` 和参考资源作为技能渐进加载依据 |
| `plugins/skills/ant3-research/assets/manifest.json`、`skills/deep_research.md` | 同时提供授权的搜索、直接读取和浏览器能力，说明模型自主选择路径的工作流程 |

新 Run 使用少量常用工具作为起点，普通工作目标只需约十个首轮函数定义（包含两个加载入口及两个会话控制入口）。专用工具继续存在于 `tool_load` 的授权枚举，模型可直接选取名称，一次加载最多八个。未知名称、参数错误返回可执行的修正提示。同一 Run 的暂停或提问恢复保留已加载定义，新 Run 的工具入口重新收敛。完整权限、审批及具体业务执行继续由原有 Run 级工具实现处理。

#### 通用工具首轮目录及 Web 选择验收

使用隔离 Server 和真实 Arche 模型请求核验 `gpt-6-luna`（Responses）和 `qwen3.6-flash`（Chat Completions）。开启协作时，两种模型的首轮为六个通用业务工具与四个控制入口，授权名称枚举共有 46 个。关闭协作时首轮仍为 10 个，授权枚举为 36 个。禁用工作区写入、Shell 和外部设备交互时，首轮仅有 `file.read`、`file.find`、`file.grep` 与四个控制入口，共 7 个，授权枚举为 33 个。

| 验收场景 | `gpt-6-luna` Run | `qwen3.6-flash` Run |
| --- | --- | --- |
| 通用工具组合定位、修改文件并创建报告，实际核验内容 | `04ba190e45a74e2aa7f79aa5c7464e96` | `5def7aff25a1433284ef593023767bf0` |
| 加载 `deep_research` 后自主选择直接读取静态网页 | `e02ecfbe2b77443a9b56015c8a47f46e` | `f3a38d9f3a04499f9a95f46edacc9b6b` |
| 加载同一技能并通过浏览器确认实际渲染页面 | `b516982576d0427cb973e7dfe833daf4` | `3c6e6828c512410cb68d47299c0ec41c` |
| 搜索 IANA 原文、选择读取路径并交付 | `0059cd372171489e9fea37728bcc6593` | `71886b54283940fc9421b88e8550bae4` |
| 单个工具需求直接通过 `tool_load` 加载 `web.read` | `e63fcd7cb400401cbcb7e4d05026b5ee` | `53b63f31062c4671a628e0d50a31f978` |
| 权限受限时加载研究技能，确认只加载许可的 Web 路径 | `4bd4c971ac264683b5bd6b55254b61af` | `9ce44440a8cf4dffb4341a29d1a6b965` |
| 故意省略修改版本后按冲突回执修正并实际写入 | 由正常编辑场景核验版本参数 | `0cb966434a904a7fb7ae8cbad516dbc3` |

实际模型请求显示，普通任务首轮没有 Web 工具，加载 `deep_research` 后下一轮同时包含 `web.search`、`web.read`、`browser`、`source.catalog`，以及 `skill.research.read`（共 15 个函数定义）。明确只读取网页时，两款模型都只加载 `web.read`，下一轮为 11 个函数定义。限制外部设备交互时，研究技能仍可加载授权的公共网页读取和搜索，`browser` 未进入模型请求。

两种模型最终均使用 `file.edit` 成功写入既有文件，并在参数中携带 `file.read` 返回的 `expected_digest`，新文件内容均为 `total=53`。Flash 在故意遗漏版本的验收中得到带字段名和路径的 `edit_conflict` 回执，随后重新读取并使用正确版本完成编辑。Flash 在 IANA 搜索中遇到 HTTP 301，随后自行选择 Browser 完成取证。首次协作搜索虽已完成网页取证，但 Flash 的任务板发生重复调度，隔离任务被取消；关闭协作后重跑的 `71886b54283940fc9421b88e8550bae4` 已完整结算。一次浏览器场景中 Flash 也有额外的工具名错误和交付尝试，所需页面标题和链接仍由实测浏览器结果证实。该记录用于区分工具可用性与模型执行判断。

#### 首次渐进加载实现的实际模型验收（2026-12-24）

以下记录来自重新评估首轮工具目录之前的实现，保留作为渐进加载、恢复与权限机制的历史验收证据。

通过隔离 Server 的真实 API 执行任务，使用 Arche `gpt-6-luna`（Responses）与 `qwen3.6-flash`（Chat Completions）。普通 Worker 在全权限环境中有 42 个业务工具和 4 个加载、会话控制函数，首轮仅提供 10 个函数定义；完整的 46 个授权名称仍可在 `tool_load` 枚举中发现。直接 Run 无会话控制函数时首轮为 8 个。显式限制工作区写入、Shell 和外部交互后，两种模型的首轮均为 9 个，完整枚举为 33 个，写入工具、Shell、浏览器和电脑控制工具均不在枚举中。

| 场景 | `gpt-6-luna` Run | `qwen3.6-flash` Run |
| --- | --- | --- |
| 常用文件读取并汇总 | `733b806c43164b0fa1391c059b239d69` | `c5f618f0635745a19418f8b60f33ff30` |
| 加载工作区写入工具并核验实际文件 | `e5a12d79e8ac44a0bebc3447a63d0ea1` | `e05e41aeb11c4e54afe0be5a30424a64` |
| 加载 `file_management` 与 inventory 资源，精确查找并读取文件 | `17d253094645416baf4cf51d6b806a83` | `270befe495364329ad734d900fa41c95` |
| 发现、加载笔记工具并核验持久化 | `5f0c08cd74b6402da12462888524d67b` | `ae5dc9be68aa45909ef2230f504199c0` |
| 同一实例直接 Run 加载工具，下一 Run 回到八个入口 | `012ffe14ec9f49bda6dd52a6208795dc` / `530f038c31ca42adb2adb2ee7a615262` | `962303d7981a4a1aab0eb9ffe0ca12d4` / `56d8fb97de61412b96791b17e614ddba` |
| 权限受限时读取文件，枚举不含被禁用的写入、Shell 和设备交互工具 | `de81da6d9c964cd598e59e61d7c5e20a` | `cd96f842da07457bb9592e58be1ad863` |
| 定时等待后使用已加载定义并核验两个真实文件 | `3a5a3885de904e74bd4231e567430c9a` | `528d19bc98fa4f5c9f4e7ea3fe10e8af` / `72bdd4da8a664c5c9a385f870f42f0e9` |
| 重复加载后一次完成度复核，无文件写入 | `856fb705af5d40e693196a2da12a38a0` | `3446bae2c3bf4760861858c378bcc9d0` |

上述实际业务操作均完成。同一实例两次直接 Run 的首次请求工具数均为 8，第二个 Run 未继承前一个 Run 加载的写入定义。等待恢复时，已加载定义直接进入恢复后的第一个模型请求，两种模型均成功写入并读取实际文件。

Flash 的一次文件查找误将布尔值 `true` 写成字符串，收到带有效参数示例的回执后修正并查找成功；迭代中两次在加载定义后提前结束等待任务（其中一次是重复加载后），随后扩展结束前的一次复核，并通过两次定时恢复验收。Flash 在重复加载信息任务中错误地将 `workspace.file.write.content` 描述为可选，实际 schema 仍要求 `path` 和 `content`；其业务写入任务均提供了两个字段。上述现象表明调用定义、权限校验和恢复可用，模型本身仍可能出现错误判断。

Arche 当前未提供 `gpt-5.6-luna` 可用通道；`qwen3.6-flash` 的 Responses 调用返回 `provider_incomplete`，同一服务的 Chat Completions 通道可执行上述真实工具任务。

### 工具名称与技能资源

完整当前名称、目标名称、Owner 和文件基线见 [docs/tool-inventory-baseline.zh-CN.md](tool-inventory-baseline.zh-CN.md)。

技能参考资源的工具名称使用 `skill.<领域>.read`，由每个 Skill Bundle 的 `assets/manifest.json` 中 `resource_tool` 显式声明。当前内置名称为 `skill.dev.read`、`skill.docs.read`、`skill.research.read`、`skill.visual.read`、`skill.collab.read`。Bundle ID 独立保留，用于内部身份；资源读取使用原有 `id` 参数并继续受当前 Run 授权的资源枚举限制。普通内置工具名称以两到三个语义段为主，避免把 crate 或插件的完整标识重复拼进工具名称。实际验收使用独立 daemon（端口 `58436`）及 Arche Responses Provider `gpt-6-luna`，Run `5031c9728eca473fba82725462d123f2` 完成。五次 `skill_load` 后分别调用 `skill.dev.read`（repair）、`skill.docs.read`（word）、`skill.research.read`（evidence）、`skill.visual.read`（layout）与 `skill.collab.read`（coordination），五次资源回执均成功。实际模型请求目录只列出五个新名称，普通 Worker 的协作资源枚举仅包含 `coordination`，审查专用 `verdict` 未进入该目录。原生 Cargo、严格 Clippy、离线 Quickstart、架构边界和生成索引检查通过。

### 应收拢到 `plugins/` 的内容

1. `crates/ant3-worker/src/colony_memory.rs` 拆成两个插件包。
   - `plugins/knowledge/ant3-knowledge` 承载 `platform.colony_environment.search`，阶段 3 改名为 `knowledge.search`。
   - `plugins/memory/ant3-memory` 承载 `platform.imported_history.lookup`，阶段 3 改名为 `history.lookup`。
   - 共享的 Host trait、Context、引用和错误类型放入 `ant3-plugin-api`。
   - Worker 只负责实例化插件、绑定 Run 和提供 Host adapter。
2. Workspace package 描述已从 `crates/ant3-platform/src/workspaces/specs.rs` 移至 `plugins/tools/ant3-workspace/src/package.rs`。Platform 保留 `organization` 注册和 WorkspaceHost。
3. `plugins/integrations/ant3-mcp` 继续作为 MCP 协议集成层，负责外部 MCP 工具发现、名称映射和调用。`ant3-cli` 保留 stdio 进程入口和本地 HTTP 客户端，不把 CLI 的管理命令误当成 Agent 工具插件。
4. Core 工具继续放在 `plugins/orchestrators/ant3-core`。Core 的 Store 命令映射继续放在 Platform，二者不合并。

### 明确保留在 `crates/` 的内容

- Worker 的 Run 工具装配、权限求交、工作区作用域、临时工作区生命周期和 Harness 注册。
- Platform 的 CoreHost、WorkerHost、Preset、调度、租约、审批和组织能力注册。
- Storage 的 SQL、事件、事务、`required_tools` 和工具历史查询。
- Server 的 HTTP、Daemon、Gateway、Link、SSH Transport 和远程 Worker API。
- CLI 的二进制入口、HTTP Client 和 Operator MCP stdio 生命周期。
- Plugin API 与 Plugin Host 的通用契约和生命周期机制。

### 阶段 0 名称与目标映射

| 当前名称 | 目标名称 | 备注 |
| --- | --- | --- |
| `platform.board.*` | `core.board.*` | Board 读写和任务结果 |
| `platform.board.traces` / `trace` | `core.trace.list` / `core.trace.add` | 区分读取和写入 |
| `platform.board.note` / `notes` | `core.note.save` / `core.note.list` | 区分写入和读取 |
| `platform.board.delivery` | `core.delivery.submit` | 仍支持 delivery/review 两种 kind |
| `platform.board.audit.*` | `core.audit.read` / `core.audit.submit` | 只给审查 Run |
| `platform.messaging.send` | `core.message.send` | 保持消息能力独立 |
| `platform.workspace.*` | `workspace.file.*`、`workspace.artifact.*` | 文件和 Artifact 分层 |
| `read`、`write`、`edit`、`apply_patch`、`find`、`grep` | `file.*` | 降低通用名称碰撞 |
| `bash`、`exec_command`、`write_stdin` | `shell.run`、`shell.start`、`shell.session` | 保留不同生命周期 |
| `web_search`、`web_fetch` | `web.search`、`web.read` | 搜索和原文读取分开 |
| `information_sources` | `source.catalog` | 来源目录查询 |
| `information_source_record` | Runtime 自动登记 | 不再作为普通模型工具 |
| `render_preview`、`document_read`、`document_export` | `document.preview`、`document.read`、`document.export` | 保留三个动作 |
| `media_inspect`、`media_export` | `media.inspect`、`media.export` | 保留两个动作 |
| `visual_inspect`、`image_create` | `image.inspect`、`image.create` | 保留两个动作 |
| `data_analysis` | `data.analyze` | 单一职责 |
| `update_plan`、`platform.run.*` | `session.plan.update`、`session.ask_user`、`session.wait` | Harness 固定控制工具另行保留 |
| `platform.schedule.*`、`platform.skill.*` | `schedule.*`、`skill.*` | Automation 工具 |
| `platform.colony_environment.search` | `knowledge.search` | 移入 Knowledge 插件 |
| `platform.imported_history.lookup` | `history.lookup` | 移入 Memory 插件 |
| `tool_load` | `tool_load` | Harness 固定控制工具，名称不变 |
| `skill_load` | `skill_load` | Harness 固定控制工具，名称不变 |
| `browser` | `browser` | 有状态 Browser 工具，名称不变 |
| `computer_use` | `computer_use` | macOS 系统交互工具，名称不变 |

以下四个名称固定保留，不纳入改名：

- `tool_load`
- `skill_load`
- `browser`
- `computer_use`

它们分别属于 Harness 固定控制、有状态浏览器和系统交互入口。其他工具按本表目标名称直接切换。

### 明确不新增的入口

当前不新增 `board.state`、`source.select`、`session.context` 和 `delivery.preflight`。现有工具和 Worker 上下文已经覆盖这些需求，增加入口会扩大模型选择空间。

当前唯一有明确理由新增的是 `workspace.artifact.import`。它从 `platform.workspace.write` 的 Artifact 导入分支拆出，删除一个工具内部的二选一参数。`source_ref`、`trace_ref`、`artifact_ref` 和 `workspace_path_ref` 属于 Runtime 引用类型，不新增对应的模型工具。

### 暂不暴露或自动化的能力

- `core.board.claim` 保持宿主内部动作，不放入普通 Agent 工具目录。
- `core.audit.read` 和 `core.audit.submit` 只给 Audit Run。
- `workspace.temporary.publish` 只给临时工作区 Worker，不放入普通 Workspace 工具目录。
- 来源登记由 `web.read` 成功回执自动触发。
- `track_paths` 从 Shell 的模型参数中移除，由 Runtime 根据实际工作区变更计算。


## 1. 设计目标

Ant³ 需要让不同能力的模型都能在第一次调用时构造出合法、可执行、作用域正确的工具参数。模型仍然负责理解用户目标、选择行动和判断结果，运行时负责提供已知状态、维护引用、校验权限、处理幂等和记录副作用。

本设计关注四类结果。

| 结果 | 说明 |
| --- | --- |
| 首次调用合法 | 参数满足工具类型、枚举、引用和作用域约束 |
| 调用副作用可控 | 工具调用前可确定是否会产生外部变化，调用后可判断实际结果 |
| 错误可恢复 | 模型能依据回执修正参数、刷新引用或停止重试 |
| 跨工具信息可靠传递 | 一个工具产生的对象可以被另一个工具直接引用，减少复制摘要、URL 和 digest 的机会 |

## 2. 现有问题与证据

### 2.1 来源登记要求模型复制内部 digest

`web_fetch` 产生网页读取回执，旧的 `information_source_record` 需要模型重新复制 SHA-256。Browser 与 Search 插件拆分后还曾各自维护一份 Run 内状态，导致读取成功的来源无法登记。

当前工具链要求模型同时记住网页是否真正读取、digest 是否来自当前 Run、来源是否可登记和登记参数的格式。模型只需要选择来源，剩余状态应由 Runtime 维护。

### 2.2 笔记的 `body` 与 `support` 语义靠描述区分

`body` 可以包含网页链接和发现内容，`support` 接受 Trace Key 并参与冲突判断。实际任务中模型把 URL 放入 `support`，触发 `invalid_board_note`，随后删除 `support` 才完成写入。

工具 Schema 可以表达字段类型，却没有把两个字段的业务关系表达成模型易于执行的流程。错误回执也没有指出错误字段和修正方式。

### 2.3 Shell 历史追踪参数与外部目录操作耦合

旧的 `track_paths` 只接受 `ANT3_WORKSPACE` 内的相对路径，用于记录工作区文件变更。整理 Downloads 时，模型把绝对路径填入 `track_paths`，命令在启动前被拒绝。模型随后删除该参数，命令成功完成。

工作区历史记录是运行时能力，外部目录操作是用户授权下的命令行为。两个概念不需要由模型在每次调用中强行绑定。

### 2.4 运行时已经知道的字段仍出现在模型参数中

Run、Task、Instance、权限、工作区根目录、调用 ID 和幂等作用域在 Runtime 中已有明确来源。让模型重复生成这些字段会增加格式错误和作用域错误，也会让弱模型把内部 ID 当作业务参数处理。

## 3. 总体原则

### 3.0 当前 crate 与工具装配位置

以下使用 Cargo 包名和仓库相对目录作为固定称谓，后文的 Runtime 指 Worker 与 Harness 承担的执行职责及 Platform 提供的业务状态，仓库没有名为 `ant3-runtime` 的统一包。Host 特指 `ant3-plugin-host` 的通用注册、生命周期与授权机制；具体业务 Host adapter 位于 Worker 或 Platform。

| Cargo 包 | 目录与主要文件 | 当前职责 |
| --- | --- | --- |
| `ant3-plugin-api` | `crates/ant3-plugin-api/src/tool.rs`、`lib.rs`、`permissions.rs` | 定义 Tool、ToolSpec、Call、Context、ToolOutput、Error、Capability、权限类型和插件契约 |
| `ant3-plugin-host` | `crates/ant3-plugin-host/src/lib.rs` | PluginDirectory、PluginHost、PluginGrant、AuthorizedRegistry，执行注册、启动、停止和能力授权 |
| `ant3-worker` | `crates/ant3-worker/src/runner.rs`、`plugins.rs`、`interaction/mod.rs`、`local.rs`、`tool_hosts.rs` | 按 Run 装配具体工具和插件实例，提供业务 Host adapter，调用 Host 授权，将结果注册到 Harness |
| `ant3-harness` | `plugins/harnesses/ant3-harness/src/registry.rs`、`engine.rs`、`session.rs`、`context.rs` | 声明本次 Agent 可调用的工具集合，运行模型/工具循环，分配调用上下文、持久化 Session 与回执，处理取消和重试 |
| `ant3-core` | `plugins/orchestrators/ant3-core/src/tools/`、`notes.rs`、`traces.rs` | 提供 Board、Trace、笔记、协作、审查工具的 Schema 与 Core 业务契约 |
| `ant3-platform` | `crates/ant3-platform/src/core_host.rs`、`worker_host.rs`、`scheduling/`、`sources.rs` | 实现 Core/Worker 的业务 Host，提供任务、权限、来源、版本与事务语义 |
| `ant3-storage` | `crates/ant3-storage/src/repositories/`、`migrations/sqlite/` | 持久状态查询、事务、幂等、版本和事件存储 |
| `ant3-search` / `ant3-browser` | `plugins/tools/ant3-search/src/lib.rs`、`web/mod.rs`；`plugins/tools/ant3-browser/src/lib.rs` | 网页搜索、读取及来源登记；当前由 Worker 为同一 Run 创建共享 Research 状态 |
| `ant3-shell` / `ant3-filesystem` | `plugins/tools/ant3-shell/src/`；`plugins/tools/ant3-filesystem/src/` | Shell 与文件工具的调用契约和执行；工作区历史适配位于 `crates/ant3-worker/src/workspaces/changes.rs` |
| `ant3-models` | `plugins/models/ant3-models/src/openai_responses/request.rs`、`openai_compatible/request.rs`、`anthropic/request.rs` | 将 Harness 提供的工具 Schema 和模型调用映射到不同 Provider 协议 |
| `ant3-server` | `crates/ant3-server/src/api/` | HTTP/事件入口，客户端状态读取和工具事件查询，调用 Platform |

目前负责组装工具的包是 `ant3-worker`。`runner.rs` 的 Run 执行入口创建 `PluginHost`，构造 Core、Session、Search、Browser、Shell、Filesystem 等具体插件，按 Run 的权限与作用域过滤能力；`plugins.rs::register_plugin_tools` 调用 `PluginHost::register`、`start`、`authorize`，取得授权后的 Capability 并适配为 Harness 的 Tool。`ant3-harness` 的 `Registry::tool()` 接收该集合，`engine.rs` 将 ToolSpec 给模型并调用相应 Tool。`ant3-plugin-api` 是各包共用的类型契约。

```mermaid
flowchart TD
    W["ant3-worker · runner.rs<br/>选工具、构造运行实例"] --> H["ant3-plugin-host · lib.rs<br/>register / start / authorize"]
    H --> R["ant3-harness · registry.rs<br/>已授权的工具集合"]
    R --> E["ant3-harness · engine.rs<br/>模型与工具调用循环"]
    E --> M["ant3-models · Provider request<br/>发送 ToolSpec"]
    E --> T["具体工具插件<br/>执行并产生回执"]
    T --> P["ant3-platform / ant3-worker<br/>业务 Host adapter"]
    P --> S["ant3-storage<br/>持久化"]
    A["ant3-plugin-api<br/>Context / ToolSpec / Capability / Error"] -.共用契约.-> H
    A -.共用契约.-> T
```

### 3.1 按决策归属拆分参数

| 信息 | 负责者 | 例子 |
| --- | --- | --- |
| 用户目标与行动选择 | 模型 | 是否读取网页、是否写入笔记、使用哪条来源 |
| 业务内容 | 模型 | 查询文本、笔记正文、Shell 命令 |
| 运行身份和作用域 | Runtime | Run ID、Task ID、Instance ID、工作区根目录 |
| 幂等与调用关联 | Runtime | Call ID、操作作用域、重试指纹 |
| 权限和资源限制 | Host | Shell 权限、网络权限、文件大小限制、审批状态 |
| 参数格式 | ToolSpec | 类型、枚举、长度、数组元素和必填字段 |
| 业务状态冲突 | Platform / Storage | revision、租约、CAS、已提交副作用 |

模型只构造它真正需要判断的信息。运行时掌握的信息由运行时注入，工具可以读取但不要求模型复制。

### 3.2 普通操作使用最小合法调用

每个工具都需要定义普通任务的最小调用。可选能力通过可选字段暴露，不能让普通调用携带工作区追踪、缓存控制、传输路由或内部版本字段。

```text
最小调用 = 完成普通业务动作所需的最少模型决策
可选能力 = 只有在模型明确需要时才填写的字段
运行时字段 = 从模型参数中移出，由 Host 注入或计算
```

### 3.3 结构化引用替代复制型参数

跨工具传递的对象使用带作用域的引用。引用由工具回执产生，由 Runtime 解析。模型选择引用，模型不复制内部 digest、存储路径或隐藏状态。

建议的引用类型如下。

| 引用 | 产生者 | 使用者 | 最低属性 |
| --- | --- | --- | --- |
| `source_ref` | `web.read`、Browser | Runtime 来源登记、笔记、知识收割、交付 | Run 作用域、来源 URL、读取状态 |
| `trace_ref` | `core.trace.add`、平台验证事件 | `core.note.save` | Root 作用域、Trace Key、支持分数 |
| `artifact_ref` | 工作区发布或交付工具 | 读取、审查、客户端展示 | Artifact ID、内容摘要、媒体类型 |
| `workspace_path_ref` | 工作区读取或写入工具 | 编辑、历史追踪、变更展示 | Root 作用域、相对路径、版本摘要 |
| `run_ref` | Runtime | 引导、审批、控制、状态查询 | Task/Run 关系、当前状态 |

引用必须包含作用域。一个 Run 产生的 `source_ref` 不能直接被另一个 Run 使用，除非 Host 明确提供跨 Run 的持久化来源引用。

### 3.4 错误回执同时表达原因和副作用

Native 工具保留原始输出，并附上 Runtime 生成的 `receipt`。例如，Shell 参数未通过校验时，模型收到：

```json
{
  "error": "invalid_arguments",
  "details": {"field": "timeout_seconds"},
  "receipt": {
    "outcome": "error",
    "execution": "not_started",
    "command_started": false,
    "effect": "none",
    "retry": "correct_arguments",
    "error": {"code": "invalid_arguments", "details": {"field": "timeout_seconds"}}
  }
}
```

| 字段 | 含义 |
| --- | --- |
| `outcome` | `returned`、`running`、`error` 或 `cancelled` |
| `execution` | `not_started` 表示预检查拒绝；`dispatched` 表示调用已交给工具；`reused` 表示同批只读调用复用了已有结果；`unknown` 表示执行信息不足 |
| `command_started` | Shell 是否实际创建了子进程；未报告命令状态时省略 |
| `effect` | `none`、`committed`、`possible` 或 `unknown`。`committed` 表示至少确认了一项变更；退出码与实际影响分别记录 |
| `retry` | 失败时给出 `correct_arguments`、`safe_after_refresh`、`inspect_effects` 或 `do_not_retry` |
| `error` | 错误码、可选说明与工具提供的业务字段，如 `field`、`index` 和 `expected` |
| `references` | 已返回的 `source_ref` 或 `search_ref`，其作用域是当前 Run；同时记录可用的复用、登记状态及正文可读性 |

回执的执行事实来自工具、宿主预检查与可观察的变更。跨设备摘要仅包含受信传输能证实的字段，缺少启动或变更证据时使用 `unknown`。历史仍可用原有输出与事件时间读回。

## 4. 建议的调用模型

### 4.1 模型看到的调用

模型继续看到工具名和业务参数。ToolSpec 负责描述最小参数、可选能力和引用类型。

```json
{
  "name": "core.note.save",
  "arguments": {
    "key": "reserved-domains",
    "body": "已读取的来源说明。",
    "expected_revision": 0,
    "source_refs": ["src_<由工具回执生成的值>"]
  }
}
```

### 4.2 Runtime 内部的调用封装

Host 在执行前将模型调用封装为内部调用上下文。下面是设计形态，具体 Rust 类型在实施阶段确定。

```json
{
  "call_id": "call_…",
  "run_id": "run_…",
  "task_id": "task_…",
  "tool": "core.note.save",
  "arguments": {
    "key": "reserved-domains",
    "body": "结论和来源链接",
    "support": ["trace_01"],
    "source_refs": ["src_<由工具回执生成的值>"]
  },
  "operation_key": "run_…:call_…",
  "permission_snapshot": "…",
  "scope": {
    "root_id": "task_…",
    "instance_id": "instance_…"
  }
}
```

`operation_key` 推荐由 Runtime 基于 Run 和 Call 生成。改名后不再接受旧的显式字段别名。`command_key` 只有在工具业务确实需要模型提供幂等键时才保留，Runtime 负责生成其作用域和调用关联。

### 4.3 调用生命周期

```mermaid
sequenceDiagram
    participant M as 模型
    participant R as Runtime
    participant V as 契约校验
    participant T as 工具
    participant S as 作用域状态

    M->>R: 工具名 + 最小业务参数
    R->>R: 注入 Run、Task、权限和操作键
    R->>V: 校验类型、引用、版本和作用域
    alt 参数无效
        V-->>R: 结构化错误，command_started=false
        R-->>M: 可恢复错误回执
    else 参数有效
        R->>T: 执行调用
        T->>S: 读取或提交作用域状态
        T-->>R: 成功结果或副作用状态
        R-->>M: 结构化结果
    end
```

## 5. 三个已知工具的目标契约

### 5.1 网页读取与来源登记

`web.read` 成功后返回 `source_ref`，同时保留 URL、媒体类型、是否完整、读取时间和内部 digest。模型可以看到来源名称、摘要和引用状态，原始 digest 由 Runtime 维护，留在真实执行报告和客户端历史中；Harness 的模型请求投影只保留可用引用。

来源登记不再作为普通模型工具。`web.read` 成功后由 Runtime 生成 `source_ref` 并更新来源目录。`core.note.save`、知识收割和交付引用只接受 Runtime 产生的来源或 Trace 引用。运行时负责检查来源属于当前 Run、来源可读、来源没有被搜索线索替代以及来源尚未登记。

旧 `digest` 字段不再进入新的 ToolSpec。来源登记完全由 Runtime 产生的 `source_ref` 驱动。

### 5.2 Board 笔记

`body` 保存发现内容和网页链接。`support` 保存当前 Root 下的 `trace_ref`，没有适用证据时可以省略。

建议模型调用形态如下。

```json
{
  "key": "beijing-weather",
  "body": "北京明日天气约为阴转晴，来源链接见正文。",
  "expected_revision": 0,
  "support": ["trace_weather_01"],
  "source_refs": ["src_<由工具回执生成的值>"]
}
```

`command_key`、Run 作用域和写入幂等由 Runtime 处理。`expected_revision` 仍然需要模型提供，因为它代表模型刚刚读取的业务版本。

### 5.3 Shell 与工作区历史

`shell.run` 和 `shell.start` 的普通调用只需要命令、工作目录选择和必要的运行预算。

`track_paths` 从模型可见 schema 移除。工作区变更由 Runtime 根据实际文件操作和工作区作用域自动记录，外部目录命令不再需要模型判断历史追踪字段。

错误回执需要说明命令是否启动。模型按 `receipt.retry` 决定修正参数、刷新引用、检查实际影响或停止重试。

## 6. Schema、Prompt 和 Runtime 的分工

| 层 | 解决的问题 | 不承担的事情 |
| --- | --- | --- |
| JSON Schema | 类型、枚举、必填字段、长度和数组约束 | 判断用户意图和业务成功 |
| 工具描述 | 解释字段含义、最小调用和常见工作流 | 维护运行状态和权限 |
| Runtime | 注入状态、解析引用、生成操作键、做权限及作用域校验 | 代替模型选择任务策略 |
| Tool | 执行实际读写、声明 `effect_policy`（只读/幂等/有副作用），返回结构化结果和副作用状态 | 推断其他工具的隐藏状态 |
| Harness | 保存调用、处理错误回执、控制重试和会话恢复 | 改写用户目标 |
| Platform / Storage | 事务、CAS、租约、持久化和一致性 | 让模型记忆数据库细节 |

### 6.1 Schema 的使用方式

支持严格结构化生成的模型服务使用严格 Schema。无法严格约束的模型仍使用同一份 Schema，并由 Runtime 做二次校验。

Schema 不能表达所有业务状态，例如引用是否属于当前 Run、revision 是否过期、文件是否被其他进程修改。这些状态必须由 Runtime 和 Platform 校验。

### 6.2 Prompt 的使用方式

Prompt 只说明模型需要判断的业务流程。

- 先读取来源，再登记来源。
- 网页链接放入正文，证据引用使用 Trace Key。
- 外部目录操作省略工作区历史追踪字段。
- 收到 `command_started=false` 的参数错误时可以安全修正后重试。

Prompt 不应列出一套不断增长的关键词规则，也不应把内部表名、SQL 字段和缓存实现交给模型记忆。

## 7. 重新划分执行阶段

全量盘点后，实施顺序需要先解决 owner 和目录边界，再处理名称和参数。每个阶段都使用真实 Server API、独立数据目录和临时文件目录验收。仓库禁止保留测试代码，验收脚本放系统临时目录并在结束后删除。

### 阶段总表

| 阶段 | 目标 | 主要改动包和目录 | 验收重点 |
| --- | --- | --- | --- |
| 0 | 固定全量清单和旧名称基线 | 本文、`docs/tool-inventory-baseline.zh-CN.md`、`ant3-harness` 事件查询、`ant3-storage` 查询 | 所有工具名称都能定位到 owner、装配点、权限点、持久化点和展示点 |
| 1 | 收拢工具 owner | 新增 `plugins/knowledge/ant3-knowledge`、`plugins/memory/ant3-memory`，整理 Workspace package | Worker 不再直接定义知识和历史工具，插件 manifest 与 Host trait 对齐 |
| 2 | 整理 Worker 工具装配 | `crates/ant3-worker/src/tool_assembly/`，由 `runner.rs`、`plugins.rs`、`local.rs`、`interaction/mod.rs`、`tool_hosts.rs` 收拢 | 按 Run 的工具选择仍只有 Worker 一个入口，Plugin Host 不出现业务判断 |
| 3 | 建立 canonical 名称 | `crates/ant3-plugin-api/src/tool.rs`、`plugins/tools/*`、`plugins/orchestrators/ant3-core/src/tools/`、`plugins/orchestrators/ant3-core/src/tools/access.rs` | 每个工具只有一个 canonical 名称，普通目录不暴露废弃或永远禁止的工具 |
| 4 | 同步目录、权限和 Preset | `crates/ant3-platform/src/scheduling/`、`crates/ant3-platform/src/control/presets/`、`crates/ant3-platform/src/worker_runtime.rs`、`crates/ant3-plugin-api/src/permissions.rs`、`crates/ant3-plugin-api/src/execution.rs` | Preset、Core routing、remote_allowed、Queen/Worker 权限和 `required_tools` 使用同一名称 |
| 5 | 拆分参数和 Runtime 引用 | `crates/ant3-worker/`、`crates/ant3-plugin-api/`、`plugins/tools/ant3-search/`、`plugins/tools/ant3-browser/`、`plugins/tools/ant3-workspace/`、`plugins/tools/ant3-shell/` | 移除 `track_paths`，拆出 `workspace.artifact.import`，生成 `source_ref` 和操作键 |
| 6 | 统一回执、事件和持久化 | `crates/ant3-plugin-api/src/tool.rs`、`plugins/harnesses/ant3-harness/`、`crates/ant3-platform/src/collaboration/chat_execution.rs`、`crates/ant3-platform/src/colony_knowledge/`、`crates/ant3-storage/src/repositories/`、`crates/ant3-storage/migrations/sqlite/tool_executions.sql`、`plugins/observers/ant3-telemetry/` | 错误、重试、副作用、工具历史和旧事件查询保持一致 |
| 7 | 迁移外部协议和入口 | `plugins/integrations/ant3-mcp/`、`plugins/harnesses/ant3-acp/`、`crates/ant3-cli/src/mcp.rs`、`crates/ant3-server/src/api/worker.rs`、`crates/ant3-server/src/api/workshop/` | MCP、ACP、远程 Worker 和 Operator MCP 使用清晰的边界和版本协商 |
| 8 | 更新 Prompt、Skill、文档和客户端 | `crates/ant3-worker/src/prompts.rs`、`plugins/harnesses/ant3-harness/src/prompts.rs`、`plugins/skills/`、`docs/`、`../ant3-app/apps/macos/`、`../ant3-app/apps/ios/` | 模型、macOS App、iOS App 和管理客户端看到的名称与回执一致 |
| 9 | 模型适配和真实推广 | `plugins/models/ant3-models/src/`、`plugins/harnesses/ant3-harness/`、`crates/ant3-server/src/api/`、`../ant3-app/apps/macos/`、`../ant3-app/apps/ios/` | Arche `gpt-6-luna` 以及其他能力等级模型在真实任务中完成首轮调用和恢复 |
| 10 | 删除旧协议和完成收尾 | 全仓旧名称扫描、目标名称校验、文档和生成索引 | 可改名工具的旧名称只存在于阶段 0 基线和历史证据中，代码和新工具目录只使用目标名称，四个固定入口继续使用原名称 |

### 阶段 0 · 固定全量清单和基线

阶段 0 已完成。基线清单位于 [docs/tool-inventory-baseline.zh-CN.md](tool-inventory-baseline.zh-CN.md)。它记录每个工具的当前名称、目标名称、来源文件、Plugin ID、Owner、模型可见性、权限入口、远程入口、事件入口、Storage 查询和 App 展示位置。

本阶段没有修改工具代码，只固定了全量改名边界和改名前的事实快照。退出条件已满足，下一阶段进入工具 owner 收拢。

### 阶段 1 · 将工具实现收拢到插件 owner

先处理 Worker 中真正定义 Capability 的 `colony_memory.rs`。

- `platform.colony_environment.search` 迁入 `plugins/knowledge/ant3-knowledge`。
- `platform.imported_history.lookup` 迁入 `plugins/memory/ant3-memory`。
- `ant3-plugin-api` 增加这些插件所需的最小 Host trait 和结构化引用类型。
- Worker 只构造插件实例、绑定 Run、提供 Host adapter 和授权。
- Workspace package 描述移到 Workspace 工具插件，Platform 保留组织包注册和业务 Host。

阶段 1 实现时由 `crates/ant3-worker/src/colony_memory.rs` 提供 Host adapter、Run 装配及 ACP/MCP 入口。阶段 2 将这些职责迁入 `tool_assembly/hosts.rs`、`context.rs` 与 `factories.rs`。`SearchHost` 和 `LookupHost` 位于 `crates/ant3-plugin-api/src/environment.rs` 与 `history.rs`。原 `platform.context` 临时插件已由两个真实插件 ID 取代。Workspace package 已迁入 `plugins/tools/ant3-workspace/src/package.rs`，保留其序列化内容和摘要。ACP Bridge 持有授权它的 PluginHost 直到会话结束，已有导出名称随阶段 3 统一更新。

`crates/ant3-platform/src/control/organization.rs` 直接调用 `ant3_workspace::package()`，负责组织包注册。索引查询、历史查询的运行授权和业务访问仍通过 Platform Host 及 Storage 完成，两个新插件均只依赖 `ant3-plugin-api`。

#### 2026-12-24 实际验收

使用隔离 daemon（端口 `58431`）和临时数据目录，Arche Responses Provider 显式选择 `gpt-6-luna`。登记一个仅包含 `phase1-cedar-284.txt` 的目录，并在隔离数据库中准备一段合成历史对话。通过 `POST /api/v1/board/tasks` 创建任务，通过 Run 和事件查询读取执行回执。

| 验收项 | 实际结果 |
| --- | --- |
| 构建及架构 | 原生 workspace check、严格 Clippy、离线 quickstart、依赖边界与能力索引检查通过 |
| Native 目录根查询 | `folders_only=true` 返回已登记目录及 `index_status=ready` |
| Native 索引检索 | `query=phase1-cedar-284` 返回对应文件 |
| Native 导入历史检索与读取 | `query=phase1-archive-cedar` 返回会话和消息索引，按该引用读取两条消息并取得 `ORCHID-73519` |
| Workspace package | 最终构建的 `platform.workspace.list` 返回真实实例 ID、根目录空列表、`truncated=false`，随后两个新插件继续完成查询 |
| ACP MCP Bridge | 官方 `codex-acp` 2.12.0、Arche `gpt-6-luna`，四次 MCP 调用均返回成功的结构化内容，Run 以 `end_turn` 正常结算 |

上述四次工具调用独立产生成功回执，均为 `changed=false`。Task `8aa40ff21ab042ada62059656707fe9d`，Run `1e292a530bdf4caaa5cde9bcbf572cd1`，状态 `completed`，模型事件记录 `gpt-6-luna`。

最终构建再次执行 Workspace、目录索引和导入历史的组合调用。Task `2954948687744e6ea2a36021a01e32e0`，Run `094d0a5481df4b83ab40e0475863be18`，状态 `completed`，三项只读回执均成功。

另启用全新隔离数据库进行 ACP 验收。Task `2837e7f132f147ed86e0e9a15b0e9baa`，Run `8a46b2f5c1104718af3614dbe00e3345`，状态 `completed`，执行报告为 `ant3-acp`。事件记录 `mcp.ant3_colony_environment.colony_environment_search` 和 `mcp.ant3_colony_environment.imported_history_lookup` 各两次，均返回 `error=null`，最终结果事件的 `model_usage` 为 `gpt-6-luna`。

验收过程观察到两项既有运行问题，均可通过隔离环境调整绕开。

- 首次使用未固定版本的 `npx` 启动 ACP，下载新版适配器及依赖期间触发 `acp_setup_timeout`。使用本机已安装的官方 2.12.0 适配器后正常启动。
- 在已有 Native 实例的数据库修改 Worker Preset 后，已有实例仍可能自选新任务并沿用原 Native 配置。使用全新数据库、先配置 ACP Preset 再派发任务，执行事件确认选用了 ACP。该行为属于实例配置及调度，后续单独评估。

本次使用的索引样本及合成历史位于临时目录，验收后删除。此次没有引入持久化测试文件。

### 阶段 2 · 整理 Worker 的工具装配边界

已创建 `crates/ant3-worker/src/tool_assembly/`，集中以下职责。

```text
tool_assembly/mod.rs
  RunToolAssembly、工具装配入口和最终 ToolSet
tool_assembly/factories.rs
  PluginDirectory、插件工厂和实例构造
tool_assembly/grants.rs
  Run、Preset、角色、阶段、权限过滤和实际调用守卫
tool_assembly/context.rs
  Knowledge、Memory 的可用性选择、Native 与 ACP MCP Bridge
tool_assembly/local.rs
  Filesystem、Shell 和远程临时工作区装配
tool_assembly/interaction.rs
  Search、Browser、Documents、Media、Image、Analysis、Computer Use 装配
tool_assembly/hosts.rs
  ToolHost、BrowserHost、WorkspaceHost 和 Knowledge/Memory Host adapter
```

Native Run 由 `runner.rs` 创建 `RunToolAssembly`，显式传入 Preset、权限、蚁型、任务阶段、任务板上下文、工作区和 Frame 容器。`ToolSet` 返回普通工具、技能、运行时追问/等待状态、最终可见目录和有效权限，以同一结果生成 AgentProfile 与执行事件。PluginHost 的生命周期由 Runner 持有，覆盖模型与工具执行过程。

Core、Session、Automation、Workspace 工厂和本机、交互工厂统一归 `factories.rs`。Core 工具授权调用既有 Core 策略，Session 的追问/等待、Automation 根任务与技能限制、Workspace 权限、审批、认领及外部目录守卫统一在 Worker 装配模块执行。交互工厂失败会直接返回错误，避免把整组交互插件静默省略。

ACP 将同一模块中的 ContextHost 注入外部 Harness，Native 与 MCP 共用 ContextTools 的可用性检查、插件工厂和 PluginGrant 授权实现。远程执行协议仍由 `remote.rs` 处理，临时工作区运行时使用 `local.rs` 的相同 Filesystem/Shell 工厂和授权函数，仅暴露 `required_tools` 中允许的便携操作与 `publish_file`。CLI Harness 自检也复用本机装配入口。

`ant3-plugin-host` 继续提供通用生命周期和授权机制，Worker 负责业务工具选择。

#### 2026-12-24 实际验收

分别使用阶段 1 构建 `58b31e6b`（端口 `58432`）与阶段 2 候选构建（端口 `58433`）启动独立 daemon，Arche Responses Provider 均显式选择 `gpt-6-luna`。两次 Board 任务使用相同数据内容、Preset、权限与任务描述。另以端口 `58434` 的独立数据库，使用官方 `codex-acp` 2.12.0 验证 ACP 导出路径。

| 验收项 | 结果与证据 |
| --- | --- |
| Native Board 工具装配 | 基线 Run `4b5dfbf7f340499eaee17057cc3318b7` 与阶段 2 Run `9fda966180534c83ac9f70fbfc92ffa4` 的 47 个可见工具名称与顺序、13 个技能、有效权限、权限上限、交互状态及 Harness 能力相同。两个 Run 均 completed |
| Native 实际调用 | 新 Run 的目录检索、历史检索、Workspace list、write、read、bash 六项回执成功。文件内容 `maple-assembly`，Shell stdout `phase2-shell` |
| 独立审查 | 基线 Run `87643219d1ce4d8d91a344de9832aa5b` 与阶段 2 Run `05cd2ab734c84d34abca04fb6935afe8` 的四个可见工具、一个技能及有效权限相同 |
| Direct Run 权限过滤 | Run `e9ce58e5049049e68ededbd786ef62c0` 使用 `tool_groups=[read]` 且权限上限 `workspace_write=false`、`shell=false`、`external=false`，目录中保留八项能力，移除写入、发布、Shell、Browser、Board、Knowledge/Memory 与追问/等待入口。实际 read 返回 `maple-assembly` |
| ACP MCP Bridge | Run `5bb533e2079c4212b08d55bb13999a95` 的 `colony_environment_search`、`imported_history_lookup` 各两次真实 MCP 调用全部 completed、`error=null`，最终 `end_turn`，模型使用量记录 `gpt-6-luna` |
| Browser 与帧 | Direct Run `f7a8a05051a1427a91aacbb4339997ee` 的 open、snapshot、screenshot 成功，内联页面返回 HTTP 200、目标文字与 `frame_id` |
| Analysis | 默认文件运行时未安装。使用临时 `ANT3_TOOL_RUNTIME`（Python 3.14、Pillow 13.0.0）复验，Direct Run `9d39a3c8b5ef4bb1ad1a0e44cbd4e8f9` 中 `data_analysis` 返回 CSV 总和 15、均值 5、数量 3，`chart=true` 返回真实 `frame_id` |
| 本机工具自检 | `ant3 doctor --harness` 返回 `Built-in Harness OK.`，验证共享 Filesystem/Shell 装配及实际执行 |
| 工程检查 | 原生 workspace check、严格 Clippy、离线 quickstart、依赖边界、能力索引与改动文件格式检查通过 |

Native 和 ACP 均完成真实产品调用。多设备远程临时工作区的真实任务领取与发布仍待跨设备运行验收，本阶段已复用相同 Filesystem/Shell 工厂和授权路径。

#### 验收发现的权限遗留问题

1. Preset 的 `tool_groups=[read]` 与 `workspace_write=true` 组合仍暴露 `platform.workspace.publish`，Run `f7e8da99ce1b42249e9313706b7126f2` 的有效权限显示 `publish=true`。`ant3-plugin-api/src/execution.rs` 的 `workspace_tool` 未将发布纳入工具组，当前只由宿主写权限限制。将宿主写权限设为 false 后，发布入口消失，实际读取仍成功。阶段 4 统一 Preset 与权限时需明确发布能力的工具组。
2. Direct Run `dd4b2a80263b473396ff44a52a33cfd1` 在 Ask 模式调用 write 时，发出 `run.question` 审批事件后 8ms 即返回 `approval_denied`，`changed=false`，文件未创建；后续审批 HTTP 请求返回 `409 approval_closed`。原因是 `crates/ant3-storage/src/repositories/interaction.rs` 的 `approval_decision` 对未决 SQL NULL 使用 bool 读取，查询失败后 Worker 的审批适配器返回拒绝。该问题已在阶段 2 结束后的独立修复中解决，见下方验收记录。

这次验收的数据与文件运行时均位于隔离临时目录，验收结束后清理。

#### 审批状态修复及独立验收（2026-12-24）

`ant3-storage/src/repositories/interaction.rs` 将审批决定读取为 `Option<bool>`。SQL NULL 对应等待用户，`Some(true)` 对应允许，`Some(false)` 对应拒绝或审批失效。记录缺失时返回拒绝，使 Worker 可以结束等待。既有取消、暂停、过期及 Run 状态判断继续生效。

使用 Arche `gpt-6-luna` 在独立 daemon（端口 `58435`）执行四个 Direct Run，同时检查实际审批事件、数据库决定和文件写入。

| 路径 | Run | 实际结果 |
| --- | --- | --- |
| 未决等待 | 下列四个 Direct Run | 发出审批事件后至少等待 2.5 秒，Run 均为 running，decision 为 NULL，目标文件均未创建 |
| 允许一次 | `33e07771e0e144d88e21525dfdb42188` | 审批接口返回 allowed=true，重复请求返回同一回执，write 成功，文件内容 `approval-allow-verified`，Run completed |
| 拒绝 | `c5107dd94b3541c19ad945db7f6c1dbb` | 审批接口返回 allowed=false，write 返回 `approval_denied`、`changed=false`，无文件 |
| 取消 | `d7775f02ffcf49f8929e30d509bb3ec9` | Run cancelled，write 返回 `changed=false`，无文件，取消后提交允许返回 `409 approval_closed` |
| 过期 | `4e529a1c2f544dfcb08a6bc79905becb` | 将隔离数据库内本次审批的到期时间提前，实际 Worker 返回 `approval_denied`、无文件；过期后提交允许返回 `409 approval_closed` |
| 记录缺失 | `208bf62f240c4e42a730ca05c36d95b5` | 移除隔离数据库中的本次未决审批记录，Worker 返回 `approval_denied`、`changed=false`，无文件，Run 正常结算 |
| Board 整项授权 | `8a1d11612243494d8d48c86adcbdf227` | 首次 write 等待人工操作；允许整项任务后两次 write 成功，第二次生成 `scope=task`、`automatic=true` 的授权事件，Run completed |

原生 workspace check、严格 Clippy、离线 quickstart、依赖边界及能力索引检查通过。过期场景只修改隔离数据库内本次审批的到期时间，避免等待真实的 15 分钟。验收数据清理后，生产数据库及默认审批时限保持原有配置。

### 阶段 3 · 建立 canonical 工具名称

按 `0.6` 和阶段 0 基线的映射更新可改名工具的 ToolSpec 和 Plugin manifest。第一批覆盖 Core、Workspace、Filesystem、Shell、Web 和来源工具。`tool_load`、`skill_load`、`browser`、`computer_use` 保持固定名称。

本阶段只改变可改名工具的名称和目录描述，不同时改变业务参数。退出条件是每个可改名 ToolSpec、Plugin manifest 和权限判断只保留一个目标名称，四个固定入口继续使用原名称。

此次直接切换阶段 0 清单中的 50 个 Agent 工具名称（包括仅宿主内部使用的 `core.board.claim`），20 个 Operator MCP 工具名称及 Knowledge/History 的 MCP 导出。Skill bundle 的动态资源读取工具在阶段 3 曾采用 `skill.resource.read.<bundle_id>`，后续已按 0.6 节缩短为 manifest 显式声明的 `skill.<领域>.read`，仍各自只提供获授权的资源。Provider 对工具名称做协议所需的可逆编码，Harness、回执和 UI 继续使用 canonical 名称。

`information_source_record` 在阶段 5 引入 Runtime 自动登记时删除；`workspace.artifact.import` 同样留给阶段 5 拆分参数，阶段 3 的 `workspace.file.write` 仍支持原参数及 Artifact 导入分支。

Preset 工具组 ID（read、write、edit、bash、image_create 等）与技能 ID（例如 data_analysis）是设置契约中的分类字段，权限判断从实际工具名称映射到分类。日程和技能命令的幂等作用域在阶段 3 沿用原值，阶段 10 一次性迁移既有记录。

#### 阶段 3 实施与验收（2026-12-24）

- 内核完整工作区原生 `cargo check --locked --workspace --all-targets`、严格 Clippy、离线 `quickstart`、Storage 与依赖边界检查通过。
- 使用独立数据目录及 Arche `gpt-6-luna` 经 Server API 执行 Native Board Run `57df0ecbcff146f48e6642767a6ca41e`，实际完成 `knowledge.search`、`history.lookup`、`workspace.file.list`、`file.write`、`file.read`、`shell.run`、`source.catalog`、`core.board.progress`。索引和历史均命中预置资料，文件写后读回 `CANONICAL-4831`，Shell 返回 `canonical-shell`。独立审查 Run `f6aef6c33e4c4fdb943dc18fbed5d854` 调用 `core.audit.read` 与 `core.audit.submit`，提交接受。
- Native Direct Run `745313dc75c1464ea1374b1023f3a779` 成功调用固定名 `skill_load`，返回 `file.read` 等新名称，实际调用 `skill.resource.read.ant3.skills.development` 读取 inventory 和 `web.read` 读取公开网页。默认 Worker 的授权目录包含 `browser`、`computer_use`，不包含旧的 `read`、`bash` 等工具名。渐进加载 `tool_load` 固定名未变，由可选 `progressive-tools` 服务启用，默认 Worker 直接提供完整的授权目录，因此本次常规 Run 未执行该入口。
- ACP 通过 Arche `gpt-6-luna` 执行 Run `f4921bad903b43d6b7e3c5bb01bb8198`，实际通过 `ant3_colony_environment` 调用点分名称。首次历史检索将检索词误作 project 过滤条件，返回空结果；补跑 Run `bf2a576765ee4d18b9ffccc0aac0284a` 明确项目路径及检索词，`knowledge.search` 返回索引条目，`history.lookup` 返回 `MAPLE-4831`，两次 ACP Run 均完成。这也记录了后续参数语义治理的实际案例。
- Operator MCP stdio 的只读目录 11 项、写权限目录 20 项均采用 `operator.*`。`operator.preset.list` 正常返回 Preset，旧名 `snapshot` 返回 JSON-RPC `-32602`。内置 Harness Doctor 通过。
- App 同步 `apps/macos-rust/src/chat.rs`、`apps/ios/Ant3/Runtime/Activity.swift` 和 `apps/ios/Ant3/Workshop/TimelineView.swift` 的工具事件及审批展示。App 原生 Cargo 全工作区锁定检查通过，macOS Debug 包构建通过，iOS 改动文件 Swift 语法解析通过。当前机器只有 Command Line Tools，完整 iOS Xcode 构建、安装及客户端界面验收待补。远程 Worker 与权限路由验收纳入阶段 4。

### 阶段 4 · 同步能力目录、权限和 Preset

同步检查以下文件和路径。

- `plugins/orchestrators/ant3-core/src/tools/access.rs`
- `plugins/orchestrators/ant3-core/src/scheduling/routing.rs`
- `crates/ant3-platform/src/scheduling/routing.rs`
- `crates/ant3-platform/src/scheduling/leases.rs`
- `crates/ant3-platform/src/scheduling/selfselect.rs`
- `crates/ant3-platform/src/scheduling/board/`
- `crates/ant3-platform/src/control/presets/`
- `crates/ant3-plugin-api/src/permissions.rs`
- `crates/ant3-plugin-api/src/execution.rs`
- `crates/ant3-platform/src/worker_runtime.rs`
- `crates/ant3-worker/src/remote.rs`

重点处理 `required_tools`、`remote_allowed`、Preset 工具锁、Queen/Worker 权限、临时工作区工具和设备能力摘要。退出条件是本地 Run、远程 Run、Preset 路由和管理能力列表对同一工具使用同一名称。

#### 阶段 4 实施范围（2026-12-24）

| 责任 | 包和文件 | 实施结果 |
| --- | --- | --- |
| 工作工具目录 | `ant3-worker/src/tool_assembly/mod.rs`、`factories.rs` | `native_work_tool_specs` 从实际插件工厂取得 ToolSpec，不启动插件。管理端和路由使用同一个可用目录；Python 文件工具、桌面工具按执行设备实际支持情况出现。Core 工具由 Core 插件的实际能力定义和 `RunTools` 过滤。 |
| 工具组与权限 | `ant3-plugin-api/src/execution.rs`、`permissions.rs`；`ant3-core/src/roles.rs`、`tools/access.rs` | canonical 名称映射到已有设置组 ID，权限上限与审批使用实际工具名。Artifact 发布和读取按写、读组过滤；Knowledge、History 受读组约束；Skill 资源读取按已加载技能的授权范围。Queen 的 Artifact 读取限制保留。 |
| Preset 和自选池 | `ant3-platform/src/control/presets/{mod,config}.rs`；`ant3-storage/src/repositories/{presets,selfselect}.rs`、`runs/startup.rs` | 新实例及管理目录使用当前组织能力锁，拒绝重复或未知工具组。自选蚁池在配置保存、启动和扫池时同步 model、agent、agent_only、tools、tool_groups、skills，忙碌实例保留已有 Run 快照，空闲时应用最新选择。认领事务核对候选快照与 ready 状态，防止在检查与认领之间使用过期权限。 |
| 任务路由与认领 | `ant3-core/src/protocol/board.rs`、`scheduling/routing.rs`；`ant3-platform/src/scheduling/{routing,selfselect,leases}.rs`、`board/mod.rs` | `required_tools` 只接受合法 canonical 名称且要求唯一。分类、预分配、自选、认领及 Native Run 实际装配后均校验必要能力；无运行时的工具不能使 Preset 成为合格候选。新增文件查找、精确补丁、文档预览、Workspace 和上下文等可声明的本地能力。 |
| Native / ACP 上下文 | `ant3-worker/src/runner.rs`、`acp_host.rs`、`tool_assembly/{context,grants}.rs` | 读取同一个 Preset 过滤 Knowledge、History。ACP `execution.profile.tools` 如实列出 Ant³ 提供的上下文工具，其他外部执行器自带工具仍由外部执行器协议管理。 |
| 远程 Run / 临时工作区 | `ant3-platform/src/worker_runtime.rs`、`scheduling/leases.rs`；`ant3-worker/src/remote.rs`、`tool_assembly/local.rs`；`ant3-server/src/api/worker.rs`；`ant3-storage/src/repositories/runs/claims.rs` | 阶段 4 的临时工作区允许清单包含 `file.read`、`file.write`、`file.edit`、`shell.run`，后续扩展见本节补充；以 Core 的同一清单检查。远程启动直接检查实际保存的 `required_tools`，要求 FullAccess 与任务对应的权限。远程 Core 工具取远程清单、角色和 Run 策略的交集。仅 origin Preset 授权写组时提供 `workspace.temporary.publish`，每次实际调用仍由 Host 检查。远程 `execution.profile` 记录授权名称，工具事件保留同一名称。agent_only 的实例不进入远程 native 候选。 |
| 管理端和设备目录 | `ant3-server/src/api/handlers.rs`、`api/workshop/capabilities.rs`；`ant3-core/src/workshop/dispatch.rs` | `tool_options` 增加每个设置组的实际 `tools`，`supported` 来自插件目录。Workshop 设备报告默认 Worker 的 canonical `tools` 和可提供的 `temporary_workspace_tools`。自动设备路由支持 `requirements.required_tools` 作为设备筛选条件；子任务 `required_tools` 仍由 Core 持久化和验收。 |

`read`、`write`、`edit`、`bash` 等设置分类 ID 沿用，模型工具目录和回执使用阶段 3 的 canonical 名称。`external` 权限仍约束外部 Agent 和有状态交互，公共网页读取与搜索由 Web 工具组和审批模式控制。阶段 5 继续处理业务参数、Runtime 引用及来源自动登记。

#### 阶段 4 验收记录

- 原生 Cargo 全工作区检查、严格 Clippy、离线 Quickstart、依赖与 Storage 边界检查通过。macOS 与 Linux x86_64 均构建成功。
- 在没有 Python 文件运行时的独立 Mac daemon 中，`tool_options` 将 visual、documents_read、analysis、media、export、image_create 显示为不支持。启用临时 Python 运行时后，对应 canonical 工具出现在目录中。真实 Board Run `1d9ebc1268e74036b1c2c7272753e338` 调用 `data.analyze` 统计 JSON 文件，返回 total=10、mean=5。之前模型将内联 JSON 传给文件路径参数，返回 `file_unavailable_or_too_large`，随后使用真实文件成功。
- Native Direct Run `ebaf1fa3233b42cbab230fe5845bb1ae`（Worker，read）、`1cb9076835d5402d8f4b7891388ca514`（Queen，write）、`9709220a4fe044a9aead30573adb90a2`（Soldier，read+web）均完成；实际观察 Worker 读取、Queen 写入 `QUEEN-4`、Soldier 检索来源。各组外的工具未进入模型目录。全组开启但角色写、Shell、external 权限关闭的 Run `7da790cb89a7403c9df14dab9b34ee7e` 的目录不含写、Shell、浏览器或桌面工具。
- Preset API 拒绝重复工具组和作为组 ID 的 `file.read`（400 `invalid_preset_tools`）；新发布的 `stage4-lock-probe@1.0.0` 组织锁列出六个 canonical Workspace 工具。Board `ae3d8164cce948d38e1b7f7a915c290c` 的 `file.find` 子任务 `2e6059d3c21b4b50b7ffbba54d1d0f3a` 完成，`document.preview` 子任务 `7d1ffea298434112a62b3218ffe993ea` 在无文件运行时环境保持未路由。
- ACP Arche `gpt-6-luna` 的 Run `f2caac7d0b0244d4a6dba3820998b17c` 在关闭 read 组后没有暴露 Knowledge/History。开启 read 组的 Run `064cab816693469c98f287d8995591aa` 的 profile 列出 `knowledge.search`、`history.lookup`，实际 MCP 返回索引文件和历史验证码 `OAK-4444`。
- 配对 Gateway 远程 Worker Run `8bed32c14133464ca4f22ee55f78a5ea` 实际远程认领并返回 37×41=1517。
- 使用 Mac 和开发机 code-neo 的两个独立 daemon 建立真实 Tailnet Workshop。Linux peer 目录列出 canonical 临时工作区工具且不包含 macOS `computer_use`。自动设备路由拒绝旧 `read`（400 `invalid_workshop_requirements`），Linux+`computer_use` 返回 503 `workshop_capability_unavailable`，`document.preview` 将任务 `c802b26ec24649808a905e4df8aabd50` 路由到拥有文件运行时的 Mac，任务完成。
- 跨设备临时工作区 Run `14752920713c4078b1a7e1dd853b1eb7` 在 Linux 实际执行 `file.write`、`file.edit`、`file.read`，并从临时工作区发布成果文件。Mac 通过 Artifact API 读回 `S4-REMOTE-C`，制品 `dd28faaf08644a86bf368902f6111b6d` 校验通过。同一根任务 `35831e9dd3124a0c9d3a1b8a52e2e0c4` 完成，其中一个远程认领在没有提交工具副作用时重新排队，由 Mac 完成。
- 自选池回归发现旧实例的工具组之前只在创建时确定，导致关闭 write 后旧 Worker 仍能获得发布能力。修复后使用同一个工作坊数据库重启，16 个 ready Worker 的快照均为当前 read、bash 两组；运行中再次修改组后，ready 快照同步更新。最终 Board `acab0449de6f4f5d87088ca220d28197` 三个 shell 子任务全部完成，其中 Linux 远程 Run `0b91d181cce7405bb0c37ec787d8202b` 的目录只有所需 `shell.run` 和允许的 Core 工具，且发布权限已关闭。Shell 回执 exit_code=0，结果返回 `S4-SHELL-1`。先前 Run `83dadfa7cc444266a39df4a465121840` 曾在成功收到 Shell 回执后因远程执行未完成而按既有不确定结果机制标记 interrupted；上述独立补跑成功。

- 在同一自选池中进一步验证 `agent_only=true`、`agent.executor=arche` 同步至 16 个 ready Worker，恢复 Native 配置后全部回到布尔 false 并清除 executor。最终版本关闭 visual 组时，自动设备路由要求 `document.preview` 得到 503；开启 visual 且禁用全部技能后，任务 `8d6c20286a5a424381df07054878a55d` 完成。Run `8c4e58ec49d149b68785402425031549` 的实际目录含 `document.preview`、Core 协作工具，未包含关闭的发布、日程和自定义技能管理能力。App 原生 Cargo 锁定工作区检查通过。

#### 文件搜索与临时工作区基础工具补充（2026-12-24）

临时工作区（Temporary Workspace）采用直接改名，工具、设备能力和远程协议统一使用新名称。Worker 类型为 `TemporaryWorkspace`，成果发布工具为 `workspace.temporary.publish`。设备能力字段为 `temporary_workspace_v1` 和 `temporary_workspace_tools`，远程 Assignment 字段为 `temporary_workspace_publish`，远程认领操作为 `offer_temporary_workspace`。

- `plugins/tools/ant3-filesystem/src/search.rs` 使用 `regex`、`globset` 与 `ignore`（ripgrep 生态的 Rust 库）完成文本匹配、路径 Glob 和 `.gitignore` 遍历。`file.grep` 的 `query` 默认仍为字面文本，`regex=true` 开启正则，`ignore_case=true` 忽略大小写；`file.grep` 和 `file.find` 均接受 `glob`，`file.find` 可以仅提供 Glob。无斜杠的 Glob 匹配任意层级文件名，带斜杠的 Glob 相对于 `path`。`respect_gitignore` 默认为 true，可设 false 查询被忽略文件，与 `include_generated` 独立。保留游标分页、行号、字节列号、上下文和搜索预算。
- `plugins/orchestrators/ant3-core/src/protocol/board.rs` 的 `PORTABLE_TOOLS` 新增 `file.patch`、`file.find`、`file.grep`、`workspace.file.list`；Board 工具描述与设备能力目录由同一清单派生。
- `crates/ant3-worker/src/tool_assembly/local.rs` 在远程临时工作区装配所声明的基础工具。`plugins/tools/ant3-workspace/src/lib.rs` 提供同名 `workspace.file.list` 的临时工作区实现，与本地工作区共享目录分页逻辑。现有任务授权、FullAccess 与禁止外部 workdir 的边界保持有效。

- 隔离 daemon（端口 `58448`）使用 Arche `gpt-6-luna` 验收，Direct Run `59f9416f008b4fa7a89942f8adc2a99b` 完成十次工具调用：三页正则忽略大小写搜索无重复，Glob 只返回预期文件，保留字面搜索，非法正则与 Glob 分别返回 `invalid_search_pattern` / `invalid_search_glob`，目录读取成功。Run `420c173f8196498baf287396805a3f23` 验证默认忽略规则仅返回两个匹配文件，关闭 `.gitignore` 后四个，同时包含生成目录后五个；精确目录查找及默认大小写匹配成功。首次 Direct Run 使用不适用的 `workdir` 示例导致 `invalid_workspace_path`，改为该模式的工作区相对路径后完成。

### 阶段 5 · 拆分模型参数和 Runtime 引用

先移除 Shell 的 `track_paths` 模型字段，由 Runtime 计算工作区变更。再将 Workspace 的双模式写入拆成 `workspace.file.write` 和 `workspace.artifact.import`。

网页读取成功后由 Runtime 产生 `source_ref`，来源登记、知识收割、Board Note 和交付引用都使用该对象。模型不再复制 digest、内部路径或跨 Run ID。

退出条件是普通调用只包含模型必须决定的业务参数，作用域、调用关联、幂等键和引用状态由 Host 注入或解析。

#### 阶段 5 实施范围（2026-12-24）

| 包与目录 | 改动 |
| --- | --- |
| `ant3-plugin-api/src/tool.rs`、`ant3-harness/src/engine.rs`、`ant3-plugin-host/src/lib.rs`、`ant3-worker/src/tool_assembly/local.rs`、`ant3-server/src/api/worker.rs` | Context 携带真实 Call ID。业务操作键根据调用来源、交付事件、Call ID 和工具名称生成；注册目录仍由 Worker 组装。业务版本和稳定对象名称保留。 |
| `ant3-core/src/tools/{board,notes,messaging}.rs`、`ant3-automation/src/lib.rs`、`ant3-workspace/src/lib.rs` | 模型参数移除内部操作键，包括消息工具曾称作 `key` 的幂等字段。Board Note 的业务 `key` 和 `expected_revision` 保留，计划和技能的业务 ID/版本保留。 |
| `ant3-shell/src/`、`ant3-worker/src/workspaces/changes.rs`、`ant3-worker/src/{acp_host,tool_assembly/hosts}.rs`、`ant3-acp/src/lib.rs` | Shell 与 ACP 自动观察默认工作区前后快照，排除临时文件、依赖目录、符号链接；每个快照最多 4096 个目录项和 64 MiB，单文件最多 8 MiB。过大、读取失败及宿主内重叠写入记录跟踪失败。命令执行不依赖模型申报路径。 |
| `ant3-workspace/src/lib.rs`、`ant3-plugin-api/src/{execution,permissions}.rs`、`ant3-core/src/protocol/board.rs`、`ant3-worker/src/tool_assembly/grants.rs` | `workspace.file.write` 创建或按版本替换文本；`workspace.artifact.import` 复制可读的完成快照至默认工作区新路径，独立写权限、审批及必要工具目录。 |
| `ant3-search/src/{lib,web/mod}.rs`、`ant3-browser/src/lib.rs`、`ant3-platform/src/sources.rs`、`ant3-storage/src/repositories/web_pages.rs` | 可读原文自动登记，`source_ref` 是 Run、URL、原始快照摘要形成的不可变标识（`src_` 加 32 位十六进制字符串）；`search_ref` 独立表示检索快照。再次读取依据当前 Run 的记录解析引用，拒绝伪造或跨 Run 引用。公共 Browser 的无既有 Cookie 同源访问在取得正文时生成证据引用。 |
| `ant3-core/src/notes.rs`、`ant3-platform/src/scheduling/notes.rs`、`scheduling/board/{delivery,handoff}.rs`、`colony_knowledge/harvest.rs`、`scheduling/audit.rs` | `source_refs` 可用于笔记和交付回执，Storage 仅从当前 Run 已完成的可信工具回执解析 URL，笔记保留正文与来源链接。知识收割从相应冻结报告中的引用与原文引用句共同校验。现有 Trace key 与 Artifact ID 分别经 Root 和可读快照权限校验。 |

文件修改仍需提供实际业务版本 `expected_digest`，笔记和技能修改仍需 `expected_revision`，因为并发覆盖决策由调用方决定。读取网页的快照一致性改由 `source_ref` 处理。源目录的自动登记表示读到正文，不代表验证网页陈述。完整回执及副作用分类仍由阶段 6 统一。

#### 阶段 5 真实验收（2026-12-24）

使用独立数据目录、独立临时工作区和端口 `58435`，由 Arche Responses Provider 的 `gpt-6-luna` 执行真实 Board 任务。全部验收均经 Server API 和实际 Run、Session、文件、知识接口读回。原生 Cargo 工作区检查、严格 Clippy、离线 Quickstart、依赖与 Storage 边界、生成索引及 App 锁定工作区检查通过。

| 验收项 | 实际结果 |
| --- | --- |
| 模型工具 Schema | 实际 Session 请求中 `shell.run`、`shell.start` 无 `track_paths`；`core.note.save` 只要求 `key`、`body`、`expected_revision`；`workspace.file.write` 只要求 `path`、`content`；新 `workspace.artifact.import` 只要求 `artifact_id`、`path`。`schedule.change`、`skill.save`、`core.board.progress` 和 `core.message.send` 无内部操作键。网页请求在模型可见内容中移除 digest 字段。 |
| Shell 自动变更 | Run `c9b2b9bbafdb42c59dadfadaed838a9f` 先创建 `phase5-shell.txt` 再覆盖，两个 Shell 调用 exit_code=0；Workspace 历史有两条记录，第二条保存旧摘要与新摘要。外部临时目录操作实际成功，未进入默认工作区版本记录。 |
| 后台 Shell | Run `0e2a89a429a049048a7b908bfecc3075` 通过 `shell.start` 与 `shell.session` 确认退出码 0，`file.read` 回读实际内容，Workspace 历史有 `phase5-background.txt` 新增记录。 |
| Workspace 文本和制品 | Run `c9b2b9bbafdb42c59dadfadaed838a9f` 写入并发布 `ARTIFACT-5`，制品 `b176cf6b9319421383a02b837fff94bd`。独立根 Run `fd074239468b4f46a7bab86449326955` 越权导入返回 `workspace_artifact_out_of_scope`、目标未创建；同一任务续作 Run `b5f5036b1fe241f3ab441c8d9e3259f9` 使用新工具成功导入，读回内容与摘要一致。 |
| 网页引用和登记 | Run `b782450a61014330a83522ba821ed8c1` 首次 `web.read` 生成 `src_1b819e8dee4e3983eb3f904b34a04778`，第二次显式使用同一 `source_ref` 查找原文，`found=true`、`reuse_scope=run`、`source_registration=already_registered`，两次调用均成功。跨 Run 引用 Run `d7e2d2db04ce48d689e1dc9bd8113d89` 实际返回 `invalid_source_reference`。 |
| 搜索快照 | Run `d751739cdb2a4bb7957934d0d531d76c` 两次 `web.search` 使用同一 `search_ref`，第二次 `reuse_scope=run`。 |
| 笔记、交付与 Browser | Run `e0d61afd32dd450f8e9bb7bc7cf2a260` 成功调用 `core.note.save`（revision 1）和 `core.delivery.submit`，两次宿主均解析到 `https://example.com/`。Browser Run `149e6cbf0d5d4c3590e3db6729a30608` 公开同源访问 HTTP 200，自动取得 `source_ref` 并成功用于笔记。 |
| 知识收割 | Run `c00525c26bba44c68080deafa250d5e0` 读取公开原文，独立审查 Run `43249c8ff34b47ffa900f1726f539dba` 通过 `core.audit.submit` 提交引用、精确引文与 `known` 候选；知识接口读回 Example Domain 记录，状态 `known`、来源 URL 和引文相符，来源 Run 与原执行一致。 |
| 日程与技能 | Run `13b9165e963748a4b7feaf835fc02cf5` 创建并取消隔离提醒，技能保存版本 1、读回版本 1。取消后按 ID 查询日程返回 `schedule_not_found`，活动列表不再显示该项。 |

首轮网页 Run `01a2549ecc15493dbed670bbc9e0b247` 发现静态短正文被旧的动态页面推测标记需要渲染，模型将原始摘要误写为引用。修复后按实际提取是否为空判断需要渲染，缩短证据标识并从新模型请求投影移除内部 digest。最终显式引用验收两次合法调用均成功，原始输入和返回仍保存在执行记录中。ACP Host 的自动快照契约已同步及编译验证，独立 ACP 运行和协议验收纳入阶段 7；本机 iOS 完整构建仍需 Xcode。

### 阶段 6 · 统一回执、事件和持久化

修改公共错误和回执契约，再同步以下层。

- `crates/ant3-plugin-api/src/tool.rs`
- `plugins/harnesses/ant3-harness/src/engine.rs`
- `crates/ant3-worker/src/workspaces/changes.rs`
- `crates/ant3-platform/src/collaboration/chat_execution.rs`
- `crates/ant3-platform/src/colony_knowledge/harvest.rs`
- `crates/ant3-storage/migrations/sqlite/tool_executions.sql`
- `crates/ant3-storage/src/repositories/events.rs`
- `crates/ant3-storage/src/repositories/interaction.rs`
- `crates/ant3-storage/src/repositories/demand.rs`
- `crates/ant3-storage/src/repositories/web_pages.rs`
- `crates/ant3-storage/src/repositories/telemetry_export.rs`

统一记录字段、错误字段、作用域、是否启动、实际副作用、重试建议和引用状态。迁移期间保留旧事件的读取能力，新的事件只写 canonical 名称。

#### 阶段 6 实施与验收（2026-12-24）

- `ant3-plugin-api/src/tool{,_receipt}.rs` 定义结构化回执。`ant3-harness` 将同一份回执记录到会话、Run 报告及工具完成事件，三个模型协议的请求构造器把它交给下一轮模型。观察者耗时单独保留在事件度量中。
- `ant3-worker/src/tool_assembly/{grants,hosts}.rs` 区分审批拒绝与文件版本冲突。`ant3-shell` 在进程实际启动时记录该事实，默认工作区的变更观察以实际发现的文件变化为证据，退出码、超时和已确认变更可以同时存在。
- `ant3-platform/src/collaboration/{chat,chat_execution}.rs` 提供历史回执与可展开详情。Storage 更新 `tool_executions` 只读视图、任务状态和研究证据查询；视图在启动事务中刷新，沿用原事件与 schema 版本。`ant3-telemetry` 与 `scripts/tool-usage.py` 优先消费新回执字段。
- 远程 Worker 在本地模型请求使用同一回执。Host 仅持久化远程临时工作区的有界结果摘要，跨设备传输没有提供启动或副作用证据时记录 `unknown`。真实配对链路与 ACP 外部工具的协议验收仍属阶段 7。

在端口 `58471` 的隔离 Server 上，使用 Arche `gpt-6-luna` 执行以下 Run。对 18 次调用逐项比对 Run 报告、原始事件及 SQLite 视图，并从 Board 历史核对结构化及展开回执。旧版本创建的隔离数据库经启动刷新了只读视图，技能视图仍可查询。

| 场景 | Run | 结果 |
| --- | --- | --- |
| 文件版本冲突、非法超时参数、写入成功、写入后退出 7 | `9f82d4ae5ce34c3ab7fbf74f19e1d990` | 版本冲突要求读取新版本，非法参数命令未启动且无文件；退出 7 的回执仍确认已有变更并要求检查影响。 |
| 命令写入后超时 | `e4ef1c05d08e424f80f451bc6470848b` | 命令启动，文件实际存在，回执为 `command_timeout`、`effect=committed`，Run 标记 `interrupted`。 |
| 人工拒绝 Shell 调用 | `4849cdebbcec46a287fa837ab28baafb` | `approval_denied`、`command_started=false`、`effect=none`、`retry=do_not_retry`，目标文件不存在。 |
| 无可观察文件变更的 Shell 返回及超时 | `2bbf23bdbcc34c4f81d20416781daa81` | 成功返回的命令报告 `possible`，超时的命令报告 `unknown`。 |
| Board 历史与网页引用 | `930376e0f0524e44bcadb8f2cae699de`、`a6cc7098f9b141238e881920d3a7d215` | 拉取公开原文并生成 Run 范围引用；同一 Run 二次读取返回相同引用、`reuse_scope=run` 和 `already_registered`。 |
| Board 失败状态 | `1c9df51b9b794c90966ef1308d20f65a` | 文件缺失的工具回执投影到任务交互状态，保留错误码、执行状态及重试建议。 |

### 阶段 7 · 迁移 MCP、ACP 和远程入口

`plugins/integrations/ant3-mcp` 负责外部 MCP 工具的发现、命名和调用。`crates/ant3-cli/src/mcp.rs` 继续负责 Operator MCP 的 stdio 入口，管理工具和 Agent Run 工具保持两个目录。

同步检查：

- `plugins/integrations/ant3-mcp/src/{external.rs,mcp.rs,lib.rs}`
- `plugins/harnesses/ant3-acp/src/`
- `crates/ant3-server/src/api/worker.rs`
- `crates/ant3-server/src/api/workshop/`
- `crates/ant3-cli/src/{mcp.rs,client.rs,main.rs,commands.rs,debug.rs}`

退出条件是外部 MCP、ACP、远程 Worker 和 Operator MCP 都能协商工具目录，并且不会把传输 Connector 当成模型工具。

#### 阶段 7 实施与验收（2026-12-24）

| 入口 | 责任与行为 |
| --- | --- |
| 外部 MCP | `plugins/integrations/ant3-mcp/src/external.rs` 通过官方 `rmcp` 协商 MCP 版本并分页发现工具，调用宿主显式授予 `mcp.<server>.<tool>`。发现有页数、工具数和时间预算，外部结果和错误经结构化回执返回。远端读写提示用于声明意图，无法证明实际副作用。 |
| Operator MCP | `crates/ant3-cli/src/mcp.rs` 持有 `operator.*` 工具目录、读写授权和本机 HTTP 调用，`ant3-mcp/src/mcp.rs` 负责 SDK stdio 生命周期与版本协商。默认只读目录包含 11 项，`--allow-write` 目录包含 20 项。 |
| ACP | `ant3-acp/src/{lib,transport}.rs` 验证 ACP v1 和服务器传输能力，记录实际下发的桥接目录。续作使用执行器返回的完整 Session ID 进行 `session/load`，同时为新 Run 重新绑定工具和审批上下文。`ant3-worker/src/tool_assembly/context.rs` 只导出该 Run 授权的 Knowledge/History，MCP Bridge 记录 canonical 工具事件及阶段 6 回执。外部 ACP 工具按 provider 给出的 server 与 tool 展示其实际命名空间。 |
| Gateway、Workshop 与 Connector | `ant3-worker/src/remote.rs` 定义 Worker 协议 v1 和工具目录。`ant3-server` 在发出租约前核对版本及临时工作区目录，Worker 在开始执行前校验 Assignment 并确认本地已有所需工具。跨设备只回传摘要、结构化执行事实和发布制品标识。`ant3-plugin-host` 校验 Connector 只提供设备传输能力。 |

实际验收使用隔离 daemon、官方 Codex ACP `2.12.0` 和 Arche `gpt-6-luna`，跨设备使用 Mac 与开发机 `code-neo` 的隔离 Tailnet Workshop：

- 外部 MCP 客户端经 stdio 与官方文件系统 Server 协商 `2026-07-28`，发现 18 项工具。Plugin Host 单独授权 `mcp.stage7-filesystem.read_text_file`，读回 `stage7-external-mcp-maple-923`，停止插件后调用被拒绝。
- Operator MCP 通过官方生命周期完成 `2026-07-28` 发现和 `2025-11-25` 初始化。默认目录只暴露 11 项查询；写目录包含 20 项。实际通过 `operator.fleet.create` 创建隔离 fleet，`operator.operation.read` 核对操作 `bafa89d7c2b746f0857963427f7b9c89` 完成。
- ACP Board Run `4792ebfa12784103818435674e0b21d8` 通过 HTTP Bridge 成功调用 `knowledge.search`，通过另一个真实文件系统 MCP Server 读回同一标记。后续 Board Run `5f935f0e908f408f88dd63dfae7d4650` 的工具回执归属新 Run。两次在同一实例上的 Direct Run `be4f5bd7eb9b44a2b672c9f5bd5608c7`、`01ef1d821fbe4fb9998922a159b0a210` 读回标记，第二次 `resumed=true`，执行器 Session ID 一致。
- Gateway `worker join` 实际从 Linux 配对到 Mac，认证状态为 `accepted`，Host 收到 Worker v1 的 `Claim` 轮询。Workshop 的真实对端版本 `99` 和只声明 `operator.snapshot` 的临时工作区目录分别被拒绝为 `worker_protocol_unsupported` 和 `worker_tool_catalog_mismatch`，HTTP 均为 409。
- Workshop 根任务 `7de9c00aa25a4879b9e79020bf983d78` 完成。子任务在 Linux Worker Run `17263435ad3e450a9b1ba3e845fa3319` 使用协议 v1 运行。Mac 收到 `file.write`、`file.grep`、`workspace.file.list`、`workspace.temporary.publish` 的结构化回执，并通过 Artifact API 读回制品 `d1e7f19338104f7f9641337e232269d3` 中的 `STAGE7-PORTABLE-913`。文件写入与制品发布均报告 `effect=committed`。

### 阶段 8 · 更新 Prompt、Skill、文档和客户端

同步更新 Worker Prompt、Harness Prompt、Core Prompt、Skill manifest、Skill guide、Preset 示例、工具文档、能力文档和 App 展示。工具活动展示统一消费 `execution.tool_*` 事件中的 canonical 名称，不再在 Platform UI 代码里维护旧名称分支。

macOS 和 iOS 客户端只消费稳定的 Server API、运行事件和 Artifact 引用，不参与工具组装。客户端协议变化时单独验收 App，内核工具改动不直接把插件实现移进 App 仓库。

#### 阶段 8 实施与验收（2026-12-24）

| 责任 | 实施结果 |
| --- | --- |
| `ant3-harness`、`ant3-worker`、`ant3-core` | Native 请求加入 `harness.tools.receipt_guidance.v1`，按 `outcome`、`execution`、`effect` 和 `retry` 解释回执。Worker 同步文件版本、临时工作区发布提示，Core 让子任务按自己的授权目录调用工具，交接使用当前 Run 的 `source_refs`。 |
| `ant3-skill-development`、`ant3-skill-collaboration` | 文件管理说明 Glob、忽略规则与游标，验证工作流登记 `file.read` 和 `shell.run`，程序运行及协作指引统一使用对应工具和回执状态。 |
| `ant3-cli/examples` 与入口文档 | Preset 示例可直接继承内置 `worker-ant@1.0.0`，固定 Workspace 组织包和 Artifact 引用。文档给出实际可用的 Operator MCP、Server API 与查询入口。 |
| `ant3-platform` 与 macOS、iOS App | 历史展示直接下发 `presentation.tool_name`，按实际 canonical 名称取图标，执行回执仍与输入参数、返回结果一起展开。投影版本更新为 2，iOS 可在联网后按版本原位刷新已有缓存。 |

- 配置 Arche `gpt-6-luna` 的隔离 Server 上，Board Run `028be04e22064e3a8af0c6d07f76f360` 依次调用 `skill_load`、`skill.dev.read`、`file.find` 和 `file.grep`。两种搜索都只命中 `report.md`，忽略规则排除了包含相同文本的 `ignored.md`。历史接口返回 canonical `tool_name`、执行回执及投影版本 2。
- 发布 `topic-inspector@1.0.0` 示例并创建实例。Direct Run `e58e92ef401740e6bea23b671eb2ead5` 加载 `verification` 后只调用一次 `shell.run`。命令退出 7，回执报告 `effect=committed` 与 `retry=inspect_effects`，模型读回实际文件后报告结果。Session 中的实际模型输入包含新回执指引。
- 使用真实历史响应运行 iOS Action 解码代码，核对 `skill.dev.read` 和 `file.grep` 的调用合并、名称、图标和执行回执段，以及英文标题。Swift 语法和本地化资源校验通过，本机缺少完整 Xcode，整包构建与设备安装尚待验收。

### 阶段 9 · 模型适配和真实推广

在 `plugins/models/ant3-models/src/` 检查所有 Provider 的 ToolSpec 编码、严格 schema、工具调用 ID 和错误解码。使用 Arche `gpt-6-luna` 以及低、中、高能力模型分别执行真实任务，记录首轮合法率、自动修正率、最终成功率和未知副作用率。

验收入口使用真实 Server API、独立数据目录和临时工作区。仓库不保留测试代码。

#### 阶段 9 实施与验收（2026-12-24）

| 包与目录 | 实施结果 |
| --- | --- |
| `ant3-models` 的 `src/wire.rs`、`src/openai_responses/` | 只有各层对象封闭、字段全部必填且使用支持的 Schema 关键字时才启用 `strict`。带可选字段的 ToolSpec 原样发送。未完成的函数调用不下发。 |
| `ant3-models` 的 `src/openai_compatible/`、`src/anthropic/` | Chat Completions 在返回工具结果时一并回传供应商要求的 `reasoning_content`。Messages 收集流式 thinking 签名，回传原块与 `tool_use_id`，依据回执设置 `is_error`，并为工具调用和正文预留输出预算。 |
| `ant3-models` 的 `src/errors.rs`、`src/streaming.rs` | 三种协议统一校验参数为 JSON 对象、调用 ID 非空。SSE 中已知的错误类型映射为对应的供应商状态码，`"error": null` 作为普通数据处理。 |
| `ant3-harness` 的 `src/engine.rs`、`src/prompts.rs` | 参数解码失败、缺失 ID 或在当前会话重复的 ID 会在存储和派发工具前拒绝整个回复。三类错误共用一次模型重生成机会，拒绝原因和重试决定记录为 `execution.model_response_rejected`。 |

四个模型通过 Arche 接入隔离 Server，每个模型执行搜索和版本化编辑两个正常任务，以及一个专门制造过期摘要冲突的任务。搜索用 `skill_load`、`file.find` 和 `file.grep` 核对 Glob、大小写与默认忽略规则。编辑用 `file.read` 获取摘要，提交一次修改后读回。验收按 Server 回执、持久事件和文件实际字节计分。

| 模型 | 协议 | 首次调用合法 | 冲突自主恢复 | 业务成功 | 未知副作用 |
| --- | --- | --- | --- | --- | --- |
| `deepseek-v4-flash` | Chat Completions | 2/2 | 1/1 | 3/3 | 0/10 |
| `claude-sonnet-5-5` | Anthropic Messages | 2/2 | 1/1 | 3/3 | 0/10 |
| `claude-opus-5-5` | Anthropic Messages | 2/2 | 1/1 | 3/3 | 0/10 |
| `gpt-6-luna` | OpenAI Responses | 2/2 | 1/1 | 3/3 | 0/10 |
| 合计 | 三种协议 | 8/8 | 4/4 | 12/12 | 0/40 |

首调指标去掉四次预设错误的首调。四次冲突均返回 `edit_conflict`、`execution=not_started`、`effect=none` 和 `retry=safe_after_refresh`，随后重读、单次提交和读回均成功。业务成功和未知副作用两列包含这四个恢复任务。

| 模型 | 搜索 Run | 版本化编辑 Run | 冲突恢复 Run |
| --- | --- | --- | --- |
| Flash | `5eea587f41c24ed5b15b4e2c9a433570` | `85369763d19746a597a917b1ac0e0278` | `2bfc7ac42acf4ea1938636e2a476dd2b` |
| Sonnet | `5109ac04e4a94eeab5b3d4faaa0fc6d5` | `1907fda24b4341fba6f6e18d1f6da377` | `17d8822e4d224983a09aa88b7392d079` |
| Opus | `06eb0c7b31c24e41be27152d39cba2a5` | `1839914134cf46c098846b3a90e9f59c` | `b34b154f742a4a139db2a0208cb61845` |
| Luna | `22a94edd49234a568bfc5dea4c3f522e` | `053030a2973241428d5aa8b89e1487d9` | `d09aa5d895464d4ba76dec191e7ef384` |

- 请求观测核对了上述 12 个任务和 Flash 额外只读探针的 52 次供应商请求，均返回 HTTP 200。39 次带工具回执的续轮中，调用 ID 与结果 ID 全部配对。Luna 请求中 `skill_load` 为 `strict:true`，可选字段较多的 `file.find` 为 `strict:false`。Flash 续轮带回 `reasoning_content`，两组 Anthropic 冲突均回传 `is_error:true`。
- Flash 只读探针 `2b474d70a5f44c92b22eaa76c48a77dd` 尝试诱发数组参数，模型直接生成了合法对象。真实样本中未观察到畸形参数或缺失、重复 ID 的重生成，也未捕获 Anthropic 的可回放 thinking 签名。对应分支完成代码审查，真实供应商复现待补。
- Luna 超时探针 `1837eacd3e0648e1ac8bc9fa6449e6c0` 只调用一次 `shell.run`，在一秒期限内启动并超时。回执记录 `command_started=true`、`effect=unknown`、`retry=inspect_effects`，Run 进入 `interrupted`，模型准确报告回执。受控探针不计入矩阵。
- 本地 3B 服务在模型发现时不可达。Flash、Sonnet、Opus 作为速度优先、均衡和高档样本，Luna 为基准。每个场景每个模型运行一次，任务提示包含工具和关键参数，只能比较这一组任务的实际表现。

### 阶段 10 · 删除旧协议和收尾

执行全仓旧名称扫描，重点覆盖源码、Preset、Storage 查询、事件投影、Prompt、Skill、文档、MCP 和客户端。可改名工具的旧名称只留在阶段 0 基线和历史证据中。清理旧字段和旧事件分支后，代码、远程设备和 App API 只使用目标名称，四个固定入口继续使用原名称。

#### 阶段 10 实施与验收（2026-12-24）

| 包与目录 | 交付行为 |
| --- | --- |
| `ant3-plugin-api`、`ant3-platform`、`ant3-server`、macOS 与 iOS Preset 设置 | 执行配置只接受 `tool_groups`，目录直接列出实际工具和设备支持状态。Schema 47 将既有分类选择展开为等效工具组，保留已有显式选择和空数组。 |
| `ant3-harness`、`ant3-mcp`、`ant3-storage`、`ant3-telemetry` | `execution.tool_started`、`execution.tool_progress` 和 `execution.tool_completed` 统一从 `data.call` 读取身份。状态、错误、退出码和引用使用 `data.receipt`。旧开始事件在升级事务中整理结构，已有名称、参数和序号保留。已有日程和技能命令的幂等作用域随同迁移。 |
| `ant3-platform` 的来源、审查与历史投影，macOS 与 iOS 时间线 | 只有成功回执的来源引用可用于快照复用和证据登记。聊天投影版本为 3，App 使用 `tool_name` 或镜像事件的实际调用名。缺少结构化回执的历史完成事件保留原始结果，状态记为 `unknown`。 |
| `ant3-filesystem`、当前工具文档与架构索引 | `file.edit` 只接受 `old_text` 和 `new_text`。旧工具名由阶段 0 基线、历史运行证据和数据库迁移输入记录。设置组 ID、技能 ID 和组织包 ID 仍各自独立。固定入口为 `tool_load`、`skill_load`、`browser`、`computer_use`。 |

- 用阶段 9 的实际 Server 写入旧版 Preset、实例、工具活动和两条已完成的技能及日程命令，用同一数据目录启动阶段 10。12 条工具事件的名称、参数、序号与时间保留，两条命令的幂等键、指纹和响应保留。旧 `read` 与 `bash` 选择迁入 9 个等效工具组，核对了 Preset 设置、Fleet 和实例快照。Server 对旧 `tools` 请求返回 422，对 `tool_groups` 请求正常保存。
- Arche `gpt-6-luna` 的 Board Run `2e9cf5e5ef5148f78dd4a77728262ff3` 通过 `skill_load`、`file.write`、`file.read` 写入并读回文件。历史 API 返回三次调用的真实名称、输入、返回和回执，SQLite 视图将每次开始与完成配对。独立 Run `1a17cee207454ec08d3289a496f32bd2` 用旧驼峰编辑字段得到 `invalid_arguments`，原文件字节保持一致。
- 同一 Run `fbaadac35aae491e97ee1009d176af2a` 两次 `web.read` 得到相同摘要和 `source_ref`，第二次报告 `reuse_scope=run` 与 `already_registered`。
- Operator MCP 的只读和写入模式分别发现 11 项和 20 项 `operator.*`，实际调用 `operator.snapshot` 成功，旧 `snapshot` 调用返回 JSON-RPC `-32602`。官方 Codex ACP 通过 MCP Bridge 执行 `knowledge.search`，Run `cf8a7cbad1c94273a65140c79136e196` 记录了配对的开始事件和成功回执。该验收在本机代理设置下显式为环回桥接配置了 `NO_PROXY`。
- Gateway 的隔离 Worker 配对通过并完成协议 v1 的 `Claim` 轮询。此次使用同机独立进程，跨物理设备的任务分派和 Artifact 回传证据见阶段 7。macOS Rust 检查和 iOS Swift 语法检查通过，本机 Command Line Tools 环境缺完整 Xcode。


## 8. 建议的观测指标

下面是全量工具改造的观测口径，不能用模型最终回复中的“完成”替代结构化事件。

| 指标 | 定义 |
| --- | --- |
| 首轮合法调用率 | Run 中第一个工具调用没有契约错误的比例 |
| 契约错误率 | 工具调用中返回参数、权限、引用或作用域错误的比例 |
| 自主修正率 | 收到可恢复错误后，模型在不需要人工介入的情况下完成正确重试的比例 |
| 业务成功率 | 任务达到实际业务完成状态的比例 |
| 未知副作用率 | 工具结果无法判定是否产生副作用的比例 |
| 伪造引用拒绝率 | 未观察、跨 Run 或过期引用被正确拒绝的比例 |
| 过度参数率 | 普通调用携带不必要内部字段的比例 |
| 目录漂移数 | ToolSpec、Preset、权限、Storage、Prompt、Skill、MCP 或 App 中出现未登记名称的数量 |
| 远程目录一致率 | 本地 Run、远程 Worker、ACP 和 MCP 看到同一 canonical 名称的比例 |

## 9. 需要逐项确认的设计决策

1. `platform.colony_environment.search` 和 `platform.imported_history.lookup` 是否按本稿拆成 Knowledge 与 Memory 两个插件包。
2. Workspace package 描述是否移动到 `ant3-workspace`，Platform 只保留组织包注册和业务 Host。
3. Core、Workspace、Filesystem、Shell、Web 的 canonical 名称是否采用本稿映射。
4. `information_source_record` 是否改为 `web.read` 成功后的 Runtime 自动登记。
5. `workspace.artifact.import` 是否作为第一批新增入口。
6. `source_ref` 是否使用 Run 作用域，是否需要支持跨 Run 的持久化来源引用。
7. 所有运行入口直接使用目标名称，Server、MCP、Worker 和 App 都不注册旧名称。
8. Operator MCP 工具是否继续由 CLI 维护目录，`ant3-mcp` 只负责协议和外部工具集成。
9. 首批真实验收是否覆盖来源登记、Board Note、Shell 工作区、Workspace Artifact、远程 Worker 和 Operator MCP。

## 10. 当前结论

工具治理的边界需要按职责拆开。

- 具体模型工具和工具 schema 归插件。
- 工具契约归 `ant3-plugin-api`。
- 工具生命周期和授权归 `ant3-plugin-host`。
- 按 Run 选工具和组装工具归 `ant3-worker`。
- Core 工具的业务命令映射归 `ant3-platform`。
- 持久化、工具回执和历史查询归 `ant3-storage`。
- HTTP、Daemon、Gateway、Link、SSH 和远程调用入口归 `ant3-server`。
- Operator MCP 的进程入口归 `ant3-cli`，协议集成归 `plugins/integrations/ant3-mcp`。
- 模型协议中的 ToolSpec 编码归 `plugins/models/ant3-models`。
- 工具执行循环归 `plugins/harnesses/ant3-harness`。

最先需要物理收拢的是 Worker 中的知识和历史工具定义，以及 Platform 中脱离工具插件的 Workspace package 描述。最先需要改名的是 Core、Workspace、Filesystem、Shell、Web 和来源工具。最先需要新增的模型入口只有 `workspace.artifact.import`。其余候选能力先由 Runtime 上下文、结构化引用和自动登记解决，避免扩大工具目录。
