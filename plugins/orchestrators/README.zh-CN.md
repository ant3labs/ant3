# orchestrators 插件域

[ant3-core](ant3-core/) 是 Ant³ 官方蚁群编排插件，包含协作工具、任务板协议、分工算法、Preset 选型、执行申请与结算决策、Workshop 设备选择、镜像及传输编排。通过 Plugin API 声明编排后端和工具能力，宿主负责授权、执行及持久化。迁移进度见[阶段 8](../../docs/architecture-migration/08-core-orchestrator.zh-CN.md)。

Core 可通过宿主的 core_enabled 开关停用和恢复，关闭时直接执行仍可使用原生 Harness 与 ACP Harness。见[阶段 9](../../docs/architecture-migration/09-core-activation.zh-CN.md)。
