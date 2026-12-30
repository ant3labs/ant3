# Server / Platform / Worker 最终形态与串行迁移节奏

本文是 Server、Platform、Worker 三个宿主 crate 的专项边界文件。它描述目标形态、当前偏差和后续串行阶段，供每次开始下一步前确认范围。编号是本专项的阶段编号，不替代 `docs/architecture-migration/README.zh-CN.md` 中的全局迁移阶段 0 到 15。

## 1. 三个 crate 在最终形态中的位置

### 组件名称与运行进程

| 名称 | 含义 |
| --- | --- |
| Platform（`ant3-platform`） | 平台控制面，负责应用状态、执行申请和编排。可以用「Ant³ Platform 服务」指代对外提供完整平台能力的运行实例。 |
| Server（`ant3-server`） | 平台服务的对外接入和装配层。App 的业务请求经 Server HTTP API 进入 Platform，Rust 客户端通过 `ant3_server::contracts` 共享服务契约。 |
| daemon | 平台服务的后台运行实例，装配 Server、Platform、Worker、Storage 及所选插件。`ant3_server::Daemon` 是该运行实例的 Rust 生命周期句柄。 |

当前 macOS 从 `.app` 正常启动时，GUI 进程通过用户登录会话的 launchd 作业 `com.ant3labs.macos.daemon` 启动后台进程。作业标签由 Mac App Bundle ID 加 `.daemon` 派生，内置及独立内核模式共用。内置模式复用 App 可执行文件，独立模式使用独立内核可执行文件，均以 `--app-daemon` 参数进入服务模式，调用 `ant3_server::start_with_desktop_preferences` 启动 HTTP Server 和平台运行时。GUI 退出后，该进程可继续运行。CLI 的 `ant3 up` 也可独立装配此服务。桌面开发模式还支持进程内嵌入，在这种模式下 `Daemon` 句柄管理的是进程内服务。

从 App 的视角，连接目标统一称为 Server，本机和远端遵循相同的服务协议。描述平台整体能力时使用 Platform，描述后台运行及启停时使用 daemon。后续可评估将运行实例的命名统一为 Platform 服务，本阶段沿用现有 crate、Rust 类型、命令和 launchd 标识。

```mermaid
flowchart TB
    Client["macOS / iOS / CLI / MCP Client"] --> Server["ant3-server\nHTTP daemon / auth / transport"]
    Server --> Platform["ant3-platform\n本机控制面 / 应用编排"]
    Platform --> Worker["ant3-worker\n执行运行时"]
    Platform --> Core["ant3-core plugin\noptional swarm orchestration"]
    Platform --> Storage["ant3-storage\ntyped repositories"]
    Server --> Link["Server::link\ndevice protocol / connector / transport"]
    Worker --> Host["ant3-plugin-host\nrun-scoped capability set"]
    Host --> Plugins["Harness / Model / Tool plugins"]
    Core -. typed host operations .-> Platform
    Server -. Platform runtime entry only .-> Platform
    style Server fill:#eaf2f8,stroke:#35627d
    style Platform fill:#eef6e9,stroke:#537a3c
    style Worker fill:#fff1e7,stroke:#a8431b
    style Storage fill:#f1edf8,stroke:#6c4d8e
    style Core fill:#fff7dc,stroke:#a87919,stroke-dasharray:7 5
```

### `ant3-server`

Server 是外部入口和 daemon 装配层。它接收 App、未来 Web、CLI、MCP 等请求，完成认证、授权入口、请求解析、响应编码、事件流、设备连接和进程生命周期管理，然后把应用操作交给 Platform。

Server 不拥有任务板状态转换、Fleet 调度、Run 执行循环、工具实现、Workshop 冲突裁决或 SQLite 查询。Server 通过 Platform runtime entry 使用 Worker 能力，业务请求不得绕过 Platform 直接进入 Worker。

目标目录树如下：

