# ant3-distributed

多设备 Workshop 协作的隔离研发 crate。

当前只提供类型化协议与状态模型，覆盖拓扑、成员、调度、镜像复制、租约 fencing、分块传输、交付、交接和远程 Worker 操作。它不连接 Storage，不发起网络请求，不注册 Plugin Host 能力，也不被 Core、Platform、Worker 或 Server 依赖。

生产路径中的设备身份与连接仍由 `ant3-server::link` 负责，现有 Workshop 路由和远程 Worker 代码暂时继续保留在 Server、Platform 和 Worker。后续分布式研发按本 crate 的契约逐域迁移，并在事件顺序、离线恢复、镜像冲突、租约 fencing、分块中断和交付并发修改完成设计后再接入主链路。
