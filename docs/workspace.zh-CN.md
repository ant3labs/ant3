# Workspace 边界

仓库根清单定义 13 个包。包名 `ant3` 对应独立执行内核；同名命令行二进制由 `ant3-cli` 提供。

| Crate | 职责 | 项目内直接依赖 |
| --- | --- | --- |
| `ant3`（目录 `ant3-core`） | 单 Agent 执行内核 | 无 |
| `ant3-domain` | 共享请求、策略、领域类型、纯校验与容量常量 | 无 |
| `ant3-plugin-protocol` | 版本化插件协议与 schema 校验 | 无 |
| `ant3-plugin-sdk` | 插件作者 SDK | plugin-protocol |
| `ant3-models` | 三类模型协议、配置加载与 Provider | core、domain |
| `ant3-plugins` | 插件安装、摘要验证、进程管理、执行与取消 | core、domain、plugin-protocol |
| `ant3-storage` | 数据库文件、SQLite schema 与结构升级、事务、SessionStore | core、domain |
| `ant3-platform` | 控制面、协作、任务调度、业务事务与插件存储适配 | core、domain、storage、models、plugins、plugin-protocol |
| `ant3-worker` | Run 执行、恢复、队列消费与工具装配 | core、platform、models、plugins |
| `ant3-link` | 跨设备配对、授权存储、共享网关和多路径连接 | domain、storage |
| `ant3-server` | HTTP、认证、工作坊活动流、MCP 与 daemon 装配 | core、domain、platform、models、plugins、worker、client、link、storage |
| `ant3-client` | CLI 与对外 MCP 共用的本机 HTTP 客户端 | domain |
| `ant3-cli` | 命令解析、输出与启动服务入口 | domain、client、server、link |

domain 不依赖 SQLite、HTTP、异步执行或平台实现。存储错误由 storage 错误类型转换，HTTP 状态响应由 server 适配；错误代码和响应结构保持不变。需要读取已发布 Preset 的策略校验仍在平台内执行。

插件宿主依赖 `ant3_plugins::Repository`，平台 Store 实现六个操作：内置 ID 检查、插件读取、事务安装、健康记录、启停状态和事件记录。禁用状态提交与活动调用取消继续共用原有宿主锁；SQL 事务不移入插件 crate。

client 的常规依赖不包含 core、platform、Worker、插件宿主、Axum 或 SQLite。MCP 适配继续使用同一 HTTP 客户端，不直接访问数据库。CLI 为提供 `up` 命令依赖 server，因此完整 CLI 仍会链接服务端。

`python3 .github/scripts/check-boundaries.py` 检查常规依赖图、上述底层包的传递依赖约束和二进制归属，CI 同步执行。集成测试在 server crate，CLI 子进程测试在 cli crate，插件作者契约测试仍在 SDK crate。

## 命令与导入迁移

```sh
cargo run --locked -p ant3-cli -- up
cargo run --locked --example quickstart
cargo test --locked --workspace
```

CLI 构建产物为 `target/debug/ant3`。当前 HTTP 路由和 MCP 工具以入口实现为准。[HTTP 路由](../crates/ant3-server/src/api/routes.rs) · [MCP stdio](../crates/ant3-server/src/mcp.rs)

| 原 Rust 导入 | 当前导入 |
| --- | --- |
| `ant3_platform::api` | `ant3_server::api` |
| `ant3_platform::runtime` | `ant3_worker` |
| `ant3_platform::client` | `ant3_client` |
| `ant3_platform::mcp` | `ant3_server::mcp` |
| `ant3_platform::models` | `ant3_models`；平台保留重导出 |
| `ant3_platform::plugins` | `ant3_plugins`；平台保留重导出 |
| 共享请求与策略类型 | `ant3_domain`；原平台业务模块保留对应重导出 |

`ant3-storage` 负责 `ant3.db` 的路径、旧文件归并、SQLite 连接、schema 升级和会话持久化。平台数据修复在同一个升级事务内执行。设备授权表和旧共享数据由 `ant3-link` 管理。Worker 通过 `Store` 使用 Run、模型服务等业务操作。

任务请求、Preset 配置与执行权限定义在 `ant3-domain`，供应用和服务端共用。Harness、设备共享和进程插件各自定义本层的容量限制。

对外 MCP Server 位于 `ant3-server/src/mcp.rs`，通过 `ant3-client` 调用本机 HTTP。跨设备配对与共享网关在 `ant3-link`，通过受设备授权的入口访问同一宿主。

Worker 的主要入口为 `runner.rs`、`recovery.rs` 和 `scheduler.rs`，ACP 会话与时间线位于 `acp/`。离线回归模型在 `tests/support`，由测试依赖启用 `test-support`。Server 的 `api/` 负责路由、认证、任务及工作坊活动。