```text
crates/ant3-server/
├── src/
│   ├── lib.rs                         # daemon 公共装配入口
│   ├── bootstrap.rs                   # 进程、监听器、依赖注入、关闭流程
│   ├── contracts.rs                   # HTTP 与设备协议的请求/响应类型
│   ├── api/
│   │   ├── mod.rs                     # App 状态、错误和中间件
│   │   ├── routes.rs                  # 路由表与 body limit
│   │   ├── auth.rs                    # token、pairing、权限入口
│   │   ├── handlers.rs                # Platform facade 的 HTTP 适配
│   │   ├── status.rs                  # health、capabilities、diagnostics
│   │   ├── streams.rs                 # SSE、事件流和断线续读
│   │   └── worker.rs                  # Worker transport endpoint 适配
│   ├── gateway/
│   │   ├── access.rs                  # 共享访问凭证入口
│   │   ├── listener.rs                # Gateway 认证和转发
│   │   └── catalog.rs                 # 路由目录存储适配
│   ├── link/                          # Connectors、配对与路由
│   │   ├── client.rs
│   │   ├── routes.rs
│   │   └── transport/                 # TransportProvider 装配与 SSH 隧道
│   ├── adapters/
│   │   ├── acp.rs                    # ACP 配置与 daemon 适配
│   │   ├── workshop.rs               # Workshop HTTP / SSE / relay 适配
│   │   └── device.rs                 # Link Connector 适配
│   └── limits.rs                     # HTTP 入口限制
└── Cargo.toml
```

当前 `api/workshop.rs` 里仍有 Workshop 成员管理、提案、投票、分块、交付和活动同步等业务。最终形态会把这些决策交给 Core 或 `ant3-distributed`，Server 只保留网络请求和协议转换。

### `ant3-platform`

Platform 是本机 daemon 的控制面和应用编排层。它把 Server 传入的用户请求转成执行申请，管理设备配置、Preset、Fleet、审批、Run 投影、工作区授权、交付物引用和应用事件，再调度 Worker 执行已批准的 Run，并向 Core 提供类型化宿主操作。

Platform 不拥有 HTTP 路由、外部 ACP 会话、具体工具实现或设备网络传输。SQLite 访问由 Storage Repository 提供，Platform 只使用 Repository 的类型化方法。Platform 保留控制面业务规则，不能为了切断依赖而退化成空壳 facade。

目标目录树如下：

```text
crates/ant3-platform/
├── src/
│   ├── lib.rs                         # 控制面公共入口
│   ├── application/                   # 现有业务实现按应用域拆分
│   │   ├── sessions.rs                # 对话与历史投影
│   │   ├── executions.rs              # ExecutionRequest、Run 提交与回执
│   │   ├── profiles.rs                # 设备、工作区和 Harness 配置
│   │   ├── approvals.rs               # 用户审批与权限决定
│   │   ├── artifacts.rs                # 交付物和不可变引用
│   │   ├── events.rs                  # 已提交事件的宿主投影
│   │   └── settings.rs                # 配置解析和凭据引用
│   ├── control/
│   │   ├── presets.rs                 # Preset 发布与版本约束
│   │   ├── fleets.rs                  # Fleet 接纳和资源计划
│   │   └── lifecycle.rs               # 实例生命周期和排空
│   ├── execution/
│   │   ├── dispatch.rs                # 调用 Worker 执行已批准的 Run
│   │   ├── requests.rs                # 执行申请和能力协商
│   │   ├── runs.rs                    # Run 状态服务
│   │   ├── leases.rs                  # 执行租约服务
│   │   └── recovery.rs                # 宿主级恢复入口
│   ├── workspace/
│   │   ├── authorization.rs           # 工作区授权范围
│   │   ├── artifacts.rs               # 文件交付授权
│   │   └── changes.rs                 # 变更记录接口
│   ├── core_host.rs                   # CoreHost 到 facade 的适配
│   └── limits.rs                      # 应用控制面限制
└── Cargo.toml
```

当前 `scheduling/board/`、`collaboration/`、`colony_knowledge/` 和 `workspaces/` 仍承载控制面业务规则，但持久化读写已经通过 `ant3-storage` 的 typed Repository 完成。最终目录中的 `execution/` 和 `facade/` 是对外稳定边界，历史模块仍会按域拆分后逐步隐藏或删除。

### `ant3-worker`

Worker 是执行设备运行时。它接收 Platform 已批准的 Run，绑定设备、工作区、权限、租约和 HarnessBackend，装配本次授权的插件，驱动模型循环，处理取消、恢复、超时和回执，再把执行结果返回给 Platform。

