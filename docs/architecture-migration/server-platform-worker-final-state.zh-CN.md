# Server / Platform / Worker 最终形态与串行迁移节奏

本文是 Server、Platform、Worker 三个宿主 crate 的专项边界文件。它描述目标形态、当前偏差和后续串行阶段，供每次开始下一步前确认范围。编号是本专项的阶段编号，不替代 `docs/architecture-migration/README.zh-CN.md` 中的全局迁移阶段 0 到 15。

## 1. 三个 crate 在最终形态中的位置

```mermaid
flowchart TB
    Client["macOS / iOS / CLI / MCP Client"] --> Server["ant3-server\nHTTP daemon / auth / transport"]
    Server --> Facade["Platform Host Facade\ntyped application operations"]
    Facade --> Core["ant3-core plugin\noptional swarm orchestration"]
    Facade --> Storage["ant3-storage\ntyped repositories"]
    Server --> Link["ant3-link\ndevice protocol / connector"]
    Worker["ant3-worker\nexecution device runtime"] --> Facade
    Worker --> Host["ant3-plugin-host\nrun-scoped capability set"]
    Host --> Plugins["Harness / Model / Tool plugins"]
    Worker --> Harness["HarnessBackend"]
    Harness --> Plugins
    Link --> Server
    Core -. orchestration requests .-> Facade
    style Server fill:#eaf2f8,stroke:#35627d
    style Facade fill:#eef6e9,stroke:#537a3c
    style Worker fill:#fff1e7,stroke:#a8431b
    style Storage fill:#f1edf8,stroke:#6c4d8e
    style Core fill:#fff7dc,stroke:#a87919,stroke-dasharray:7 5
```

### `ant3-server`

Server 是 daemon 的适配和装配层。它接收外部请求，完成认证、授权入口、请求解析、响应编码、事件流、设备连接和进程生命周期管理，再调用 Platform 的类型化宿主接口。

Server 不拥有任务板状态转换、Fleet 调度、Run 执行循环、工具实现、Workshop 冲突裁决或 SQLite 查询。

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
│   ├── sharing/
│   │   ├── access.rs                  # 共享访问凭证入口
│   │   ├── gateway.rs                 # Gateway 认证和转发
│   │   ├── catalog.rs                 # 设备路由目录适配
│   │   └── transports.rs              # TransportProvider 装配
│   ├── adapters/
│   │   ├── acp.rs                    # ACP 配置与 daemon 适配
│   │   ├── workshop.rs               # Workshop HTTP / SSE / relay 适配
│   │   └── device.rs                 # Link Connector 适配
│   └── limits.rs                     # HTTP 入口限制
└── Cargo.toml
```

当前 `api/workshop.rs` 里仍有 Workshop 成员管理、提案、投票、分块、交付和活动同步等业务。最终形态会把这些决策交给 Core 或 `ant3-distributed`，Server 只保留网络请求和协议转换。

### `ant3-platform`

Platform 是本机应用控制面。它把用户请求转成执行申请，管理设备配置、Preset、Fleet、审批、Run 投影、工作区授权、交付物引用和应用事件，并向 Core、Worker、Server 提供类型化宿主操作。

Platform 不拥有 HTTP 路由、外部 ACP 会话、具体工具实现或设备网络传输。SQLite 访问由 Storage Repository 提供，Platform 只使用 Repository 的类型化方法。

目标目录树如下：

```text
crates/ant3-platform/
├── src/
│   ├── lib.rs                         # 稳定的宿主 facade 导出
│   ├── facade/
│   │   ├── sessions.rs                # 对话与历史投影
│   │   ├── executions.rs              # ExecutionRequest、Run 提交与回执
│   │   ├── profiles.rs                # 设备、工作区和 Harness 配置
│   │   ├── approvals.rs               # 用户审批与权限决定
│   │   ├── artifacts.rs               # 交付物和不可变引用
│   │   ├── events.rs                  # 已提交事件的宿主投影
│   │   └── settings.rs                # 配置解析和凭据引用
│   ├── control/
│   │   ├── presets.rs                 # Preset 发布与版本约束
│   │   ├── fleets.rs                  # Fleet 接纳和资源计划
│   │   └── lifecycle.rs               # 实例生命周期和排空
│   ├── execution/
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

当前 `scheduling/board/`、`collaboration/`、`colony_knowledge/` 和 `workspaces/` 仍包含大量业务规则与数据库调用。最终目录中的 `execution/` 和 `facade/` 是对外稳定边界，历史模块会按域拆分后逐步隐藏或删除。

### `ant3-worker`

Worker 是执行设备运行时。它领取或接收一个 Run，绑定设备、工作区、权限、租约和 HarnessBackend，装配本次授权的插件，驱动模型循环，处理取消、恢复、超时和回执。

Worker 不决定任务如何拆分、Fleet 如何扩缩容、Workshop 如何投票、Core 是否启用，也不直接拥有任务板业务规则。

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
│   │   ├── scratch.rs                # 临时工作区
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

当前 `scheduler.rs` 还会触发 Fleet、消息、Board 审查和 Core reconciliation，`plugins.rs` 仍直接枚举具体工具 crate。最终形态会把控制面调度交给 Platform/Core，把具体插件目录交给 Plugin Host。

## 2. 三者之间允许的调用关系

