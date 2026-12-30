# orchestrators 插件域

[ant3-core](ant3-core/) 是 Ant³ 官方蚁群编排插件，包含协作工具、任务板协议、分工算法、Preset 选型、执行申请与结算决策、Workshop 设备选择、镜像及传输编排。通过 Plugin API 声明编排后端和工具能力，宿主负责授权、执行及持久化。参见[宿主与编排边界](../../docs/workspace.zh-CN.md)。

Core 可通过宿主的 core_enabled 开关停用和恢复，关闭时直接执行仍可使用原生 Harness 与 ACP Harness。