Worker 不决定任务如何拆分、Fleet 如何扩缩容、Workshop 如何投票、Core 是否启用，也不直接拥有任务板业务规则。Worker 不应反向依赖 Platform 的控制面内部模块。

目标目录树如下：

```text
crates/ant3-worker/
├── src/
│   ├── lib.rs                         # Worker runtime 装配入口
│   ├── scheduler.rs                  # 领取 Run、并发和关闭排空
│   ├── execution/
│   │   ├── runner.rs                 # 单 Run 执行入口
│   │   ├── remote.rs                 # RemoteTransport 与远程 Run
│   │   ├── recovery.rs               # 执行恢复和结果对账
│   │   ├── cancellation.rs           # 取消传播
│   │   └── heartbeat.rs              # lease heartbeat
│   ├── harness/
│   │   ├── selection.rs              # HarnessBackend 选择
│   │   ├── native.rs                 # Native Harness 适配
│   │   └── acp.rs                    # ACP Harness 适配
│   ├── capabilities/
│   │   ├── catalog.rs                # Host 注入的插件目录
│   │   ├── authorization.rs          # Run 级能力授权
│   │   └── tools.rs                  # Harness Tool 视图
│   ├── workspace/
│   │   ├── temporary_workspace.rs                # 临时工作区
│   │   ├── changes.rs                # 工作区变更跟踪
│   │   └── delivery.rs               # 交付操作调用
│   ├── resources/
│   │   ├── process.rs                # 子进程生命周期
│   │   ├── isolation.rs              # 工作区和系统隔离
│   │   └── limits.rs                 # 并发和资源限制
│   ├── acp_host.rs                   # Host 注入 ACP 上下文
│   └── tool_hosts.rs                 # 插件 Host trait 实现
└── Cargo.toml
```

当前 `scheduler.rs` 已不再触发 Fleet、消息、Board 审查和 Core reconciliation，控制面 tick 已由 Platform 启动。ACP 审批、时间线和默认模型已经改为 `AcpHost` 注入，运行时 Preset 解析和 Colony Environment 扫描契约已移出 Platform 私有模块。`ant3-worker` 已移除对 `ant3-platform` 的 Cargo 依赖，`ant3-server` 也已移除对 `ant3-worker`、`ant3-core` 和 `ant3-harness` 的直接 Cargo 依赖。Platform 通过 `src/worker_host.rs` 实现 Worker 的组合式 `WorkerHost` 契约，内部按 Execution、Workspace、Board、Memory、Web、Approval、Lease、Title 和 Colony 分域，Server 在 daemon 装配时注入 `App.worker_host`。Worker loop、Workspace 页面、临时工作区能力、远程执行、ACP executor、Harness self-check、模型探测、Workshop remote authorization 的 Server 调用点已经统一经过 `worker_runtime.rs`。设备互联及 SSH 装配统一归 Server 的 `gateway`、`link` 模块，Server 在 ssh feature 下直接使用 Plugin Host 完成 Connector 授权。Platform 已移除 SSH 依赖。Server 通过 `ant3-platform::collaboration::workshop` 使用 Core 的纯 Workshop 协议 facade，未直接依赖 Core 实现。宿主级插件目录已建立，剩余工作是完善 daemon 级生命周期和统一运行矩阵。

## 2. 三者之间允许的调用关系

| 调用方 | 允许调用 | 不能直接拥有 |
| --- | --- | --- |
| Server | Platform 应用入口、Link、外部协议适配、daemon 装配 | Board 业务规则、Run 执行循环、工具实现、SQL、绕过 Platform 的 Worker 业务调用 |
| Platform | Storage typed repositories、Worker runtime、CoreHost、Models 的类型化服务 | HTTP、Axum、设备传输、裸 SQLite、具体工具工厂 |
| Worker | Plugin Host、HarnessBackend、工作区 Provider、Storage 的类型化执行状态接口 | HTTP 路由、Platform 控制面规则、Fleet 业务决策、Workshop 投票、裸 SQL |
| Core plugin | Plugin API、宿主注入的 CoreHost | SQLite、HTTP、Worker 调度器、具体网络传输 |
| Storage | SQLite、DDL、Repository、迁移 | HTTP、Harness、工具实现、业务编排 |

