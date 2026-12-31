# Workspace 边界

仓库根清单定义 workspace 成员。包名 `ant3-harness` 对应原生执行内核；命令行二进制 `ant3` 由 `ant3-cli` 提供。

| Crate | 职责 | 主要项目内直接依赖 |
| --- | --- | --- |
| `ant3-harness`（目录 `plugins/harnesses/ant3-harness`） | 原生单 Agent Harness 执行内核 | plugin-api |
| `ant3-models`（目录 `plugins/models/ant3-models`） | 三类模型协议、配置加载与 ModelBackend，Bailian Decision 传输 | plugin-api |
| `ant3-core`（目录 `plugins/orchestrators/ant3-core`） | 蚁群规则、协作工具、Workshop 编排策略 | plugin-api |
| `ant3-plugin-api` | 插件清单、类型化后端、能力契约和调用输出 | 无 |
| `ant3-plugin-host` | 插件注册、授权、生命周期和调用 | `ant3-plugin-api` |
| `ant3-mcp` | MCP 协议入口适配 | plugin-api、plugin-host |
| `ant3-storage` | 数据库文件、SQLite schema 与结构升级、事务、JSON session 持久化 | plugin-api |
| `ant3-platform` | 控制面、协作、任务调度政策、业务操作与 Preset | worker、harness、storage、models、core、plugin-api、plugin-host、workspace、knowledge、memory、automation、snippets |
| `ant3-browser` | Obscura 浏览器运行时、browser 和 web.read 工具 | plugin-api、ant3-search |
| `ant3-computer-use` | CUA 驱动与桌面交互工具插件 | `ant3-plugin-api` |
| `ant3-shell` | Shell 命令与进程会话 | plugin-api |
| `ant3-documents` | 文档操作和文件运行时 | plugin-api、shell |
| `ant3-filesystem` | 文件操作与检索 | plugin-api、documents |
| `ant3-search` | web.search、搜索供应商、来源与引用；向 Browser 提供 web.read 能力实现 | plugin-api、filesystem、documents、obscura-dom |
| `ant3-media`、`ant3-image`、`ant3-analysis` | 媒体、图像、分析 | plugin-api、documents |
| `ant3-workspace` | 工作区和交付工具 | plugin-api |
| `ant3-automation` | 日程、提醒与触发 | plugin-api |
| `ant3-skill-management` | 自定义技能查询与保存 | plugin-api |
| `ant3-acp` | 外部 ACP Harness 后端 | plugin-api、mcp |
| `ant3-worker` | Run 执行、恢复、队列消费、设备工作区和目录索引 | harness、storage、models、plugin-api、plugin-host、mcp、acp、工具和技能插件、knowledge、memory |
| `ant3-telemetry`（目录 `plugins/observers/ant3-telemetry`） | 遥测事件导出观察器 | storage、plugin-api |
| `ant3-server` | HTTP、认证、Gateway、Link、设备传输、工作坊活动流与 daemon 装配 | platform、models、storage、telemetry、plugin-api、plugin-host |
| `ant3-cli` | 命令解析、本机 HTTP 客户端、对外 MCP 与服务启动 | server、storage、plugin-api、mcp |

跨边界错误由 Plugin API 定义，Storage 将 SQLite 错误适配为宿主错误，HTTP 状态响应由 Server 适配。需要读取已发布 Preset 的策略校验仍在 Platform 内执行。

## Server、Platform 与 Worker 的现行分工

| 归属 | 当前实现 |
| --- | --- |
| Server | [daemon 装配](../crates/ant3-server/src/bootstrap.rs)负责监听、认证、Gateway、设备传输、启动恢复、启动 Platform 控制面 tick 和 Worker。Workshop 的网络适配仍与参与投影、同步、产物传输协调同处 [Server Workshop API](../crates/ant3-server/src/api/workshop/)；远程 Worker 也通过 [Server 入口](../crates/ant3-server/src/api/worker.rs)接入。 |
| Platform | [控制面 tick](../crates/ant3-platform/src/control_tick.rs)执行控制面协调；Workshop 自动提案、投递和恢复由 [分派编排器](../crates/ant3-platform/src/collaboration/workshop/dispatch_orchestrator.rs)经 Server 适配器调用。Platform 实现 [WorkerHost](../crates/ant3-platform/src/worker_host.rs) 的业务端口，向 Worker 提供已授权的操作及配置。当前仍直接依赖 Core、Harness、Models 和 Plugin Host。 |
| Worker | [调度器](../crates/ant3-worker/src/scheduler.rs)消费已批准的 Run，管理认领、续租、执行、取消和排空；[Runner](../crates/ant3-worker/src/runner.rs)装配授权、选择 Harness 并提交执行回执。持久状态与租约核验由 Storage 完成。Worker 不依赖 Platform 或 Core。 |

