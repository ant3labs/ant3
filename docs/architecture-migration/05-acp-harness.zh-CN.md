# 阶段 5：ACP 统一接入

状态：**当前代码批次完成，遗留验收延期**

本阶段把外部 Codex、Claude Code、Gemini CLI 等 ACP Agent 作为 Harness 插件接入。Worker 保留运行调度、授权工具、工作区和 Storage 资源，ACP 插件负责 ACP v1 stdio 会话、JSON-RPC 帧、模型选择、会话句柄、取消、权限请求和执行时间线。

## 目标落点

```text
plugins/harnesses/
├── ant3-harness/       # 原生单 Agent Harness
└── ant3-acp/           # ACP Client / 外部 Agent Harness 适配器
```

`ant3-acp` 依赖 `ant3-harness` 的通用执行类型、`ant3-platform` 的已授权 Store 能力、`ant3-mcp` 的只读 MCP Bridge，以及 Plugin API/Host。它不依赖 `ant3-worker`，因此不会形成 Worker 与 ACP 插件的依赖环。

## 已完成的迁移

| 内容 | 新位置 | 责任 |
| --- | --- | --- |
| `AcpExecutors`、`AcpSource`、`SelectedRequest` | `plugins/harnesses/ant3-acp/src/lib.rs` | 执行器注册、快照、选择与 Harness 工具入口 |
| ACP stdio JSON-RPC | `plugins/harnesses/ant3-acp/src/transport.rs` | `initialize`、认证、`session/new`、`session/prompt`、配置模型、取消和权限请求 |
| 活动时间线 | `plugins/harnesses/ant3-acp/src/timeline.rs` | ACP update、文本增量、请求、结果和失败事件 |
| 外部环境 MCP | `crates/ant3-worker/src/acp_host.rs` | Host 将已授权的目录索引和导入历史以 MCP Bridge 提供给外部 Agent |
| 工作区变更跟踪 | `crates/ant3-worker/src/acp_host.rs` + `crates/ant3-worker/src/workspaces/changes.rs` | Host 注入 ACP 会话声明的文件变更和临时目录 |
| 子进程组回收 | `plugins/harnesses/ant3-acp/src/process.rs` | Unix process group 与 Windows Job Object 的生命周期 |

Worker 现在通过 `ant3_acp::AcpHarnessBackend` 实现统一的 `HarnessBackend`。`AcpExecutors`、`AcpSource` 和 `approve` 仍由 Worker 用于注册、路由和授权。原 `crates/ant3-worker/src/acp/` 已删除，ACP 专用常量也从 Worker limits 移除。原生 Harness 主动委派外部 ACP 的工具已移除，外部 ACP 只作为用户选择的整次 Run Harness 后端存在。

## 统一执行路径

```mermaid
flowchart LR
    W[ant3-worker\nRun 调度 / 授权 / Store] --> H{Harness 选择}
    H --> N[ant3-harness\nNativeHarnessBackend]
    H --> A[ant3-acp\nAcpHarnessBackend]
    A --> P[外部 ACP Agent\nCodex / Claude Code / Gemini CLI]
    A --> B[ant3-mcp\n只读 MCP Bridge]
    A --> T[ant3-platform Store\n审批 / 事件 / 工作区变更]
    N --> S[SessionStore]
    P --> R[统一 Run 回执]
    N --> R
    R --> W
    style N fill:#eaf5f0,stroke:#137464
    style A fill:#fff3e8,stroke:#b55c2e
    style P fill:#eef4f8,stroke:#366489
```

Ant³ 作为 ACP Client 时，插件驱动外部执行器。需要向外部执行器提供已授权的只读宿主能力时，插件启动 MCP Bridge 并把 Bridge 地址交给 ACP Agent。MCP 仍是能力暴露和服务集成协议，ACP 仍是 Agent 会话协议。

## 当前边界

