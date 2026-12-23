# 阶段 13 · 分布式设备协作隔离

状态为开发中，契约 crate 已建立，暂不接入主链路。

## 目标

将现有多设备 Workshop、远程 Worker、设备成员、镜像同步、分块传输、交付、交接和跨设备租约代码独立到 `crates/ant3-distributed`。该 crate 已进入 workspace，但不成为 ant3-core、ant3-platform、ant3-worker 或 ant3-server 的依赖。

## 保留在主链路的能力

- `ant3-server::link` 继续负责设备身份、配对、路由证明和 Connector。
- SSH 为 Server 内置的可选 Connector 实现。
- ant3-storage 继续负责数据库、迁移和类型化 Repository。
- ant3-core 继续负责单设备 Core 编排。
- Native Harness、ACP Harness、ModelBackend 和 Direct Run 不依赖分布式 crate。

## 后续 crate 结构

```text
crates/ant3-distributed/
├── src/
│   ├── topology.rs
│   ├── membership.rs
│   ├── dispatch.rs
│   ├── replication.rs
│   ├── transfers.rs
│   ├── deliveries.rs
│   ├── handoff.rs
│   ├── remote_worker.rs
│   ├── leases.rs
│   └── protocol.rs
└── README.zh-CN.md
```

## 当前代码状态

`ant3-distributed` 当前提供与生产路径隔离的类型化契约，覆盖拓扑、成员、调度、镜像复制、租约 fencing、分块传输、交付、交接和远程 Worker 操作。它只依赖 `serde` 与 `serde_json`，不打开数据库、不发起网络请求，也不注册 Plugin Host 能力。

现有 Server Workshop 路由、Platform 事务、Worker 远程执行和 Link 连接实现仍保留在主链路，等待后续按这些契约逐域迁移。此阶段没有把新 crate 接入现有执行入口，因此不会改变当前单设备或已存在的设备连接行为。

## 暂缓内容

N 个设备上的同一 Workshop 和同一蚁群需要处理事件顺序、租约重复领取、离线恢复、镜像冲突、交接中的结果未知、分块中断和交付并发修改。这些工作单独作为分布式研发线推进，暂时不改变单设备 Core 的默认行为。