Core 仅依赖 Plugin API。Plugin Host 激活类型化 Orchestrator，提供设备选择、Preset 选型、执行申请和 Run 回执决策；同一插件注册按 Run 授权的协作工具。Core 提供 Workshop 镜像、分块、交接和同步策略，Platform 实现业务操作，Storage 完成原子写入。待收窄的边界见[路线图](roadmap.zh-CN.md)。

Core 由 daemon 的共享 Plugin Host 注册，设备本地 core_enabled 开关存于 Storage。停用时暂停新蚁群工作，在途 Run 完成后停止插件，重启后保留该设置。Native / ACP 的 direct Run 独立于 Core。

Worker 使用 Plugin API 和 Plugin Host 装配能力。Worker 装配 Run 权限及资源，Harness 与 ACP 会话通过各自适配层调用。MCP 只作为入口适配器暴露已经授权的只读能力。[内部工具扩展](plugins.zh-CN.md)

CLI 的本机 HTTP 客户端供命令与对外 MCP 共用。CLI 通过 `ant3-server` 启动 daemon。

`python3 .github/scripts/check-boundaries.py` 检查常规依赖图、上述底层包的传递依赖约束和二进制归属，CI 同步执行。工作区不含任何测试代码，运行时行为由本机 daemon 的真实请求验收。

## 开发入口

```sh
cargo run --locked -p ant3-cli -- up
cargo run --locked --example quickstart
```

CLI 构建产物为 `target/debug/ant3`。当前 HTTP 路由和 MCP 工具以入口实现为准。[HTTP 路由](../crates/ant3-server/src/api/routes.rs) · [MCP stdio](../crates/ant3-cli/src/mcp.rs)

`ant3-storage` 负责数据库路径、适用的旧桌面数据归并、SQLite 连接、当前运行时 schema 初始化和会话持久化。旧运行时 schema 不自动升级，详见 [Storage 数据库边界](storage-boundary.zh-CN.md)。设备身份、配对授权、路由目录缓存和远程 Worker 连接数据由 Storage 的 Link Repository 管理；Server 持有配对授权服务。

任务板与协作类型由 Core 提供，Preset 与 Fleet 配置由 Platform 提供，执行权限由 Plugin API 提供，模型协议由 Models 提供。HTTP 限制由 Server、CLI 等适配器各自持有。

对外 MCP Server 位于 `ant3-cli/src/mcp.rs`，通过 CLI 的 `client` 模块调用本机 HTTP。Server 统一拥有设备互联。共享 Gateway 位于 `ant3-server/src/gateway/`，设备协议、路由验证和连接器位于 `ant3-server/src/link/`，OpenSSH 传输位于 `link/transport/ssh/`。Server 经 Plugin Host 注册、授权内置 SSH Connector，并向 Link 和 Gateway 注入 Plugin API 的 TransportProvider。CLI 和 macOS App 通过 `ant3_server::link` 及 `ant3_server::gateway` 接入。构建时关闭 Server 的 ssh feature 后，HTTP(S) 直连继续可用。

Worker 负责执行设备的工作区读写、任务附件落盘和目录扫描。Platform 负责 Run 授权、命令回执、不可变产物、目录登记与索引状态。

Worker 的主要入口为 `runner.rs`、`recovery.rs` 和 `scheduler.rs`，ACP 会话与时间线位于 `plugins/harnesses/ant3-acp/`。Server 的 `api/` 负责路由、认证、任务及工作坊活动。

对外 HTTP `GET /api/v1/diagnostics/capabilities` 提供开发能力索引，供 `ant3 debug capabilities` 按需查询。Run 的生产执行入口使用租约领取、续租和结算。