- ACP 插件不领取 Run Lease、不创建实例、不提交业务状态，也不直接访问 SQLite。
- 外部进程使用当前 daemon 用户和显式继承的环境变量，工作区与临时目录由插件注入。
- `ant3-worker` 继续负责把 `Store`、工作区路径、Preset 选择和审批模式传入插件，并通过同一个 `HarnessRequest` 调用原生与 ACP 后端。
- ACP 的工作区跟踪和上下文 MCP 装配已经改为 Host 注入。`ant3-acp` 只依赖 `AcpHost`、`AcpContextProvider`、`AcpWorkspaceProvider` 和 `AcpWorkspaceChange`，不再包含 `colony_memory.rs` 或 `workspace/changes.rs`。Worker 在 [acp_host.rs](../../crates/ant3-worker/src/acp_host.rs) 中把 Storage-backed 工作区变更跟踪、目录索引、导入历史和 MCP Bridge 装配成 Provider，再传给 ACP Harness。

## 真实 daemon 验收记录

本轮使用现有 macOS Ant³ 数据目录启动新构建的 daemon，监听 `127.0.0.1:7345`。没有创建新的产品数据目录。ACP smoke executor 使用独立的进程配置和一个最小 ACP v1 stdio 适配器，未调用外部模型或第三方服务。

| 检查项 | 结果 | 证据 |
| --- | --- | --- |
| daemon 健康 | 通过 | `GET /health` 返回 `200` 和 `{"status":"ok","product":"Ant³","stage":"kernel-preview"}` |
| direct Run 进入 ACP 后端 | 通过 | Run `a34f14a2f1174f2ea15723de1942fa3a` 状态 `completed`，报告含 `harness_backend=ant3-acp`、`executor=fake` 和 `stop_reason=end_turn` |
| ACP 文本返回 | 通过 | 同一 Run 报告含 `output=ACP OK: ...`，`output_truncated=false` |
| ACP 失败结算 | 代码路径通过，真实失败请求未单独注入 | `AcpHarnessBackend::execute` 的错误直接返回 Worker，Run 由统一 Lease 结算逻辑标记失败 |
| 原生 Harness 取消 | 通过，ACP 取消待验 | Board Run `b3d7a3a117cb4d8dad1786a8acea882f` 被取消后，任务结果为 `error.code=cancelled`，状态为 `cancelled` |
| Board ACP 执行 | 未完成 | 现有数据库中已有大量 `worker-ant` 实例，任务路由选中了历史 `worker-ant` 快照，执行档案为 `harness_backend=ant3-harness`，没有把该次任务强行改派给 ACP |
| ACP 权限审批 | 未完成 | smoke executor 没有发起 `session/request_permission`，本轮未伪造审批结果 |
| ACP 时间线 | 部分通过 | ACP 文本结果和 `stop_reason` 已回到统一报告，独立的事件游标核对还需下一轮完成 |

隔离数据库启动还发现一个初始 schema 漂移并已修复。`schema.sql` 原先没有创建 `presets.retired`，而内置 Preset 种子已经依赖该列。补齐后，全新数据库可以完成 daemon 启动、模型服务保存、ACP Preset 发布、配置和 Fleet 创建。任务发布在最终 `task()` 回执投影阶段仍返回 `storage_sqlite_1`，说明 Board 回执查询还存在另一处初始 schema 或 SQL 投影不一致，任务板 ACP、审批和事件时间线验收暂时停在该处。

验收过程中创建的 `stage5-acp-smoke` Preset/Fleet 属于现有数据库中的运行态记录。由于数据库中存在一个会在 daemon 恢复时重新出现的同名活动 Fleet，停止 daemon 后保留了这些记录，没有直接修改 SQLite 删除它们。正式验收应使用隔离数据目录并在获得该目录授权后运行，避免污染用户的既有数据库。

## 下一步

1. 用独立 `--data-dir`、`--port` 启动 daemon，验证直接执行、任务板 Run、取消、恢复、审批和 ACP 文本时间线。
2. 修复全新数据库下 `task()` 回执投影的 `storage_sqlite_1`，再完成任务板 ACP、权限审批和事件时间线验收。

按迁移安排，阶段 5 的全新数据库 Board 投影、真实 ACP 审批、取消、事件游标、失败结算和跨 Run 会话恢复留待后续处理。阶段 6 整理工具目录时，已将路由器的执行器可用性输入改为注册 ACP 执行器 ID 集合，解除原先对委派工具参数 schema 的依赖。