依赖方向固定为：

```text
Server ──> Platform ──> Worker ──> Plugin Host ──> Plugins
   │            │
   ├── gateway / link / transport（Server 内部）
   ├───────────> Plugin Host（SSH Connector 授权）
   │            ├────────> Storage repositories
   │            └────────> Core Host / Core plugin
   └── daemon composition only
```

这里的 `Platform ──> Worker` 是最终的控制面到执行面的方向。Server 不直接引用 Worker 的启动类型，daemon 通过 Platform runtime entry 完成注入和启动，HTTP handler 不得深入 Worker 内部。这个方向已经成为当前 Cargo 依赖图，不能通过再建一个 `ant3-execution-api` 包把问题隐藏起来。`ant3-plugin-api` 继续只承载插件契约，不充当应用层总线。

## 3. 当前状态与目标差距

| 区域 | 当前状态 | 目标状态 |
| --- | --- | --- |
| Server Workshop | `api/workshop.rs` 仍包含提案、投票、同步和交付业务 | Server 只保留 HTTP、SSE、认证和 transport 适配 |
| Server Remote Worker | 执行循环已移入 `ant3-worker::remote` | 保持 transport 适配，继续缩小 Server 业务调用面 |
| Worker Scheduler | 已不再启动控制面 tick，仍负责 claim、dispatch、heartbeat、执行和结算 | Platform 启动并拥有控制面 tick，Worker 只负责执行资源 |
| Worker Plugin Assembly | Worker 通过 Host 的进程级工厂目录取得插件，并为每个 Run 创建授权实例 | Host 维护宿主级插件目录，Worker 请求 Run 级授权能力 |
| Platform Board | Platform 提供 Board / Workshop 的 typed host operations，纯协议模块由 Core 提供，部分 Workshop 决策仍待继续收口 | Core 拥有协作策略，Platform 提供 typed host operations |
| Platform Storage | SQL、SQLite 类型和裸事务已清零 | 所有持久化读写经 Storage Repository，当前边界已满足 |
| Platform API | Server 仍直接使用部分历史模块 | Server 逐步改为调用 Platform 的应用入口，避免继续新增 facade 套层 |
| Distributed Workshop | `ant3-distributed` 只有隔离契约 | 作为独立研发线实现，完成后再接入 Core |

## 4. 串行阶段清单

每个阶段单独提交和验收。默认只推进当前阶段，下一阶段由用户明确开始。阶段 1 到 6 是本专项的主要顺序，阶段 7 和 8 是收口阶段。

| 阶段 | 名称 | 工作范围 | 产出 | 状态 |
| --- | --- | --- | --- | --- |
| 1 | 边界冻结 | 固定本文件中的最终目录树、允许依赖和禁止职责 | 文档、边界清单、扫描口径 | **本轮完成** |
| 2 | Server 传输收口 | 清理 Server 中剩余的远程执行、Workshop 业务和跨层内部调用 | Server adapter、Platform facade 调用点 | **已完成**。Remote execution、Workshop sync、dispatch/relay 的 HTTP 反向调用已收口 |
| 3 | Worker 调度收口 | 把 Fleet、消息、审查、Core reconciliation 从 Worker scheduler 移到 Platform/Core tick，并收尾 Storage 迁移残留 | Worker 只保留 claim、execute、heartbeat、recovery | **代码边界已完成**。控制面 tick 已由 Platform 启动，Storage 直接 SQL 边界已清零 |
| 4 | Platform 应用编排收口 | 把现有 Platform 业务入口按 sessions、executions、profiles、approvals、artifacts、events 分域，直接复用现有实现，Server 逐步改调用入口 | Platform 保留控制面规则并调度 Worker | **主要代码收口完成，保留运行矩阵验收** |
| 5 | Worker 反向依赖清理 | 按 Run、workspace、preset、memory、ACP、board tool 分域，把 Worker 对 Platform 内部模块的调用迁到 Worker、Storage 或既有插件契约 | Platform 可以调用 Worker，Worker 不再调用 Platform 内部模块 | **代码边界完成，保留运行矩阵验收**。`WorkerHost` 已按域拆分，`ant3-worker → ant3-platform` 和 `ant3-server → ant3-worker` 均已清零 |
| 6 | Core / Workshop 收口 | 将 Board 协作策略、Workshop 决策和收敛规则归入 Core，Server 保留协议适配 | CoreHost、Workshop adapter、Core 工具契约 | **协议 facade 已建立，Workshop 业务规则仍按 Core / distributed 计划继续收口** |
| 7 | Storage 边界完成 | 按域清理 Platform 的 SQL、SQLite 类型和裸事务 | Platform 只调用 typed Repository | **代码边界已完成**。真实 daemon 回归仍纳入阶段 14 运行矩阵 |
| 8 | 统一运行验收 | 验证 Direct Run、Core Run、ACP Run、CLI、MCP、设备连接和失败恢复 | daemon 验收矩阵、health、回执和产物记录 | 依赖阶段 2 到 7 |

