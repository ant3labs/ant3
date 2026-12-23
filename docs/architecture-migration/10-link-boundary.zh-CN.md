# 阶段 10 · Link 收窄

状态为**代码迁移完成，共享网关、配对授权、Worker Connector 和单设备远程任务验收通过**。

## 当前模块归属

2026-12-23 经用户确认，原 `ant3-link` 与 `ant3-ssh` crate 整体收拢为 Server 内部模块。以下是合并后的所有权，后面的运行记录保留原阶段的验证证据。

| 目录 | 所有权 |
| --- | --- |
| `crates/ant3-server/src/link/mod.rs` | 设备身份、配对请求与响应、会话权限及协议常量 |
| `crates/ant3-server/src/link/routes.rs` | 邀请编码与解析、HTTP 路由校验及多路径集合 |
| `crates/ant3-server/src/link/discovery.rs` | 路由目录、nonce 挑战与 Ed25519 签名验证 |
| `crates/ant3-server/src/link/client.rs` | Connector、路由探测和切换、配对与 Worker 请求、宿主注入的路由目录缓存契约 |
| `crates/ant3-server/src/link/device.rs` | 本机设备类型识别 |
| `crates/ant3-server/src/gateway/mod.rs` | 共享监听与中继生命周期 |
| `crates/ant3-server/src/gateway/listener.rs` | Axum 共享 Gateway、身份与路由发现入口、配对交换、会话校验与撤销、监听重绑 |
| `crates/ant3-server/src/gateway/listener/forward.rs` | 按设备权限及 HTTP 方法匹配允许转发的接口、请求与响应转发、流式撤销 |
| `crates/ant3-server/src/gateway/access.rs` | 配对邀请、凭证生成与哈希、授权策略、访问记录管理 |
| `crates/ant3-server/src/gateway/catalog.rs` | 路由目录缓存契约的 Storage 适配实现 |
| `crates/ant3-storage/src/repositories/link.rs` | 设备身份、签名种子、邀请、配对客户端和路由缓存的全部 SQLite 读写 |
| `crates/ant3-server/src/link/transport/ssh/tunnel.rs` | OpenSSH 正向隧道、反向中继、SSH 进程和重连生命周期 |
| `crates/ant3-server/src/link/transport/ssh/mod.rs` | 邀请协议的 SSH URL 解析及参数校验 |
| `crates/ant3-plugin-api/src/transport.rs` | TransportProvider、TransportConnection、TransportRelay 类型化契约 |
| `crates/ant3-plugin-host/src/transport.rs` | Connector 插件注册后的授权及宿主生命周期 |
| `crates/ant3-server/src/link/transport/mod.rs` | 预制传输插件装配与中继选择 |

```mermaid
flowchart TB
    CLI["CLI / macOS App"]
    subgraph server["ant3-server"]
        subgraph link["link · 设备连接"]
            C["Connector"] --> R["邀请 / 路由 / 设备身份"]
            C --> P["路由证明 / 缓存契约"]
            T["transport · Provider 装配"] --> SSH["ssh · 隧道与中继"]
            T -. 注入 .-> C
        end
        subgraph gateway["gateway · 共享接入"]
            G["Gateway · 监听 / 会话"] --> A["AccessStore · 邀请与授权"]
            G --> F["HTTP 转发 / 设备权限"] --> H["本机 HTTP API"]
            CAT["StoredRouteCatalog"]
        end
        T -. 注入 .-> G
        P -. 宿主注入 .-> CAT
    end
    subgraph storage["ant3-storage"]
        L["Link Repository"] --> DB[("ant3.db")]
    end
    PH["Plugin Host · 注册 / 授权"] --> API["Plugin API · TransportProvider"]
    CLI --> C
    CLI --> A
    C -->|设备 HTTP 协议| G
    C --> API
    SSH --> API
    T --> PH
    CAT --> L
    A --> L
```

## 实施边界

- Link 与 SSH 已归入 Server 的 `link` 模块。设备连接协议和 SSH 地址解析共居，`link::transport::providers` 由 Server 负责装配和授权，Platform 不再依赖 SSH。
- Server 共享服务持有长生命周期的 Storage Database 实例，配对请求、续查授权和签名种子读取通过类型化方法完成。CLI 保留本机邀请、列表和撤销操作，统一调用 Server 的 AccessStore。
- Connector 的缓存接口为 `RouteCatalogStore`，由宿主注入。Server 提供 `StoredRouteCatalog`，沿用现有 linked_environments 数据。SQL、schema 与事务全部位于 Storage。
- Gateway 延续现有设备 HTTP 协议和转发白名单。配对客户端与 Worker-only 凭证分别通过原有权限判定。直接模式面向远程 App 的接口授权范围随阶段 13 客户端接入确认。
- 修复阶段 3 遗留的 `list_pairing_access` 查询错误。未兑换邀请的 last_seen、device_type 投影为 NULL，与 pairing_links 的实际 schema 一致，已配对客户端仍读取对应字段。
- SSH 使用现有 OpenSSH 严格主机密钥校验、BatchMode、正反向转发和中继重连实现。Server 通过 Plugin Host 注册并按设备连接作用域授权 Connector 插件，再以 TransportProvider 注入 Link 和 Gateway。CLI、Server 的 ssh feature 默认开启，关闭后仍可使用 HTTP(S) 直连。通用宿主级动态启停与能力撤销遵循阶段 6 的优化安排。

## 真实运行验收

