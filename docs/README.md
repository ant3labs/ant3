# Ant³ 文档

macOS 和 iOS App 正在开发中。Linux 可运行独立 daemon，并通过 CLI 管理任务或连接原生客户端。

## 使用 Ant³

| 任务 | 文档 |
| --- | --- |
| 启动服务、配置模型、发布首个任务 | [入门指南](getting-started.zh-CN.md) |
| 在 Linux 安装并配置常驻服务 | [Linux 安装](install-linux.zh-CN.md) |
| 配对设备并配置局域网、Tailnet、SSH 或 HTTPS 路径 | [跨设备访问](remote-access.zh-CN.md) |
| 接入外部智能体 | [ACP 执行器](acp-executors.zh-CN.md) |
| 查询群聊活动、执行时间线和历史记录 | [蚁群群聊](chat.zh-CN.md) |
| 查看任务来源、执行记录和验收结果 | [共享任务板](task-board.zh-CN.md) |

## 协作机制

- [信息素痕迹场](traces.zh-CN.md) · [个体自选](selfselect.zh-CN.md) · [根任务能量](energy.zh-CN.md)
- [Preset 组合](presets.zh-CN.md) · [点对点消息](messaging.zh-CN.md) · [实例工作区与文件交付](workspaces.zh-CN.md)
- [CLI 请求和 MCP 配置示例](../crates/ant3-cli/examples/) · [内部工具扩展](plugins.zh-CN.md)

## 状态、设计与开发

| 文档 | 内容 |
| --- | --- |
| [平台状态](status.zh-CN.md) | 当前行为、默认容量和已验证范围 |
| [插件化目标架构](plugin-architecture.zh-CN.md) · [全景图 SVG](images/plugin-architecture.zh-CN.svg) | 宿主与插件边界、直接执行与蚁群协作、ACP 双向接入、工具清单和存储归属 |
| [工具调用契约与低门槛 Agent 设计](tool-contract-design.zh-CN.md) | Runtime 注入、结构化对象引用、可恢复错误、工具契约和分阶段执行计划 |
| [蚁群执行稳定性整改方案](colony-execution-remediation.zh-CN.md) | Qwen 与 Luna 事故基线、任务恢复、模型容量、用量和双端验收 |
| [工具名称基线](tool-inventory-baseline.zh-CN.md) | 阶段 0 的全量当前名称、目标名称、Owner、文件来源和改名影响面 |
| [FR/DP 公理设计审查](axiomatic-design.zh-CN.md) | 当前实现的功能需求、设计参数、依赖矩阵和下三角判定 |
| [架构串行迁移](architecture-migration/README.zh-CN.md) | 从基线、直接执行、Plugin Host 到最终 macOS / iOS App 接入的单线迁移计划 |
| [能力与源码索引](capabilities.zh-CN.md) | 逐项能力、验证状态与源码落点 |
| [路线图](roadmap.zh-CN.md) | 尚待实现或验收的方向 |
| [Managed Agents 架构](managed-agents.zh-CN.md) | 协作机制、领域边界及目标设计 |
| [蚂蚁身份与任务中的召回](ant-identity.zh-CN.md) | 蚁种、实例、Run、任务频道点名与跨轮次续接 |
| [Workspace 边界](workspace.zh-CN.md) | Rust crate 职责、依赖方向与测试落点 |
| [运行契约](runtime.md) · [内核导读](runtime-guide.zh-CN.md) | 检查点、恢复、工具授权、上下文压缩与追踪 |
| [参与贡献](../CONTRIBUTING.md) · [品牌规范](brand/README.md) | 开发检查、文档维护与品牌资产 |
