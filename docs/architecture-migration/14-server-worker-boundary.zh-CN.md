# 阶段 14 · Server / Worker 边界优化记录

状态为进行中，本文记录阶段 14 中独立于 Storage、配置 precedence 和 ACP daemon 验收的 Server / Worker 调整。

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
    Worker --> Tools["Scratch / authorized tools"]
    Worker --> Platform["Platform Store\nlease / board / receipt operations"]
    Platform --> Storage["ant3-storage"]
```

## 依赖变化

`ant3-server` 仍然装配 `ant3-platform` 和 `ant3-worker`，这是 daemon 组装层的必要依赖。远程执行实现由 Worker 提供，Server 不再定义执行模型循环，也不再直接组织远程工具调用、工作区临时目录和 Run 结算流程。

这次调整没有迁移 Platform 的 SQL、Storage Repository、配置来源或 ACP daemon 验收。它们由阶段 14 的其他工作线继续处理。

## 验证

以下检查已通过：

```text
/opt/homebrew/bin/cargo check --locked --workspace --all-targets
/opt/homebrew/bin/cargo clippy --locked --workspace --all-targets -- -D warnings
```

构建仅保留 vendored Obscura 中已有的未使用依赖警告，没有新增 Rust 编译或 Clippy 错误。