### 阶段 2 的当前切片

阶段 2 已完成远程执行循环迁移：

```text
crates/ant3-worker/src/remote.rs
    Operation / Assignment / Outcome
    RemoteTransport
    remote execute loop

crates/ant3-server/src/remote_worker.rs
    Gateway Connector
    Workshop Peer transport
    RPC / authorization adapter
```

本轮又完成 Workshop 同步域拆分：

```text
crates/ant3-server/src/api/workshop/capabilities.rs
    本机能力快照和能力投影

crates/ant3-server/src/api/workshop/sync.rs
    records 合并
    Cursor / Snapshot
    Peer mirror 拉取
    增量同步响应
```

`api/workshop.rs` 的跨设备 Worker 轮询与容量调度已迁至 `crates/ant3-platform/src/collaboration/workshop/remote_scheduler.rs`，`api/workshop/dispatch.rs` 的设备选择、多数派投票、交付结算与恢复编排已迁至 `crates/ant3-platform/src/collaboration/workshop/dispatch_orchestrator.rs`，Fleet reconciliation 的补位与状态流转判定已迁至 `crates/ant3-platform/src/control/fleets.rs` 并由 Storage 事务回调保证原子提交；Server 仅保留路由、认证、Peer HTTP/Relay transport 与能力适配器。

阶段 2 已完成。Server 的 Workshop 业务规则仍有部分位于 `dispatch.rs`、`participation.rs` 和 `transfers.rs`，它们的 Core / distributed 所有权迁移属于阶段 6。阶段 3、4、5 不在本阶段创建前置代码。

阶段 2 的完成边界如下：

- 远程执行循环由 Worker 提供，Server 只提供 Gateway 和 Workshop transport。
- Workshop 能力投影与镜像同步位于独立 adapter 文件。
- dispatch 和 relay 通过 `handlers::publish_board` 调用 Board 发布业务，HTTP handler 只负责请求解析、状态码和响应封装。
- Server 仍可调用 Platform 的公开 Store 方法，内部模块 facade 化属于阶段 4。

## 阶段 3 当前切片

新增 `crates/ant3-platform/src/control_tick.rs`，集中执行以下控制面动作：

- 过期 Run lease 恢复
- Fleet reconciliation
- durable message reconciliation
- Board reviewer reconciliation
- Core 生命周期状态同步
- 到期任务释放
- Router 初始化、根任务派发和待处理任务路由

`ant3-worker/src/scheduler.rs` 现在只启动 `ControlPlaneTick`，并保留 cancellation、Run lease claim、Run dispatch、Harness 执行、heartbeat、结算和 drain。ACP reviewer 可用性也由 Platform 根据 Worker 注入的 executor ID 快照计算，具体控制面决策位于 Platform。

## 5. 每阶段暂停点

用户可以在任意阶段完成后暂停。阶段完成必须至少记录：

- 修改的目录和未修改的相邻边界
- 新增的公开 trait 或 facade
- 依赖图变化
- `cargo check` 和严格 Clippy 结果
- 真实 daemon 行为是否变化
- 已知的跨层残留

阶段 7 的 Storage 迁移、阶段 8 的 ACP 和 daemon 验收由各自工作线维护，本专项文档只引用它们的结果，不把未验收内容提前标成完成。
