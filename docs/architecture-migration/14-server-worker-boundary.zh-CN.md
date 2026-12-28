# 阶段 14 · Server / Worker 边界优化记录

状态为进行中，本文记录阶段 14 中独立于 Storage、配置 precedence 和 ACP daemon 验收的 Server / Worker 调整。

## 2026-12-23 · Platform → Worker 依赖反转

本轮完成了阶段 5 反向依赖清理的第一批。`ant3-worker` 已移除对 `ant3-platform` 的 Cargo 依赖。Worker 现在只接受 `ant3_worker::Host`，其能力由 Worker 自有的 `WorkerHost` 契约声明。Platform 在 `src/worker_host.rs` 为自己的 `Store` 提供实现，Server 在 daemon 装配时创建一次 Host 并注入 Worker、索引器、标题生成器、工作区路由和远程 Workshop transport。

随后 Server 已移除对 `ant3-worker` 的直接 Cargo 依赖。ACP executor、Host、Remote protocol、Cancellations、MCP bridge 和 self-check 均通过 `ant3-platform::worker_runtime` 暴露，Server 只保留 HTTP、Link、ACP 配置和 daemon composition。

Workshop remote tool 的 Core 插件注册、Root-scoped capability 过滤和授权视图也已移到 `worker_runtime::workshop_tools`。Server worker handler 只保留请求校验、lease 归一化、传输回执和 HTTP 响应适配。

模型服务发现、模型目录与限制发现和连接探测也已移到 `worker_runtime::discover_model_service`、`worker_runtime::discover_model_service_catalog` 与 `worker_runtime::test_model_service`。Server 只负责 HTTP 输入与响应映射。

SSH transport provider 的装配此前曾位于 `worker_runtime::transport_providers`，现已随 Link 和 SSH crate 合并迁入 `ant3_server::link::transport`。Server Gateway 负责共享监听及转发。Platform 已移除 SSH 依赖，Server 在 ssh feature 下直接调用 Plugin Host 授权内置 Connector。

Server 侧的 `CancellationToken`、`Context`、`ToolSpec` 和 `SessionStore` 已改用 Plugin API 或 Platform runtime facade，`ant3-server` 不再直接依赖 `ant3-harness`。Harness 仍保留执行后端和 Session 实现的所有权，HTTP 层只使用稳定的工具与会话契约。

Workshop 的 Board、mirror、dispatch、checkpoint、records、delivery 和 transfer 协议类型现在通过 `ant3-platform::collaboration::workshop` facade 暴露。Server 不再直接依赖 `ant3-core`，Core 仍拥有这些纯协作实现，Platform 负责将其作为控制面协议边界提供给 HTTP/transport 适配层。

```mermaid
flowchart LR
    Server["ant3-server\nHTTP / Link / daemon composition"] --> Platform["ant3-platform\ncontrol plane / Store"]
    Platform --> Worker["ant3-worker\nWorkerHost implementation + runtime"]
    Worker --> Plugins["Plugin Host / Harness / tool plugins"]
    Platform --> Storage["ant3-storage\ntyped repositories"]
```

`WorkerHost` 只传递已批准执行所需的类型化操作，包括 lease、Run dispatch/settlement、Board 只读投影、工作区授权、ACP 审批、记忆查询、模型选择、Core 插件、执行事件和能量结算。当前组合契约已经拆成 `ExecutionHost`、`OrchestrationHost`、`WorkspaceHost`、`BoardHost`、`MemoryHost`、`WebHost`、`ApprovalHost`、`LeaseHost`、`TitleHost` 和 `ColonyHost`，Worker 通过 `WorkerHost` 组合边界使用它们。Worker 内部不再导入 Platform 的 Store、Workspace 或控制面模块。`ant3-server` 仍保留 `Store` 以处理 HTTP 业务和控制面路由，Worker 入口使用 `App.worker_host`。

Worker loop、Colony Environment indexer 和 Board title generator 的启动包装位于 `crates/ant3-platform/src/worker_runtime.rs`。Server 只调用这些 Platform runtime entry，不再直接决定 Worker loop 的生命周期。

Workspace 页面、临时工作区能力、远程执行、Colony folder indexing 和 Harness self-check 也通过同一文件的 Platform entry 暴露。Server 保留协议类型和 ACP executor 装配，Worker 的具体 Workspace/Remote/临时工作区实现不再出现在 Server handler 的调用点。

本批仍是迁移中的宿主契约收口。Host 方法按 Run、workspace、Board、ACP、memory 和 title 等域继续拆分，Server 的 Workshop 业务搬迁、Platform 的具体工具工厂消除和阶段 14 真实 daemon 矩阵不在本批伪装成已完成。

## 本轮调整

远程 Worker 的执行循环已经从 `crates/ant3-server/src/remote_worker.rs` 移到 `crates/ant3-worker/src/remote.rs`。Worker 现在拥有以下内容：

- 远程 Worker 的 `Operation`、`Assignment` 和 `Outcome` 协议类型
- 统一的 `RemoteTransport` 调用接口
- lease 启动、续租、取消、停滞检测和最终结算
- 远程模型循环、Board 工具调用、临时工作区工具和交付物发布
- 远程执行结果到 `Outcome` 的转换

Server 继续拥有以下内容：

- Gateway 连接和 Worker pairing
- Workshop Peer 的 HTTP 传输
- 远程 Worker RPC 的 HTTP 状态转换和授权丢失判断
- `ant3-server` 的配置、状态和 CLI 入口

Server 通过 `Transport` 实现 Worker 的 `RemoteTransport`。Gateway 和 Workshop 只提供传输能力，执行循环不再依赖 Server 的模块路径。

Workshop 的能力投影和镜像同步已拆到 `api/workshop/capabilities.rs` 与 `api/workshop/sync.rs`。主文件保留路由、认证、Peer transport、dispatch 和 relay 适配。

阶段 2 已补齐 Board 发布调用边界。Workshop dispatch 和 relay 通过 `handlers::publish_board` 调用无 HTTP 的发布业务入口，避免在 Server 内部再次构造 Axum Request。阶段 2 的 Server transport 收口已完成，Workshop 决策规则后续归入 Core / distributed 收口阶段。

```mermaid
flowchart LR
    Server["ant3-server\nGateway / pairing / HTTP transport"] --> Adapter["RemoteTransport\nGateway 或 Workshop adapter"]
    Adapter --> Worker["ant3-worker::remote\nclaim / execute / renew / settle"]
    Worker --> Harness["HarnessBackend"]
    Worker --> Tools["Temporary Workspace / authorized tools"]
    Worker --> Host["WorkerHost\nlease / board / receipt operations"]
    Host --> Platform["ant3-platform Store adapter"]
    Platform --> Storage["ant3-storage"]
```

## 依赖变化

`ant3-server` 只直接装配 `ant3-platform`。Platform runtime 负责注入 Worker Host、启动 Worker 和提供远程执行入口。远程执行实现由 Worker 提供，Server 不再定义执行模型循环，也不再直接组织远程工具调用、工作区临时目录和 Run 结算流程。

这段记录的是本批次提交时的范围。后续阶段已经完成 Platform 的 SQL、SQLite 类型、裸事务和 Storage Repository 边界，并完成 SSH 正反向隧道验收。当前仍开放的项目是设备网络切换和多设备运行矩阵。

## 验证

以下检查已通过：

```text
/opt/homebrew/bin/cargo check --locked --workspace --all-targets
/opt/homebrew/bin/cargo clippy --locked --workspace --all-targets -- -D warnings
```

构建仅保留 vendored Obscura 中已有的未使用依赖警告，没有新增 Rust 编译或 Clippy 错误。