使用 `gpt-6.1-terra`，隔离 daemon 端口 56964，共享 Gateway 仅监听 127.0.0.1:56963，使用临时数据目录 `/var/folders/9c/b7hfm_8n4111hq65659s64yc0000gn/T/ant3-stage10-w36oey6w/data` 内的 ant3.db。在同一隔离数据目录重启 daemon 验证身份及配对数据恢复。

| 场景 | 观察结果 |
| --- | --- |
| daemon 健康与 Core 状态恢复 | /health HTTP 200；从阶段 9 复验重启后 Core 仍为 stopped |
| 邀请与配对 | 未授权访问 401；错误 host_id 401；有效邀请一次性兑换 200；重复兑换 401 |
| 路由证明 | 认证路由目录 host_id 和 advertised route 一致；Node Crypto 使用目录公钥验证实际 nonce 的 Ed25519 签名成功；重启公钥保持一致 |
| 普通设备授权 | Board 查询 200；错误 x-ant3-host 421；访问 Worker 专用端点 403 |
| Core 停用时远端发布 | HTTP 409 |
| CLI Worker Connector | worker join 成功，worker status 为 accepted；重启 daemon 后仍为 accepted |
| Worker 权限与撤销 | Worker-only 凭证读取 Board 返回 403，claim 返回 200；主动断开返回 204，随后 session 401；CLI 撤销后 Worker status 为 revoked_or_expired |
| 邀请和设备列表 | 实际列出两种已配对设备，未兑换邀请的活动字段正确为空 |
| 启用 Core 并通过 Gateway 执行任务 | 任务 `a6282a76e0b54dcb8c297d7f323975fe` 发布 201，Run `a66bd159f2f6443398738068ba03adb4` completed，输出 13；execution.model_started 明确记录 gpt-6.1-terra |
| 普通设备撤销 | 运行过程中经 CLI 撤销授权，session 和 Board 请求随后均为 401 |

原生 workspace check、严格 Clippy、CLI build、离线 quickstart、依赖和 Storage 边界检查通过。验收结束后已停止两个隔离 daemon，确认监听端口关闭并移除临时数据目录及 ACP 安装。正向隧道和反向中继已在隔离 SSH 验收环境中通过，多设备网络切换尚待实际设备验收。

## 传输依赖反转复核

此前阶段应用户要求，修正了独立 Link crate 到预制 SSH 实现的直接依赖。当时 Link 只依赖 Plugin API，SSH 插件反向引用 Link 中的 SSH 路由语法。Server 作为装配入口选择实现并持有 Plugin Host 授权后的 provider。HTTP(S) 直连由 Link 实现，SSH 路由在对应 provider 缺失或连接失败时继续尝试其他候选路径。

- 原生 Cargo workspace check、严格 Clippy、默认 CLI build、关闭默认特性的 CLI build、离线 quickstart 及依赖和 Storage 边界检查通过。
- `cargo tree --locked -p ant3-cli --no-default-features` 确认依赖图中没有 ant3-ssh。
- 无 SSH 构建使用独立数据目录 `/var/folders/9c/b7hfm_8n4111hq65659s64yc0000gn/T/ant3-transport-no-ssh-355dnpsf/host`、端口 57751 和共享端口 57752。真实 /health 返回 200。SSH 路由在前、HTTP 路由在后的 Worker 邀请成功兑换，Worker status 为 accepted，撤销后为 revoked_or_expired。
- 默认构建使用独立数据目录 `/var/folders/9c/b7hfm_8n4111hq65659s64yc0000gn/T/ant3-transport-default-bdxytsqy/host`、端口 57785 和共享端口 57786。已注册 SSH provider 在本机关闭的 SSH 端口连接失败后继续通过 HTTP 完成 Worker 配对，status 为 accepted。
- 两次验收的隔离 daemon 已停止、端口已关闭、临时目录已移除。SSH 正反向隧道已在隔离验收环境中完成真实验收，设备网络切换仍待验收。

## 当前客户端接入

macOS App 和 CLI 经 `ant3_server::link` 使用 Connector、身份、路由和配对契约，经 `ant3_server::gateway` 使用共享监听、AccessStore 及路由目录存储适配。`link::transport::providers()` 返回 Server 装配的 TransportProvider 列表。iOS 使用相同设备 HTTP 协议。

阶段 11 已按实际所有者消除 ant3-domain。

## 2026-12-23 · Server 设备连接收拢验收

移除独立 Link、SSH crate 后，隔离 daemon 使用临时数据目录运行，API 端口 62091、共享 Gateway 62092、隔离 OpenSSH 端口 62086、反向中继端口 62093。全程使用临时密钥与严格主机身份校验。

| 场景 | 实测结果 |
| --- | --- |
| Server `/health`、Gateway `/ant3-share/identity` | `status=ok`，返回有效设备身份 |
| HTTP 直连 Worker join / status | `accepted` |
| SSH 路径不可达时回退至 HTTP | `accepted` |
| SSH-only 路由正向隧道 | Worker 配对及查询为 `accepted` |
| SSH 反向中继 | 中继地址返回同一设备身份，Worker 配对及查询为 `accepted` |
| 撤销共享授权 | Worker status 为 `revoked_or_expired` |

默认 workspace check、严格 Clippy、关闭默认 feature 的 CLI check、离线 quickstart 和默认 CLI 构建均通过。隔离 daemon、SSH 服务和临时 agent 已退出，临时主机密钥信任及数据目录已清理。设备网络切换仍需在实际设备上验收。