| 调用方 | 允许调用 | 不能直接拥有 |
| --- | --- | --- |
| Server | Platform facade、Worker transport、Link、Plugin Host 装配入口 | Board 业务规则、Run 执行循环、工具实现、SQL |
| Platform | Storage typed repositories、Plugin Host、CoreHost、Models 的类型化服务 | HTTP、Axum、设备传输、裸 SQLite、具体工具工厂 |
| Worker | Platform execution facade、Plugin Host、HarnessBackend、工作区 Provider | HTTP 路由、Fleet 业务决策、Workshop 投票、裸 SQL |
| Core plugin | Plugin API、宿主注入的 CoreHost | SQLite、HTTP、Worker 调度器、具体网络传输 |
| Storage | SQLite、DDL、Repository、迁移 | HTTP、Harness、工具实现、业务编排 |

依赖方向固定为：

```text
Server ──> Platform facade ──> Storage repositories
   │             │
   ├────────────> Worker ──> Plugin Host ──> Plugins
   │             └────────> Core Host / Core plugin
   └────────────> Link / Transport
```

Server 对 Platform 和 Worker 的依赖属于 daemon 装配关系。业务调用必须经过稳定 facade 或 transport trait，不能从 HTTP handler 直接深入 `scheduling/`、`storage/` 或 Worker 的内部模块。

## 3. 当前状态与目标差距

| 区域 | 当前状态 | 目标状态 |
| --- | --- | --- |
| Server Workshop | `api/workshop.rs` 仍包含提案、投票、同步和交付业务 | Server 只保留 HTTP、SSE、认证和 transport 适配 |
| Server Remote Worker | 执行循环已移入 `ant3-worker::remote` | 保持 transport 适配，继续缩小 Server 业务调用面 |
| Worker Scheduler | 直接调用 Router、Fleet、消息、审查和 Core reconciliation | Platform/Core 提供控制面 tick，Worker 只负责执行资源 |
| Worker Plugin Assembly | `plugins.rs` 直接枚举工具插件 | Host 维护宿主级插件目录，Worker 请求 Run 级授权能力 |
| Platform Board | Board、Workshop 和协作规则集中在 Platform | Core 拥有协作策略，Platform 提供 typed host operations |
| Platform Storage | 仍有 Platform SQL 和 `rusqlite` 依赖 | 所有持久化读写经 Storage Repository |
| Platform API | Server 直接使用大量 Platform 内部模块 | Server 只依赖 facade 和公开 contract |
| Distributed Workshop | `ant3-distributed` 只有隔离契约 | 作为独立研发线实现，完成后再接入 Core |

## 4. 串行阶段清单

每个阶段单独提交和验收。默认只推进当前阶段，下一阶段由用户明确开始。阶段 1 到 6 是本专项的主要顺序，阶段 7 和 8 是收口阶段。

| 阶段 | 名称 | 工作范围 | 产出 | 状态 |
| --- | --- | --- | --- | --- |
| 1 | 边界冻结 | 固定本文件中的最终目录树、允许依赖和禁止职责 | 文档、边界清单、扫描口径 | **本轮完成** |
| 2 | Server 传输收口 | 清理 Server 中剩余的远程执行、Workshop 业务和跨层内部调用 | Server adapter、Platform facade 调用点 | **已完成**。Remote execution、Workshop sync、dispatch/relay 的 HTTP 反向调用已收口 |
| 3 | Worker 调度收口 | 把 Fleet、消息、审查、Core reconciliation 从 Worker scheduler 移到 Platform/Core tick | Worker 只保留 claim、execute、heartbeat、recovery | **进行中**。Platform `ControlPlaneTick` 已建立，待完成运行验收和调度器残余清理 |
| 4 | Platform facade 建立 | 建立 sessions、executions、profiles、approvals、artifacts、events 的公开类型化入口 | Server 和 Worker 通过 facade 访问 Platform | **基础已开始**。`ant3-execution-api` 已建立并承载 RunLease 契约 |
| 5 | Plugin Host 装配收口 | 把 Worker 直接枚举的工具工厂迁入宿主级插件目录和启动装配 | Worker 只请求能力，不知道具体插件清单 | 待开始 |
| 6 | Core / Workshop 收口 | 将 Board 协作策略、Workshop 决策和收敛规则归入 Core，Server 保留协议适配 | CoreHost、Workshop adapter、Core 工具契约 | 待开始 |
| 7 | Storage 边界完成 | 按域清理 Platform 的 SQL、SQLite 类型和裸事务 | Platform 只调用 typed Repository | 由另一工作线推进 |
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

`api/workshop.rs` 从 918 行缩减到约 636 行，路由、认证、Peer transport、Workshop dispatch 和 relay 仍保留在 Server 适配域。dispatch 和 relay 已经通过无 HTTP 的 `handlers::publish_board` 调用发布业务。它们内部的设备选择、投票和交付决策属于阶段 6 的 Core / distributed 收口，Server 对 Platform facade 的进一步收口属于阶段 4。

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

## 4 / 5 / 6 的合并基础

新增 `crates/ant3-execution-api` 作为执行契约包，当前包含 `RunLease` 和 `ClaimedRun`。Platform 继续提供租约实现，Worker 和 Server 直接引用契约类型。这个包是最终依赖方向的基础层，Worker 其余的 Store 业务调用、具体工具工厂和 Workshop 业务规则仍需按后续切片迁移。

## 5. 每阶段暂停点

用户可以在任意阶段完成后暂停。阶段完成必须至少记录：

- 修改的目录和未修改的相邻边界
- 新增的公开 trait 或 facade
- 依赖图变化
- `cargo check` 和严格 Clippy 结果
- 真实 daemon 行为是否变化
- 已知的跨层残留

阶段 7 的 Storage 迁移、阶段 8 的 ACP 和 daemon 验收由各自工作线维护，本专项文档只引用它们的结果，不把未验收内容提前标成完成。
