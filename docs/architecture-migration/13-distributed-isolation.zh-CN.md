# 阶段 13 · 分布式设备协作隔离

状态为开发中，暂不接入主链路。

## 目标

将现有多设备 Workshop、远程 Worker、设备成员、镜像同步、分块传输、交付、交接和跨设备租约代码独立到 crates/ant3-distributed。该 crate 进入 workspace，但不成为 ant3-core、ant3-platform、ant3-worker 或 ant3-server 的默认依赖。

## 保留在主链路的能力

- ant3-link 继续负责设备身份、配对、路由证明和 Connector。
- ant3-ssh 继续作为可选传输插件。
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

## 暂缓内容

N 个设备上的同一 Workshop 和同一蚁群需要处理事件顺序、租约重复领取、离线恢复、镜像冲突、交接中的结果未知、分块中断和交付并发修改。这些工作单独作为分布式研发线推进，暂时不改变单设备 Core 的默认行为。
