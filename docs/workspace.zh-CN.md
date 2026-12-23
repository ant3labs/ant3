# Workspace 边界

仓库根清单定义 workspace 成员。包名 `ant3-harness` 对应原生执行内核；同名命令行二进制由 `ant3-cli` 提供。

| Crate | 职责 | 项目内直接依赖 |
| --- | --- | --- |
| `ant3-harness`（目录 `plugins/harnesses/ant3-harness`） | 原生单 Agent Harness 执行内核 | plugin-api、session |
| 已删除的 ant3-domain | 共享请求、策略、领域类型、纯校验与容量常量 | 无 |
| `ant3-models`（目录 `plugins/models/ant3-models`） | 三类模型协议、配置加载与 ModelBackend，Bailian Decision 传输 | plugin-api |
| `ant3-core`（目录 `plugins/orchestrators/ant3-core`） | 蚁群规则、协作工具、Workshop 编排策略 | plugin-api |
| `ant3-plugin-api` | 插件清单、类型化后端、能力契约和调用输出 | 无 |
| `ant3-plugin-host` | 插件注册、授权、生命周期和调用 | `ant3-plugin-api` |
| `ant3-mcp` | MCP 协议入口适配 | plugin-api、plugin-host |
| `ant3-storage` | 数据库文件、SQLite schema 与结构升级、事务、JSON session 持久化 | plugin-api |
| `ant3-platform` | 控制面、协作、任务调度、业务事务与 Preset | worker、harness、storage、models、core、plugin-api、plugin-host、workspace |
| `ant3-browser` | Obscura 浏览器运行时、browser 和 web_fetch 工具 | plugin-api、ant3-search |
| `ant3-computer-use` | CUA 驱动与桌面交互工具插件 | `ant3-plugin-api` |
| `ant3-shell` | Shell 命令与进程会话 | plugin-api |
| `ant3-documents` | 文档操作和文件运行时 | plugin-api、shell |
| `ant3-filesystem` | 文件操作与检索 | plugin-api、documents |
| `ant3-search` | web_search、搜索供应商、来源与引用；向 Browser 提供 web_fetch 能力实现 | plugin-api、filesystem、documents、obscura-dom |
| `ant3-media`、`ant3-image`、`ant3-analysis` | 媒体、图像、分析 | plugin-api、documents |
| `ant3-workspace` | 工作区和交付工具 | plugin-api |
| `ant3-session`、`ant3-automation` | 会话交互与自动化工具 | plugin-api |
| `ant3-acp` | 外部 ACP Harness 后端 | plugin-api、mcp |
| `ant3-worker` | Run 执行、恢复、队列消费、设备工作区和目录索引 | harness、storage、models、core、plugin-api、plugin-host、mcp、acp、上述 12 个工具插件 |
| `ant3-telemetry`（目录 `plugins/observers/ant3-telemetry`） | 遥测事件导出观察器 | storage |
| `ant3-server` | HTTP、认证、Gateway、Link、设备传输、工作坊活动流与 daemon 装配 | platform、models、storage、telemetry、plugin-api、plugin-host（ssh feature） |
| `ant3-cli` | 命令解析、本机 HTTP 客户端、对外 MCP 与服务启动 | server、storage、plugin-api |

跨边界错误由 Plugin API 定义，Storage 将 SQLite 错误适配为宿主错误，HTTP 状态响应由 Server 适配。需要读取已发布 Preset 的策略校验仍在 Platform 内执行。

Core 的设备选择、Preset 选型、执行申请与 Run 回执决策通过 Orchestrator 由 Plugin Host 激活；协作工具由同一 Core 插件注册并按 Run 授权，Platform 注入业务操作，Server 注入远程租约。Core 仅依赖 Plugin API。Core 提供 Workshop 镜像、分块、交接和同步策略；Platform 执行事务，Server 适配网络。迁移进度见[阶段报告](architecture-migration/08-core-orchestrator.zh-CN.md)。

Core 由 daemon 的共享 Plugin Host 注册，设备本地 core_enabled 开关存于 Storage。停用时暂停新蚁群工作，在途 Run 完成后停止插件，重启后保留该设置。Native / ACP 的 direct Run 独立于 Core，详见[阶段 9](architecture-migration/09-core-activation.zh-CN.md)。

Worker 使用 Plugin API 和 Plugin Host 装配能力。Worker 装配 Run 权限及资源，Harness 与 ACP 会话通过各自适配层调用。MCP 只作为入口适配器暴露已经授权的只读能力。[内部工具扩展](plugins.zh-CN.md)

CLI 的本机 HTTP 客户端供命令与对外 MCP 共用。CLI 通过 `ant3-server` 启动 daemon。

`python3 .github/scripts/check-boundaries.py` 检查常规依赖图、上述底层包的传递依赖约束和二进制归属，CI 同步执行。工作区不含任何测试代码，运行时行为由本机 daemon 的真实请求验收。

## 命令与导入迁移

```sh
cargo run --locked -p ant3-cli -- up
cargo run --locked --example quickstart
```

CLI 构建产物为 `target/debug/ant3`。当前 HTTP 路由和 MCP 工具以入口实现为准。[HTTP 路由](../crates/ant3-server/src/api/routes.rs) · [MCP stdio](../crates/ant3-cli/src/mcp.rs)

| 原 Rust 导入 | 当前导入 |
| --- | --- |
| `ant3_platform::api` | `ant3_server::api` |
| `ant3_platform::runtime` | `ant3_platform::worker_runtime` |
| `ant3_platform::client` | `ant3_cli::client` |
| `ant3_platform::mcp` | `ant3_cli::mcp` |
| `ant3_platform::models` | `ant3_models`；平台保留重导出 |
| `ant3_link` | `ant3_server::link` |
| `ant3_server::sharing` | `ant3_server::gateway` |
| Board、Message 与 Fleet 请求 | server::contracts，由 Core 和 Platform 提供实际类型 |

`ant3-storage` 负责 `ant3.db` 的路径、旧文件归并、SQLite 连接、schema 升级和会话持久化。平台数据修复在同一个升级事务内执行。设备身份、配对授权、路由目录缓存和远程 Worker 连接数据由 Storage 的 Link Repository 管理；Server 持有配对授权服务。Worker 通过 `Store` 使用 Run、模型服务等业务操作。

任务板与协作类型由 Core 提供，Preset 与 Fleet 配置由 Platform 提供，执行权限由 Plugin API 提供，模型协议由 Models 提供。HTTP 限制由 Server、CLI 等适配器各自持有。

对外 MCP Server 位于 `ant3-cli/src/mcp.rs`，通过 CLI 的 `client` 模块调用本机 HTTP。Server 统一拥有设备互联。共享 Gateway 位于 `ant3-server/src/gateway/`，设备协议、路由验证和连接器位于 `ant3-server/src/link/`，OpenSSH 传输位于 `link/transport/ssh/`。Server 经 Plugin Host 注册、授权内置 SSH Connector，并向 Link 和 Gateway 注入 Plugin API 的 TransportProvider。CLI 和 macOS App 通过 `ant3_server::link` 及 `ant3_server::gateway` 接入。构建时关闭 Server 的 ssh feature 后，HTTP(S) 直连继续可用。

Worker 负责执行设备的工作区读写、任务附件落盘和目录扫描。Platform 负责 Run 授权、命令回执、不可变产物、目录登记与索引状态。

Worker 的主要入口为 `runner.rs`、`recovery.rs` 和 `scheduler.rs`，ACP 会话与时间线位于 `plugins/harnesses/ant3-acp/`。Server 的 `api/` 负责路由、认证、任务及工作坊活动。

对外 HTTP `GET /api/v1/diagnostics/capabilities` 提供开发能力索引，供 `ant3 debug capabilities` 按需查询。Run 的生产执行入口使用租约领取、续租和结算。
